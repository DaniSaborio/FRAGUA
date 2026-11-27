//! Motor central de edición de texto (`editor`).
//!
//! Respaldado por `ropey::Rope` para ediciones rápidas en memoria sin archivos temporales:
//! - [`EditorState`]: Estado del documento abierto, cursor, selección, scroll y portapapeles.
//! - [`history`]: Pila acotada de deshacer/rehacer ([`EditHistory`]).
//! - [`search`]: Búsqueda incremental en archivo ([`SearchState`]).

pub mod history;
pub mod search;

use std::fs;
use std::path::{Path, PathBuf};

use arboard::Clipboard;
use ropey::Rope;

use crate::diagnostics::CodeDiagnostic;
use crate::editor::history::{EditHistory, EditRecord};
use crate::editor::search::SearchState;
use crate::lsp::protocol::{
    LspCompletionItem, char_col_to_utf16_col, utf16_col_to_char_col,
};
use crate::syntax::Language;

/// Estado completo del editor de código.
pub struct EditorState {
    /// Contenido del documento en memoria (árbol Rope UTF-8).
    pub rope: Rope,
    /// Ruta del archivo asociado en disco (`None` para buffers nuevos sin guardar).
    pub file_path: Option<PathBuf>,
    /// Lenguaje detectado por extensión para resaltado `tree-sitter`.
    pub language: Language,
    /// Posición actual del cursor como índice de carácter (`0..=rope.len_chars()`).
    pub cursor: usize,
    /// Inicio de la selección activa (`None` si no hay selección).
    pub anchor: Option<usize>,
    /// Columna preferida al moverse verticalmente entre líneas de distinta longitud.
    pub preferred_col: Option<usize>,
    /// Primera línea visible en pantalla (0-based).
    pub scroll_y: usize,
    /// Primera columna visual visible (0-based).
    pub scroll_x: usize,
    /// `true` si el buffer tiene cambios sin guardar en disco.
    pub modified: bool,
    /// Mensaje breve de estado mostrado en la barra inferior (ej. "Guardado en disco").
    pub status_notice: Option<String>,
    /// Estado de la barra superior de búsqueda (`Ctrl+F`).
    pub search: SearchState,
    /// Visibilidad del panel lateral izquierdo (explorador de archivos).
    pub show_sidebar: bool,
    /// Visibilidad del panel lateral derecho (terminal integrada).
    pub show_terminal: bool,
    /// Contador monótono de revisiones del buffer para sincronizar `didChange` con LSP.
    pub revision: u64,
    /// Último fragmento de texto insertado por teclado (para disparadores automáticos LSP).
    pub last_inserted: Option<String>,
    /// Diagnósticos unificados en vivo (errores sintácticos `tree-sitter` + LSP) del archivo activo.
    pub diagnostics: Vec<CodeDiagnostic>,
    history: EditHistory,
    clipboard: Option<Clipboard>,
}

impl EditorState {
    /// Crea un nuevo estado del editor. Si `initial_path` es `Some`, abre ese archivo;
    /// en caso contrario inicia un buffer en blanco listo para escribir o abrir un archivo.
    pub fn new(initial_path: Option<PathBuf>) -> Self {
        let clipboard = Clipboard::new().ok();
        let mut state = Self {
            rope: Rope::new(),
            file_path: None,
            language: Language::PlainText,
            cursor: 0,
            anchor: None,
            preferred_col: None,
            scroll_y: 0,
            scroll_x: 0,
            modified: false,
            status_notice: None,
            search: SearchState::default(),
            show_sidebar: true,
            show_terminal: true,
            revision: 0,
            last_inserted: None,
            diagnostics: Vec::new(),
            history: EditHistory::default(),
            clipboard,
        };

        if let Some(path) = initial_path {
            state.open_file(path);
        } else {
            state.reset_empty_buffer(None);
        }

        state
    }

    /// Reinicia el buffer a un documento vacío sin archivo asociado.
    pub fn reset_empty_buffer(&mut self, notice: Option<String>) {
        self.rope = Rope::new();
        self.file_path = None;
        self.language = Language::PlainText;
        self.cursor = 0;
        self.anchor = None;
        self.preferred_col = None;
        self.scroll_y = 0;
        self.scroll_x = 0;
        self.modified = false;
        self.revision = self.revision.wrapping_add(1);
        self.last_inserted = None;
        self.diagnostics.clear();
        self.history.clear();
        self.search.clear_and_close();
        self.status_notice = notice;
    }

    /// Abre un archivo desde disco (normalizando `CRLF` → `LF`). Si no existe todavía,
    /// prepara un buffer nuevo asociado a esa ruta para crearse al pulsar `Ctrl+S`.
    pub fn open_file(&mut self, path: PathBuf) {
        let canonical = fs::canonicalize(&path).unwrap_or(path);
        match fs::read_to_string(&canonical) {
            Ok(content) => {
                let normalized = if content.contains("\r\n") {
                    content.replace("\r\n", "\n")
                } else {
                    content
                };
                let first_line = normalized.lines().next().unwrap_or("");
                self.language = Language::from_path_and_content(Some(&canonical), first_line);
                self.rope = Rope::from_str(&normalized);
                self.file_path = Some(canonical);
                self.cursor = 0;
                self.anchor = None;
                self.preferred_col = None;
                self.scroll_y = 0;
                self.scroll_x = 0;
                self.modified = false;
                self.revision = self.revision.wrapping_add(1);
                self.last_inserted = None;
                self.history.clear();
                self.status_notice = Some("Archivo cargado".into());
                if self.search.active {
                    self.recompute_search_matches();
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.rope = Rope::new();
                self.language = Language::from_path(Some(&canonical));
                self.file_path = Some(canonical);
                self.cursor = 0;
                self.anchor = None;
                self.preferred_col = None;
                self.scroll_y = 0;
                self.scroll_x = 0;
                self.modified = false;
                self.revision = self.revision.wrapping_add(1);
                self.last_inserted = None;
                self.history.clear();
                self.status_notice = Some("Archivo nuevo (Ctrl+S para crear)".into());
            }
            Err(err) => {
                self.status_notice = Some(format!("Error al abrir: {err}"));
            }
        }
    }

    /// Guarda el contenido actual directamente a disco.
    pub fn save(&mut self) {
        let Some(path) = &self.file_path else {
            self.status_notice = Some("Sin ruta · Abre un archivo o inicia con una ruta".into());
            return;
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let mut out = String::with_capacity(self.rope.len_bytes());
        for chunk in self.rope.chunks() {
            out.push_str(chunk);
        }
        match fs::write(path, out) {
            Ok(()) => {
                self.modified = false;
                self.status_notice = Some("Guardado".into());
            }
            Err(err) => {
                self.status_notice = Some(format!("Error al guardar: {err}"));
            }
        }
    }

    /// Nombre corto del archivo para mostrar en la barra inferior y título de ventana.
    pub fn display_filename(&self) -> String {
        match &self.file_path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.to_string_lossy().into_owned()),
            None => "sin-titulo".into(),
        }
    }

    /// Ruta relativa al directorio del proyecto abierto (o etiqueta si es un buffer temporal).
    pub fn display_path(&self, root: &Path) -> String {
        match &self.file_path {
            Some(p) => p
                .strip_prefix(root)
                .unwrap_or(p)
                .to_string_lossy()
                .into_owned(),
            None => "Sin guardar".into(),
        }
    }

    #[inline]
    pub fn total_lines(&self) -> usize {
        self.rope.len_lines().max(1)
    }

    #[inline]
    pub fn total_chars(&self) -> usize {
        self.rope.len_chars()
    }

    #[inline]
    pub fn total_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    /// Devuelve `(line_idx, col_char_idx)` 0-based para un índice de carácter en el `Rope`.
    pub fn char_to_line_col(&self, char_idx: usize) -> (usize, usize) {
        let clamped = char_idx.min(self.rope.len_chars());
        let line = self.rope.char_to_line(clamped);
        let line_start = self.rope.line_to_char(line);
        (line, clamped.saturating_sub(line_start))
    }

    /// Longitud en caracteres de una línea sin contar `\n` ni `\r`.
    pub fn line_len_chars(&self, line_idx: usize) -> usize {
        if line_idx >= self.rope.len_lines() {
            return 0;
        }
        let slice = self.rope.line(line_idx);
        let mut len = slice.len_chars();
        if len > 0 && slice.char(len - 1) == '\n' {
            len -= 1;
            if len > 0 && slice.char(len - 1) == '\r' {
                len -= 1;
            }
        }
        len
    }

    /// Devuelve el texto de una línea sin el salto de línea final.
    pub fn line_string(&self, line_idx: usize) -> String {
        if line_idx >= self.rope.len_lines() {
            return String::new();
        }
        let mut s = self.rope.line(line_idx).to_string();
        if s.ends_with('\n') {
            s.pop();
            if s.ends_with('\r') {
                s.pop();
            }
        }
        s
    }

    /// Posición `(línea, columna)` actual del cursor (0-based).
    pub fn cursor_line_col(&self) -> (usize, usize) {
        self.char_to_line_col(self.cursor)
    }

    /// Rango ordenado `(start, end)` de la selección activa, o `None` si está vacía.
    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else if anchor < self.cursor {
            Some((anchor, self.cursor))
        } else {
            Some((self.cursor, anchor))
        }
    }

    /// Texto actualmente seleccionado, si existe selección activa.
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        Some(self.rope.slice(start..end).to_string())
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.rope.len_chars();
        self.preferred_col = None;
    }

    fn begin_or_clear_selection(&mut self, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
    }

    // ─── Movimiento del Cursor ───────────────────────────────────────────────

    pub fn move_left(&mut self, extend: bool, by_word: bool) {
        if !extend {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.anchor = None;
                self.preferred_col = None;
                return;
            }
        }
        self.begin_or_clear_selection(extend);
        if by_word {
            self.cursor = self.prev_word_boundary(self.cursor);
        } else if self.cursor > 0 {
            self.cursor -= 1;
        }
        self.preferred_col = None;
    }

    pub fn move_right(&mut self, extend: bool, by_word: bool) {
        if !extend {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.anchor = None;
                self.preferred_col = None;
                return;
            }
        }
        self.begin_or_clear_selection(extend);
        let len = self.rope.len_chars();
        if by_word {
            self.cursor = self.next_word_boundary(self.cursor);
        } else if self.cursor < len {
            self.cursor += 1;
        }
        self.preferred_col = None;
    }

    pub fn move_up(&mut self, extend: bool) {
        self.begin_or_clear_selection(extend);
        let (line, col) = self.cursor_line_col();
        let target_col = self.preferred_col.unwrap_or(col);
        self.preferred_col = Some(target_col);

        if line > 0 {
            let new_line = line - 1;
            let max_col = self.line_len_chars(new_line);
            self.cursor = self.rope.line_to_char(new_line) + target_col.min(max_col);
        } else {
            self.cursor = 0;
        }
    }

    pub fn move_down(&mut self, extend: bool) {
        self.begin_or_clear_selection(extend);
        let (line, col) = self.cursor_line_col();
        let target_col = self.preferred_col.unwrap_or(col);
        self.preferred_col = Some(target_col);

        if line + 1 < self.rope.len_lines() {
            let new_line = line + 1;
            let max_col = self.line_len_chars(new_line);
            self.cursor = self.rope.line_to_char(new_line) + target_col.min(max_col);
        } else {
            self.cursor = self.rope.len_chars();
        }
    }

    pub fn move_home(&mut self, extend: bool, doc_start: bool) {
        self.begin_or_clear_selection(extend);
        if doc_start {
            self.cursor = 0;
        } else {
            let (line, col) = self.cursor_line_col();
            let line_start = self.rope.line_to_char(line);
            let line_str = self.line_string(line);
            let first_non_ws = line_str
                .chars()
                .take_while(|c| c.is_whitespace())
                .count();
            if col != first_non_ws && first_non_ws < line_str.chars().count() {
                self.cursor = line_start + first_non_ws;
            } else {
                self.cursor = line_start;
            }
        }
        self.preferred_col = None;
    }

    pub fn move_end(&mut self, extend: bool, doc_end: bool) {
        self.begin_or_clear_selection(extend);
        if doc_end {
            self.cursor = self.rope.len_chars();
        } else {
            let (line, _) = self.cursor_line_col();
            let line_start = self.rope.line_to_char(line);
            self.cursor = line_start + self.line_len_chars(line);
        }
        self.preferred_col = None;
    }

    pub fn page_up(&mut self, visible_lines: usize, extend: bool) {
        self.begin_or_clear_selection(extend);
        let step = visible_lines.saturating_sub(2).max(1);
        let (line, col) = self.cursor_line_col();
        let target_col = self.preferred_col.unwrap_or(col);
        self.preferred_col = Some(target_col);
        let new_line = line.saturating_sub(step);
        self.scroll_y = self.scroll_y.saturating_sub(step);
        let max_col = self.line_len_chars(new_line);
        self.cursor = self.rope.line_to_char(new_line) + target_col.min(max_col);
    }

    pub fn page_down(&mut self, visible_lines: usize, extend: bool) {
        self.begin_or_clear_selection(extend);
        let step = visible_lines.saturating_sub(2).max(1);
        let (line, col) = self.cursor_line_col();
        let target_col = self.preferred_col.unwrap_or(col);
        self.preferred_col = Some(target_col);
        let last_line = self.rope.len_lines().saturating_sub(1);
        let new_line = (line + step).min(last_line);
        self.scroll_y = (self.scroll_y + step).min(last_line);
        let max_col = self.line_len_chars(new_line);
        self.cursor = self.rope.line_to_char(new_line) + target_col.min(max_col);
    }

    pub fn set_cursor_at_line_col(&mut self, line: usize, col: usize, extend: bool) {
        self.begin_or_clear_selection(extend);
        let clamped_line = line.min(self.rope.len_lines().saturating_sub(1));
        let max_col = self.line_len_chars(clamped_line);
        self.cursor = self.rope.line_to_char(clamped_line) + col.min(max_col);
        self.preferred_col = None;
    }

    fn prev_word_boundary(&self, mut idx: usize) -> usize {
        if idx == 0 {
            return 0;
        }
        idx -= 1;
        while idx > 0 && self.rope.char(idx).is_whitespace() {
            idx -= 1;
        }
        let is_word = is_word_char(self.rope.char(idx));
        while idx > 0
            && is_word_char(self.rope.char(idx - 1)) == is_word
            && !self.rope.char(idx - 1).is_whitespace()
        {
            idx -= 1;
        }
        idx
    }

    fn next_word_boundary(&self, mut idx: usize) -> usize {
        let len = self.rope.len_chars();
        if idx >= len {
            return len;
        }
        let is_word = is_word_char(self.rope.char(idx));
        while idx < len
            && is_word_char(self.rope.char(idx)) == is_word
            && !self.rope.char(idx).is_whitespace()
        {
            idx += 1;
        }
        while idx < len && self.rope.char(idx).is_whitespace() {
            idx += 1;
        }
        idx
    }

    // ─── Edición con Historial Undo / Redo ───────────────────────────────────

    fn apply_edit(&mut self, start: usize, end: usize, insert: &str) {
        let cursor_before = self.cursor;
        let anchor_before = self.anchor;
        let removed = if start < end {
            let s = self.rope.slice(start..end).to_string();
            self.rope.remove(start..end);
            s
        } else {
            String::new()
        };

        if !insert.is_empty() {
            self.rope.insert(start, insert);
        }

        let inserted_chars = insert.chars().count();
        self.cursor = start + inserted_chars;
        self.anchor = None;
        self.preferred_col = None;
        self.modified = true;
        self.revision = self.revision.wrapping_add(1);
        self.status_notice = None;

        self.history.push(EditRecord {
            pos: start,
            removed,
            inserted: insert.to_owned(),
            cursor_before,
            anchor_before,
            cursor_after: self.cursor,
        });

        if self.search.active {
            self.recompute_search_matches();
        }
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let (start, end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        self.apply_edit(start, end, text);
        self.last_inserted = Some(text.to_owned());
    }

    /// Inserta un salto de línea preservando la sangría inicial de la línea actual.
    pub fn insert_newline(&mut self) {
        let (start, end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let (line, col) = self.char_to_line_col(start);
        let line_str = self.line_string(line);
        let indent: String = line_str
            .chars()
            .take(col)
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let mut insert = String::with_capacity(1 + indent.len());
        insert.push('\n');
        insert.push_str(&indent);
        self.apply_edit(start, end, &insert);
    }

    pub fn insert_tab(&mut self, tab_width: usize) {
        let spaces = " ".repeat(tab_width);
        self.insert_str(&spaces);
    }

    pub fn backspace(&mut self) {
        if let Some((start, end)) = self.selection_range() {
            self.apply_edit(start, end, "");
        } else if self.cursor > 0 {
            let start = self.cursor - 1;
            self.apply_edit(start, self.cursor, "");
        }
    }

    pub fn delete_forward(&mut self) {
        if let Some((start, end)) = self.selection_range() {
            self.apply_edit(start, end, "");
        } else if self.cursor < self.rope.len_chars() {
            let end = self.cursor + 1;
            self.apply_edit(self.cursor, end, "");
        }
    }

    pub fn undo(&mut self) {
        let Some(rec) = self.history.pop_undo() else {
            return;
        };
        let inserted_len = rec.inserted.chars().count();
        if inserted_len > 0 {
            self.rope.remove(rec.pos..rec.pos + inserted_len);
        }
        if !rec.removed.is_empty() {
            self.rope.insert(rec.pos, &rec.removed);
        }
        self.cursor = rec.cursor_before.min(self.rope.len_chars());
        self.anchor = rec.anchor_before.map(|a| a.min(self.rope.len_chars()));
        self.preferred_col = None;
        self.modified = true;
        self.revision = self.revision.wrapping_add(1);
        self.last_inserted = None;
        self.history.push_redo(rec);
        if self.search.active {
            self.recompute_search_matches();
        }
    }

    pub fn redo(&mut self) {
        let Some(rec) = self.history.pop_redo() else {
            return;
        };
        let removed_len = rec.removed.chars().count();
        if removed_len > 0 {
            self.rope.remove(rec.pos..rec.pos + removed_len);
        }
        if !rec.inserted.is_empty() {
            self.rope.insert(rec.pos, &rec.inserted);
        }
        self.cursor = rec.cursor_after.min(self.rope.len_chars());
        self.anchor = None;
        self.preferred_col = None;
        self.modified = true;
        self.revision = self.revision.wrapping_add(1);
        self.last_inserted = None;
        self.history.push_undo(rec);
        if self.search.active {
            self.recompute_search_matches();
        }
    }

    // ─── Portapapeles (`arboard`) ────────────────────────────────────────────

    pub fn copy(&mut self) {
        let text = if let Some(sel) = self.selected_text() {
            sel
        } else {
            let (line, _) = self.cursor_line_col();
            format!("{}\n", self.line_string(line))
        };
        if let Some(cb) = &mut self.clipboard {
            if cb.set_text(text).is_ok() {
                self.status_notice = Some("Copiado".into());
            }
        }
    }

    pub fn cut(&mut self) {
        if let Some((start, end)) = self.selection_range() {
            let sel = self.rope.slice(start..end).to_string();
            if let Some(cb) = &mut self.clipboard {
                let _ = cb.set_text(sel);
            }
            self.apply_edit(start, end, "");
            self.status_notice = Some("Cortado".into());
        }
    }

    pub fn paste(&mut self) {
        let Some(cb) = &mut self.clipboard else {
            return;
        };
        if let Ok(text) = cb.get_text() {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            self.insert_str(&normalized);
        }
    }

    /// Lee texto del portapapeles del sistema (usado también en terminal y bienvenida).
    pub fn clipboard_text(&mut self) -> Option<String> {
        self.clipboard.as_mut()?.get_text().ok()
    }

    // ─── Scroll y Viewport ───────────────────────────────────────────────────

    pub fn scroll_lines(&mut self, delta: isize) {
        let max_scroll = self.rope.len_lines().saturating_sub(1);
        if delta < 0 {
            self.scroll_y = self.scroll_y.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll_y = (self.scroll_y + delta as usize).min(max_scroll);
        }
    }

    /// Ajusta `scroll_y` y `scroll_x` para que el cursor permanezca siempre dentro del área visible.
    pub fn ensure_cursor_visible(&mut self, visible_lines: usize, visible_cols: usize) {
        let visible_lines = visible_lines.max(1);
        let visible_cols = visible_cols.max(4);
        let (line, col) = self.cursor_line_col();

        if line < self.scroll_y {
            self.scroll_y = line;
        } else if line >= self.scroll_y + visible_lines {
            self.scroll_y = line + 1 - visible_lines;
        }

        if col < self.scroll_x {
            self.scroll_x = col;
        } else if col >= self.scroll_x + visible_cols {
            self.scroll_x = col + 1 - visible_cols;
        }
    }

    // ─── Búsqueda In-File (`Ctrl+F`) ─────────────────────────────────────────

    pub fn open_search(&mut self) {
        let sel = self.selected_text();
        let origin = self.selection_range().map(|(s, _)| s).unwrap_or(self.cursor);
        self.search.open(sel, origin);
        self.recompute_search_matches();
    }

    pub fn search_push_char(&mut self, ch: char) {
        self.search.query.push(ch);
        self.recompute_search_matches();
        self.jump_to_current_match();
    }

    pub fn search_pop_char(&mut self) {
        if self.search.query.pop().is_some() {
            self.recompute_search_matches();
            self.jump_to_current_match();
        }
    }

    pub fn search_next(&mut self) {
        if self.search.matches.is_empty() {
            return;
        }
        self.search.current = (self.search.current + 1) % self.search.matches.len();
        self.jump_to_current_match();
    }

    pub fn search_prev(&mut self) {
        if self.search.matches.is_empty() {
            return;
        }
        if self.search.current == 0 {
            self.search.current = self.search.matches.len() - 1;
        } else {
            self.search.current -= 1;
        }
        self.jump_to_current_match();
    }

    /// Recalcula todas las coincidencias de `search.query` línea por línea sin duplicar el buffer.
    pub fn recompute_search_matches(&mut self) {
        self.search.matches.clear();
        if self.search.query.is_empty() {
            self.search.current = 0;
            return;
        }

        let needle_lower = self.search.query.to_lowercase();
        let needle_chars = needle_lower.chars().count();
        if needle_chars == 0 {
            return;
        }

        for line_idx in 0..self.rope.len_lines() {
            let line_str = self.line_string(line_idx);
            if line_str.is_empty() {
                continue;
            }
            let lower = line_str.to_lowercase();
            let line_start_char = self.rope.line_to_char(line_idx);
            let mut byte_offset = 0;
            while let Some(pos) = lower[byte_offset..].find(&needle_lower) {
                let match_byte = byte_offset + pos;
                let char_col = lower[..match_byte].chars().count();
                let start_char = line_start_char + char_col;
                self.search
                    .matches
                    .push((start_char, start_char + needle_chars));
                byte_offset = match_byte + needle_lower.len().max(1);
                if byte_offset >= lower.len() {
                    break;
                }
            }
        }

        if self.search.matches.is_empty() {
            self.search.current = 0;
        } else {
            self.search.current = self
                .search
                .matches
                .iter()
                .position(|&(s, _)| s >= self.search.origin_cursor)
                .unwrap_or(0);
        }
    }

    fn jump_to_current_match(&mut self) {
        if let Some(&(start, end)) = self.search.matches.get(self.search.current) {
            self.anchor = Some(start);
            self.cursor = end;
            self.preferred_col = None;
        }
    }

    // ─── Integración LSP ─────────────────────────────────────────────────────

    /// Devuelve el contenido completo del buffer para sincronización LSP (`didOpen`/`didChange`).
    pub fn full_text(&self) -> String {
        let mut out = String::with_capacity(self.rope.len_bytes());
        for chunk in self.rope.chunks() {
            out.push_str(chunk);
        }
        out
    }

    /// Devuelve `(línea, columna_char, columna_utf16)` actual del cursor.
    pub fn cursor_utf16_position(&self) -> (usize, usize, u32) {
        let (line, col) = self.cursor_line_col();
        let line_str = self.line_string(line);
        let utf16_col = char_col_to_utf16_col(&line_str, col);
        (line, col, utf16_col)
    }

    /// Extrae el prefijo de identificador inmediatamente anterior al cursor (`(len_chars, texto)`).
    pub fn word_prefix_at_cursor(&self) -> (usize, String) {
        let (line, col) = self.cursor_line_col();
        let line_str = self.line_string(line);
        let chars: Vec<char> = line_str.chars().take(col).collect();
        let mut start = chars.len();
        while start > 0 && is_word_char(chars[start - 1]) {
            start -= 1;
        }
        let prefix: String = chars[start..].iter().collect();
        (chars.len() - start, prefix)
    }

    /// Convierte una posición LSP `(line, utf16_col)` a índice de carácter en el `Rope`.
    pub fn lsp_pos_to_char_idx(&self, line: u32, utf16_col: u32) -> usize {
        let clamped_line = (line as usize).min(self.rope.len_lines().saturating_sub(1));
        let line_str = self.line_string(clamped_line);
        let char_col = utf16_col_to_char_col(&line_str, utf16_col).min(self.line_len_chars(clamped_line));
        self.rope.line_to_char(clamped_line) + char_col
    }

    /// Coloca el cursor en una posición LSP `(line, utf16_col)` limpiando la selección.
    pub fn set_cursor_at_lsp_pos(&mut self, line: u32, utf16_col: u32) {
        let idx = self.lsp_pos_to_char_idx(line, utf16_col);
        self.cursor = idx.min(self.rope.len_chars());
        self.anchor = None;
        self.preferred_col = None;
    }

    /// Aplica una sugerencia de autocompletado LSP preservando el historial Undo/Redo.
    pub fn apply_lsp_completion(&mut self, item: &LspCompletionItem, fallback_prefix_chars: usize) {
        if let Some(te) = &item.text_edit {
            let start = self.lsp_pos_to_char_idx(te.range.start.line, te.range.start.character);
            let end = self.lsp_pos_to_char_idx(te.range.end.line, te.range.end.character);
            let (s, e) = if start <= end { (start, end) } else { (end, start) };
            self.apply_edit(s, e, &te.new_text);
        } else {
            let (start, end) = if let Some(sel) = self.selection_range() {
                sel
            } else {
                let s = self.cursor.saturating_sub(fallback_prefix_chars);
                (s, self.cursor)
            };
            self.apply_edit(start, end, &item.insert_text);
        }
        self.last_inserted = None;
    }
}

#[inline]
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_editor() -> EditorState {
        let mut ed = EditorState::new(None);
        ed.reset_empty_buffer(None);
        ed
    }

    #[test]
    fn edit_undo_redo_and_utf8() {
        let mut ed = blank_editor();
        ed.insert_str("editar código");
        assert_eq!(ed.rope.to_string(), "editar código");
        assert_eq!(ed.cursor, 13);

        ed.backspace();
        assert_eq!(ed.rope.to_string(), "editar códig");
        ed.undo();
        assert_eq!(ed.rope.to_string(), "editar código");
        ed.redo();
        assert_eq!(ed.rope.to_string(), "editar códig");
    }

    #[test]
    fn auto_indent_and_selection_replace() {
        let mut ed = blank_editor();
        ed.insert_str("    let x = 1;");
        ed.insert_newline();
        ed.insert_str("let y = 2;");
        assert_eq!(ed.rope.to_string(), "    let x = 1;\n    let y = 2;");

        ed.select_all();
        ed.insert_str("limpio");
        assert_eq!(ed.rope.to_string(), "limpio");
    }

    #[test]
    fn in_file_search_navigation() {
        let mut ed = blank_editor();
        ed.insert_str("editor alfa\nEDITOR beta\neditor gamma");
        ed.cursor = 0;
        ed.open_search();
        for ch in "editor".chars() {
            ed.search_push_char(ch);
        }
        assert_eq!(ed.search.matches.len(), 3);
        assert_eq!(ed.search.current, 0);
        ed.search_next();
        assert_eq!(ed.search.current, 1);
        ed.search_prev();
        assert_eq!(ed.search.current, 0);
        ed.search_prev();
        assert_eq!(ed.search.current, 2);
    }

    #[test]
    fn lsp_completion_applies_prefix_and_text_edit_with_undo() {
        use crate::lsp::protocol::{LspPosition, LspRange, LspTextEdit};

        let mut ed = blank_editor();
        ed.insert_str("let val = pri");
        let (plen, pstr) = ed.word_prefix_at_cursor();
        assert_eq!((plen, pstr.as_str()), (3, "pri"));

        let item = LspCompletionItem {
            label: "println!".into(),
            insert_text: "println!()".into(),
            filter_text: "println!".into(),
            kind: Some(15),
            detail: None,
            text_edit: None,
        };
        ed.apply_lsp_completion(&item, plen);
        assert_eq!(ed.rope.to_string(), "let val = println!()");
        ed.undo();
        assert_eq!(ed.rope.to_string(), "let val = pri");

        let te_item = LspCompletionItem {
            label: "print_val".into(),
            insert_text: "print_val".into(),
            filter_text: "print_val".into(),
            kind: Some(3),
            detail: None,
            text_edit: Some(LspTextEdit {
                range: LspRange {
                    start: LspPosition { line: 0, character: 10 },
                    end: LspPosition { line: 0, character: 13 },
                },
                new_text: "print_val()".into(),
            }),
        };
        ed.apply_lsp_completion(&te_item, 3);
        assert_eq!(ed.rope.to_string(), "let val = print_val()");
    }
}
