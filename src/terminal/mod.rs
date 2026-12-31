//! Terminal PTY integrada en memoria (`terminal`).
//!
//! Organizada en cuatro subcomponentes claros:
//! - [`TerminalState`] (este archivo): rejilla visible, scrollback (2000 líneas) y
//!   traducción de teclado.
//! - [`ansi`]: Emulador VT100/ANSI (colores 16/256/Truecolor, CSI, OSC, pantalla alterna).
//! - [`banner`]: Logotipo pixel art de arranque (**ForgeSH**).
//! - [`pty`]: Creación del pseudo-terminal POSIX en Linux y lectura asíncrona.

pub mod ansi;
pub mod banner;
mod pty;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;

use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::terminal::banner::build_forgesh_banner;
use crate::terminal::pty::{PtyProcess, detect_available_shells, detect_shell, spawn_pty};
use crate::ui::Rgba8;

pub use ansi::resolve_cell_colors;

pub(crate) const MAX_SCROLLBACK: usize = 2000;

/// Enlace clicable detectado en una fila de la terminal (`archivo.rs:42:10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalLink {
    pub path: PathBuf,
    /// Línea 1-based si estaba presente en el enlace.
    pub line: Option<usize>,
    /// Columna 1-based si estaba presente en el enlace.
    pub col: Option<usize>,
    /// Columna inicial (0-based, inclusiva) en la fila visible de la terminal.
    pub start_col: usize,
    /// Columna final (0-based, exclusiva) en la fila visible de la terminal.
    pub end_col: usize,
}

/// Celda individual en la cuadrícula de la terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermCell {
    pub ch: char,
    pub fg: Option<Rgba8>,
    pub bg: Option<Rgba8>,
    pub bold: bool,
    pub dim: bool,
    pub reverse: bool,
}

impl Default for TermCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: None,
            bg: None,
            bold: false,
            dim: false,
            reverse: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CellStyle {
    pub fg: Option<Rgba8>,
    pub bg: Option<Rgba8>,
    pub bold: bool,
    pub dim: bool,
    pub reverse: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParserMode {
    Ground,
    Escape,
    EscapeCharset,
    Csi,
    Osc,
    OscEsc,
    Dcs,
    DcsEsc,
}

/// Estado completo de la terminal integrada (100% en memoria, sin archivos temporales).
pub struct TerminalState {
    pub cols: usize,
    pub rows: usize,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub cursor_visible: bool,
    pub scroll_offset: usize,
    pub shell_label: String,
    pub title: Option<String>,
    pub alive: bool,
    /// Selección activa con ratón en coordenadas `(abs_line, col)`: `(anchor, end)`.
    pub selection: Option<((usize, usize), (usize, usize))>,

    shell_path: String,
    available_shells: Vec<String>,
    workspace_root: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
    pty: Option<PtyProcess>,

    pub(crate) grid: Vec<Vec<TermCell>>,
    pub(crate) scrollback: VecDeque<Vec<TermCell>>,
    pub(crate) alt_grid: Option<Vec<Vec<TermCell>>>,
    pub(crate) alt_cursor: Option<(usize, usize)>,
    pub(crate) in_alt_screen: bool,

    pub(crate) saved_cursor: (usize, usize),
    pub(crate) scroll_top: usize,
    pub(crate) scroll_bottom: usize,
    pub(crate) pending_wrap: bool,
    pub(crate) app_cursor_keys: bool,
    pub(crate) bracketed_paste: bool,

    pub(crate) style: CellStyle,
    pub(crate) parser: ParserMode,
    pub(crate) csi_buf: Vec<u8>,
    pub(crate) osc_buf: Vec<u8>,
    pub(crate) utf8_buf: Vec<u8>,
}

impl TerminalState {
    /// Crea la terminal configurada en `workspace_root`.
    ///
    /// Si `auto_spawn` es `false` (por ejemplo, al iniciar en la pantalla de bienvenida),
    /// el proceso del shell se creará más tarde al llamar a [`Self::ensure_started`] o
    /// [`Self::open_workspace`].
    pub fn new<F>(
        workspace_root: PathBuf,
        cols: usize,
        rows: usize,
        auto_spawn: bool,
        shell_override: Option<&str>,
        wake: F,
    ) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let cols = cols.max(16);
        let rows = rows.max(4);
        let shell_path = detect_shell(shell_override);
        let available_shells = detect_available_shells(&shell_path);
        let shell_label = shell_label_for(&shell_path);

        let mut term = Self {
            cols,
            rows,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            scroll_offset: 0,
            shell_label,
            title: None,
            alive: false,
            selection: None,
            shell_path,
            available_shells,
            workspace_root,
            wake: Arc::new(wake),
            pty: None,
            grid: vec![vec![TermCell::default(); cols]; rows],
            scrollback: VecDeque::with_capacity(256),
            alt_grid: None,
            alt_cursor: None,
            in_alt_screen: false,
            saved_cursor: (0, 0),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            pending_wrap: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            style: CellStyle::default(),
            parser: ParserMode::Ground,
            csi_buf: Vec::with_capacity(32),
            osc_buf: Vec::with_capacity(64),
            utf8_buf: Vec::with_capacity(4),
        };

        if auto_spawn {
            term.spawn_shell();
        }
        term
    }

    /// Inicia el shell si aún no se ha lanzado.
    pub fn ensure_started(&mut self) {
        if self.pty.is_none() && !self.alive {
            self.spawn_shell();
        }
    }

    /// Cambia el directorio del proyecto y reinicia el shell ahí.
    pub fn open_workspace(&mut self, root: PathBuf) {
        self.workspace_root = root;
        self.restart();
    }

    /// Indica si hay más de un shell instalado disponible para alternar en caliente.
    pub fn can_switch_shell(&self) -> bool {
        self.available_shells.len() > 1
    }

    /// Alterna al siguiente shell disponible (`FISH` → `BASH` → …) y reinicia el PTY.
    pub fn cycle_shell(&mut self) -> String {
        if self.available_shells.len() > 1 {
            let cur = self
                .available_shells
                .iter()
                .position(|s| s == &self.shell_path)
                .unwrap_or(0);
            let next = (cur + 1) % self.available_shells.len();
            self.shell_path = self.available_shells[next].clone();
            self.shell_label = shell_label_for(&self.shell_path);
            self.restart();
        }
        self.shell_label.clone()
    }

    fn spawn_shell(&mut self) {
        self.pty = None;
        self.shell_label = shell_label_for(&self.shell_path);
        match spawn_pty(
            &self.shell_path,
            &self.workspace_root,
            self.cols,
            self.rows,
            self.wake.clone(),
        ) {
            Ok(proc) => {
                self.pty = Some(proc);
                self.alive = true;
                self.show_forgesh_banner();
            }
            Err(err) => {
                self.alive = false;
                let msg = format!(
                    "\r\n[Terminal] Error iniciando PTY ({}): {err}\r\n",
                    self.shell_path
                );
                self.feed_bytes(msg.as_bytes());
            }
        }
    }

    /// Dibuja el logotipo pixel art de **ForgeSH** al inicio de la sesión de terminal.
    pub fn show_forgesh_banner(&mut self) {
        let banner = build_forgesh_banner(self.cols, &self.shell_label, &self.workspace_root);
        self.feed_bytes(banner.as_bytes());
    }

    /// Limpia la pantalla y reinicia por completo el proceso del shell.
    pub fn restart(&mut self) {
        self.clear_all();
        self.spawn_shell();
    }

    /// Vacía rejilla, scrollback y estado de pantalla alterna.
    pub fn clear_all(&mut self) {
        self.grid = vec![vec![TermCell::default(); self.cols]; self.rows];
        self.scrollback.clear();
        self.scroll_offset = 0;
        self.selection = None;
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.pending_wrap = false;
        self.in_alt_screen = false;
        self.alt_grid = None;
        self.alt_cursor = None;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows.saturating_sub(1);
    }

    /// Limpia el historial visual y envía `Ctrl+L` para redibujar el prompt.
    pub fn clear_view_and_prompt(&mut self) {
        if self.alive {
            self.scrollback.clear();
            self.scroll_offset = 0;
            self.write_bytes(&[0x0C]);
        } else {
            self.restart();
        }
    }

    /// Drena la salida pendiente del hilo lector PTY sin bloquear.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut disconnected = false;
        let mut chunks: Vec<Vec<u8>> = Vec::new();

        if let Some(pty) = &self.pty {
            loop {
                match pty.rx.try_recv() {
                    Ok(bytes) => {
                        chunks.push(bytes);
                        changed = true;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }

        for chunk in chunks {
            self.feed_bytes(&chunk);
        }

        if disconnected && self.alive {
            self.alive = false;
            self.pty = None;
            self.feed_bytes(
                b"\r\n\x1b[38;5;208m[Terminal] Shell finalizado. Pulsa Enter o [\xe2\x86\xba] para reiniciar.\x1b[0m\r\n",
            );
            changed = true;
        }

        changed
    }

    /// Redimensiona la rejilla interna y notifica el cambio al PTY (`TIOCSWINSZ`).
    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.max(16);
        let new_rows = new_rows.max(4);
        if new_cols == self.cols && new_rows == self.rows {
            return;
        }

        let mut new_grid = vec![vec![TermCell::default(); new_cols]; new_rows];
        let copy_rows = self.rows.min(new_rows);
        let row_offset = if self.rows > new_rows {
            let excess = self.rows - new_rows;
            if self.cursor_row >= new_rows {
                excess.min(self.cursor_row + 1 - new_rows)
            } else {
                0
            }
        } else {
            0
        };

        for r in 0..copy_rows {
            let src_r = r + row_offset;
            if let Some(src_line) = self.grid.get(src_r) {
                let copy_cols = src_line.len().min(new_cols);
                new_grid[r][..copy_cols].copy_from_slice(&src_line[..copy_cols]);
            }
        }

        self.grid = new_grid;
        self.cols = new_cols;
        self.rows = new_rows;
        self.cursor_row = self.cursor_row.saturating_sub(row_offset).min(new_rows - 1);
        self.cursor_col = self.cursor_col.min(new_cols - 1);
        self.scroll_top = 0;
        self.scroll_bottom = new_rows - 1;
        self.pending_wrap = false;

        if let Some(pty) = &self.pty {
            pty.set_winsize(new_cols as u16, new_rows as u16);
        }
    }

    /// Envía bytes crudos al shell activo.
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        if !self.alive {
            return;
        }
        self.scroll_offset = 0;
        if let Some(pty) = &mut self.pty {
            pty.write_all(bytes);
        }
    }

    /// Responde a consultas VT100 del shell (`DA1`, `DSR`, `OSC 11`) sin alterar el scroll del usuario.
    pub(crate) fn reply_pty(&mut self, bytes: &[u8]) {
        if !self.alive {
            return;
        }
        if let Some(pty) = &mut self.pty {
            pty.write_all(bytes);
        }
    }

    /// Ejecuta un comando completo (seguido de `\r`), reiniciando el shell si estaba detenido.
    pub fn run_command(&mut self, cmd: &str) {
        if !self.alive {
            self.restart();
        }
        let mut payload = Vec::with_capacity(cmd.len() + 1);
        payload.extend_from_slice(cmd.as_bytes());
        payload.push(b'\r');
        self.write_bytes(&payload);
    }

    /// Pega texto en el PTY respetando *bracketed paste* (`?2004h`) cuando el shell lo activa.
    pub fn paste_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.bracketed_paste {
            let mut out = Vec::with_capacity(normalized.len() + 12);
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(normalized.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            self.write_bytes(&out);
        } else {
            self.write_bytes(normalized.as_bytes());
        }
    }

    /// Desplaza el historial (`delta_lines < 0` sube al pasado; `> 0` baja hacia el presente).
    pub fn scroll_by(&mut self, delta_lines: isize) {
        if self.in_alt_screen {
            return;
        }
        let max_off = self.scrollback.len();
        if delta_lines < 0 {
            self.scroll_offset = (self.scroll_offset + delta_lines.unsigned_abs()).min(max_off);
        } else {
            self.scroll_offset = self.scroll_offset.saturating_sub(delta_lines as usize);
        }
    }

    pub fn scrollback_len(&self) -> usize {
        if self.in_alt_screen {
            0
        } else {
            self.scrollback.len()
        }
    }

    /// Devuelve la fila visible `view_row` (`0..self.rows`) teniendo en cuenta `scroll_offset`.
    pub fn visible_row(&self, view_row: usize) -> Option<&[TermCell]> {
        if self.in_alt_screen || self.scroll_offset == 0 {
            return self.grid.get(view_row).map(Vec::as_slice);
        }
        let sb_len = self.scrollback.len();
        let total_idx = sb_len.saturating_sub(self.scroll_offset) + view_row;
        if total_idx < sb_len {
            self.scrollback.get(total_idx).map(Vec::as_slice)
        } else {
            self.grid.get(total_idx - sb_len).map(Vec::as_slice)
        }
    }

    /// Posición `(fila, columna)` del cursor si está visible en pantalla.
    pub fn visible_cursor(&self) -> Option<(usize, usize)> {
        if self.cursor_visible && (self.scroll_offset == 0 || self.in_alt_screen) {
            Some((
                self.cursor_row.min(self.rows.saturating_sub(1)),
                self.cursor_col.min(self.cols.saturating_sub(1)),
            ))
        } else {
            None
        }
    }

    // ─── Selección con ratón y enlaces clicables (`Ctrl+Clic`) ───────────────

    fn view_row_to_abs_line(&self, view_row: usize) -> usize {
        if self.in_alt_screen {
            view_row.min(self.rows.saturating_sub(1))
        } else {
            self.scrollback.len().saturating_sub(self.scroll_offset) + view_row
        }
    }

    fn row_at_abs_line(&self, abs_line: usize) -> Option<&[TermCell]> {
        if self.in_alt_screen {
            return self.grid.get(abs_line).map(Vec::as_slice);
        }
        let sb_len = self.scrollback.len();
        if abs_line < sb_len {
            self.scrollback.get(abs_line).map(Vec::as_slice)
        } else {
            self.grid.get(abs_line - sb_len).map(Vec::as_slice)
        }
    }

    pub fn start_selection(&mut self, view_row: usize, col: usize) {
        let abs = self.view_row_to_abs_line(view_row);
        let c = col.min(self.cols.saturating_sub(1));
        self.selection = Some(((abs, c), (abs, c)));
    }

    pub fn update_selection(&mut self, view_row: usize, col: usize) {
        let abs = self.view_row_to_abs_line(view_row);
        let c = col.min(self.cols.saturating_sub(1));
        if let Some((anchor, _)) = self.selection {
            self.selection = Some((anchor, (abs, c)));
        } else {
            self.selection = Some(((abs, c), (abs, c)));
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn normalized_selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = self.selection?;
        if a == b {
            return None;
        }
        if a <= b { Some((a, b)) } else { Some((b, a)) }
    }

    /// Devuelve el rango de columnas `[start, end)` seleccionado en `view_row` para dibujar en GPU.
    pub fn selected_cols_for_view_row(&self, view_row: usize) -> Option<(usize, usize)> {
        let ((s_line, s_col), (e_line, e_col)) = self.normalized_selection()?;
        let abs = self.view_row_to_abs_line(view_row);
        if abs < s_line || abs > e_line {
            return None;
        }
        let c0 = if abs == s_line { s_col } else { 0 };
        let c1 = if abs == e_line {
            (e_col + 1).min(self.cols)
        } else {
            self.cols
        };
        (c1 > c0).then_some((c0, c1))
    }

    /// Extrae el texto actualmente seleccionado en la terminal (recortando espacios finales por línea).
    pub fn selected_text(&self) -> Option<String> {
        let ((s_line, s_col), (e_line, e_col)) = self.normalized_selection()?;
        let mut lines = Vec::new();
        for abs in s_line..=e_line {
            let Some(cells) = self.row_at_abs_line(abs) else {
                continue;
            };
            let c0 = if abs == s_line {
                s_col.min(cells.len())
            } else {
                0
            };
            let c1 = if abs == e_line {
                (e_col + 1).min(cells.len())
            } else {
                cells.len()
            };
            if c0 <= c1 {
                let raw: String = cells[c0..c1].iter().map(|cell| cell.ch).collect();
                lines.push(raw.trim_end().to_string());
            }
        }
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }

    /// Detecta una ruta de archivo clicable (`archivo.rs:42:10`, `./src/app.rs:8`, etc.) bajo `(view_row, col)`.
    pub fn link_at(
        &self,
        view_row: usize,
        col: usize,
        workspace_root: &Path,
    ) -> Option<TerminalLink> {
        let row = self.visible_row(view_row)?;
        if col >= row.len() {
            return None;
        }
        let chars: Vec<char> = row.iter().map(|c| c.ch).collect();
        if chars[col].is_whitespace() {
            return None;
        }

        let is_delim = |ch: char| {
            ch.is_whitespace()
                || matches!(ch, '"' | '\'' | '`' | '<' | '>' | '[' | ']' | '{' | '}' | '|' | ';')
        };

        let mut start = col;
        while start > 0 && !is_delim(chars[start - 1]) {
            start -= 1;
        }
        let mut end = col + 1;
        while end < chars.len() && !is_delim(chars[end]) {
            end += 1;
        }

        // Recortar puntuación exterior habitual (`(src/main.rs:10)`, `src/main.rs:10,`).
        while start < end && matches!(chars[start], '(' | ',') {
            start += 1;
        }
        while end > start && matches!(chars[end - 1], ',' | '.' | ':') {
            end -= 1;
        }
        // Solo quitar `)` final si no forma parte de `archivo.rs(42,10)`.
        let slice_str: String = chars[start..end].iter().collect();
        let trimmed = if slice_str.ends_with(')') && !slice_str.contains('(') {
            end = end.saturating_sub(1);
            &slice_str[..slice_str.len() - 1]
        } else {
            slice_str.as_str()
        };

        let (path, line, col_num) = parse_terminal_file_ref(trimmed, workspace_root)?;
        Some(TerminalLink {
            path,
            line,
            col: col_num,
            start_col: start,
            end_col: end,
        })
    }

    /// Traduce un evento de teclado de `winit` a secuencias VT100 y las envía al PTY.
    pub fn handle_key_event(&mut self, event: &KeyEvent, modifiers: ModifiersState) -> bool {
        if event.state != ElementState::Pressed {
            return false;
        }

        if !self.alive {
            if matches!(&event.logical_key, Key::Named(NamedKey::Enter)) {
                self.restart();
                return true;
            }
            return false;
        }

        let ctrl = modifiers.control_key();
        let shift = modifiers.shift_key();
        let alt = modifiers.alt_key();

        if shift && !ctrl && !alt {
            match &event.logical_key {
                Key::Named(NamedKey::PageUp) => {
                    self.scroll_by(-((self.rows / 2).max(1) as isize));
                    return true;
                }
                Key::Named(NamedKey::PageDown) => {
                    self.scroll_by((self.rows / 2).max(1) as isize);
                    return true;
                }
                _ => {}
            }
        }

        let app = self.app_cursor_keys;
        let mod_param = xterm_modifier_param(shift, alt, ctrl);
        let seq: Option<Vec<u8>> = match &event.logical_key {
            Key::Named(NamedKey::Enter) => Some(b"\r".to_vec()),
            Key::Named(NamedKey::Backspace) => {
                if ctrl {
                    Some(b"\x17".to_vec())
                } else if alt {
                    Some(b"\x1b\x7f".to_vec())
                } else {
                    Some(b"\x7f".to_vec())
                }
            }
            Key::Named(NamedKey::Tab) => {
                if shift {
                    Some(b"\x1b[Z".to_vec())
                } else {
                    Some(b"\t".to_vec())
                }
            }
            Key::Named(NamedKey::Escape) => Some(b"\x1b".to_vec()),
            Key::Named(NamedKey::ArrowUp) => Some(xterm_csi_cursor(b'A', app, mod_param)),
            Key::Named(NamedKey::ArrowDown) => Some(xterm_csi_cursor(b'B', app, mod_param)),
            Key::Named(NamedKey::ArrowRight) => Some(xterm_csi_cursor(b'C', app, mod_param)),
            Key::Named(NamedKey::ArrowLeft) => Some(xterm_csi_cursor(b'D', app, mod_param)),
            Key::Named(NamedKey::Home) => Some(xterm_csi_cursor(b'H', app, mod_param)),
            Key::Named(NamedKey::End) => Some(xterm_csi_cursor(b'F', app, mod_param)),
            Key::Named(NamedKey::Insert) => Some(xterm_tilde_key(2, mod_param)),
            Key::Named(NamedKey::Delete) => Some(xterm_tilde_key(3, mod_param)),
            Key::Named(NamedKey::PageUp) => Some(xterm_tilde_key(5, mod_param)),
            Key::Named(NamedKey::PageDown) => Some(xterm_tilde_key(6, mod_param)),
            Key::Named(NamedKey::F1) => Some(b"\x1bOP".to_vec()),
            Key::Named(NamedKey::F2) => Some(b"\x1bOQ".to_vec()),
            Key::Named(NamedKey::F3) => Some(b"\x1bOR".to_vec()),
            Key::Named(NamedKey::F4) => Some(b"\x1bOS".to_vec()),
            Key::Named(NamedKey::F5) => Some(b"\x1b[15~".to_vec()),
            Key::Named(NamedKey::F6) => Some(b"\x1b[17~".to_vec()),
            Key::Named(NamedKey::F7) => Some(b"\x1b[18~".to_vec()),
            Key::Named(NamedKey::F8) => Some(b"\x1b[19~".to_vec()),
            Key::Named(NamedKey::F9) => Some(b"\x1b[20~".to_vec()),
            Key::Named(NamedKey::F10) => Some(b"\x1b[21~".to_vec()),
            Key::Named(NamedKey::F11) => Some(b"\x1b[23~".to_vec()),
            Key::Named(NamedKey::F12) => Some(b"\x1b[24~".to_vec()),
            Key::Named(NamedKey::Space) => {
                if ctrl {
                    Some(b"\x00".to_vec())
                } else {
                    Some(b" ".to_vec())
                }
            }
            _ => None,
        };

        if let Some(bytes) = seq {
            self.write_bytes(&bytes);
            return true;
        }

        if ctrl {
            if let Key::Character(c) = &event.logical_key {
                if let Some(ch) = c.chars().next() {
                    let lower = ch.to_ascii_lowercase();
                    let ctrl_byte = match lower {
                        'a'..='z' => Some((lower as u8) - b'a' + 1),
                        '[' => Some(0x1b),
                        '\\' => Some(0x1c),
                        ']' => Some(0x1d),
                        '^' | '6' => Some(0x1e),
                        '_' | '-' => Some(0x1f),
                        _ => None,
                    };
                    if let Some(b) = ctrl_byte {
                        self.write_bytes(&[b]);
                        return true;
                    }
                }
            }
            return false;
        }

        if let Some(txt) = &event.text {
            if !txt.is_empty() {
                if alt {
                    let mut buf = Vec::with_capacity(txt.len() + 1);
                    buf.push(0x1b);
                    buf.extend_from_slice(txt.as_bytes());
                    self.write_bytes(&buf);
                } else {
                    self.write_bytes(txt.as_bytes());
                }
                return true;
            }
        }

        false
    }
}

fn parse_terminal_file_ref(
    token: &str,
    workspace_root: &Path,
) -> Option<(PathBuf, Option<usize>, Option<usize>)> {
    let raw = token.trim();
    if raw.len() < 2 {
        return None;
    }

    // Soportar URI `file:///ruta/archivo:linea:col`
    let cleaned = raw.strip_prefix("file://").unwrap_or(raw);

    // Extraer sufijo `:linea:col`, `:linea` o `(linea,col)`
    let (path_part, line, col) = if let Some(paren_idx) = cleaned.rfind('(')
        && cleaned.ends_with(')')
    {
        let inner = &cleaned[paren_idx + 1..cleaned.len() - 1];
        let mut nums = inner.split([',', ':']);
        let l = nums.next().and_then(|s| s.parse::<usize>().ok());
        let c = nums.next().and_then(|s| s.parse::<usize>().ok());
        if l.is_some() {
            (&cleaned[..paren_idx], l, c)
        } else {
            (cleaned, None, None)
        }
    } else {
        let mut parts: Vec<&str> = cleaned.split(':').collect();
        let mut trailing_nums: Vec<usize> = Vec::new();
        while parts.len() > 1 && trailing_nums.len() < 2 {
            if let Ok(n) = parts.last().unwrap().parse::<usize>() {
                trailing_nums.push(n);
                parts.pop();
            } else {
                break;
            }
        }
        trailing_nums.reverse();
        let base_len: usize = parts.iter().map(|p| p.len()).sum::<usize>() + parts.len().saturating_sub(1);
        let l = trailing_nums.first().copied();
        let c = trailing_nums.get(1).copied();
        (&cleaned[..base_len], l, c)
    };

    if path_part.is_empty() {
        return None;
    }

    let candidates: Vec<PathBuf> = if let Some(rest) = path_part.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            vec![PathBuf::from(home).join(rest)]
        } else {
            Vec::new()
        }
    } else if Path::new(path_part).is_absolute() {
        vec![PathBuf::from(path_part)]
    } else {
        let mut list = vec![workspace_root.join(path_part)];
        if let Some(stripped) = path_part
            .strip_prefix("a/")
            .or_else(|| path_part.strip_prefix("b/"))
        {
            list.push(workspace_root.join(stripped));
        }
        list
    };

    for cand in candidates {
        if cand.is_file() {
            let canonical = std::fs::canonicalize(&cand).unwrap_or(cand);
            return Some((canonical, line, col));
        }
    }
    None
}

fn shell_label_for(shell_path: &str) -> String {
    Path::new(shell_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sh")
        .to_ascii_uppercase()
}

fn xterm_modifier_param(shift: bool, alt: bool, ctrl: bool) -> u8 {
    let mut code = 1u8;
    if shift {
        code += 1;
    }
    if alt {
        code += 2;
    }
    if ctrl {
        code += 4;
    }
    code
}

fn xterm_csi_cursor(final_byte: u8, app_mode: bool, mod_param: u8) -> Vec<u8> {
    if mod_param > 1 {
        format!("\x1b[1;{mod_param}{}", final_byte as char).into_bytes()
    } else if app_mode {
        vec![0x1b, b'O', final_byte]
    } else {
        vec![0x1b, b'[', final_byte]
    }
}

fn xterm_tilde_key(code: u8, mod_param: u8) -> Vec<u8> {
    if mod_param > 1 {
        format!("\x1b[{code};{mod_param}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::ansi::ansi_16_color;

    fn headless_terminal(cols: usize, rows: usize) -> TerminalState {
        TerminalState {
            cols,
            rows,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            scroll_offset: 0,
            shell_label: "TEST".into(),
            title: None,
            alive: false,
            selection: None,
            shell_path: "/bin/sh".into(),
            available_shells: vec!["/bin/sh".into()],
            workspace_root: PathBuf::from("."),
            wake: Arc::new(|| {}),
            pty: None,
            grid: vec![vec![TermCell::default(); cols]; rows],
            scrollback: VecDeque::new(),
            alt_grid: None,
            alt_cursor: None,
            in_alt_screen: false,
            saved_cursor: (0, 0),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            pending_wrap: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            style: CellStyle::default(),
            parser: ParserMode::Ground,
            csi_buf: Vec::new(),
            osc_buf: Vec::new(),
            utf8_buf: Vec::new(),
        }
    }

    #[test]
    fn parses_ansi_colors_cursor_and_utf8_chunks() {
        let mut t = headless_terminal(20, 4);
        t.feed_bytes(b"\x1b[32mOK\x1b[0m ");
        // Enviar 'ñ' (0xC3 0xB1) partido en dos lecturas.
        t.feed_bytes(&[0xC3]);
        t.feed_bytes(&[0xB1]);
        assert_eq!(t.grid[0][0].ch, 'O');
        assert_eq!(t.grid[0][0].fg, Some(ansi_16_color(2)));
        assert_eq!(t.grid[0][3].ch, 'ñ');
        assert_eq!(t.grid[0][3].fg, None);
    }

    #[test]
    fn scrolls_into_scrollback_and_supports_alt_screen() {
        let mut t = headless_terminal(10, 2);
        t.feed_bytes(b"linea1\r\nlinea2\r\nlinea3");
        assert_eq!(t.scrollback.len(), 1);
        assert_eq!(t.scrollback[0][0].ch, 'l');
        assert_eq!(t.grid[0][5].ch, '2');
        assert_eq!(t.grid[1][5].ch, '3');

        t.feed_bytes(b"\x1b[?1049hALT");
        assert!(t.in_alt_screen);
        assert_eq!(t.grid[0][0].ch, 'A');
        t.feed_bytes(b"\x1b[?1049l");
        assert!(!t.in_alt_screen);
        assert_eq!(t.grid[1][5].ch, '3');
    }

    #[test]
    fn handles_fish_v4_dcs_kitty_csi_and_colon_sgr_without_corruption() {
        let mut t = headless_terminal(40, 4);
        // Secuencias reales emitidas por fish 4.x al arrancar y renderizar prompts.
        t.feed_bytes(b"A\x1bP+q696e646e\x1b\\B");
        assert_eq!(t.grid[0][0].ch, 'A');
        assert_eq!(t.grid[0][1].ch, 'B');
        assert_eq!(t.cursor_col, 2);

        // Kitty keyboard protocol (`CSI = 5 u` / `CSI < u`) NO debe restaurar el cursor a (0,0).
        t.feed_bytes(b"\x1b[=5u\x1b[<u\x1b[2 qC");
        assert_eq!(t.grid[0][2].ch, 'C');
        assert_eq!(t.cursor_col, 3);

        // SGR Truecolor separado por `:` (`38:2::R:G:B` y `38:5:N`).
        t.feed_bytes(b"\x1b[38:2::255:123:28mF\x1b[0m");
        assert_eq!(t.grid[0][3].ch, 'F');
        assert_eq!(t.grid[0][3].fg, Some(Rgba8::new(255, 123, 28, 255)));
    }

    #[test]
    fn extracts_terminal_selection_and_parses_clickable_file_links() {
        let mut t = headless_terminal(50, 4);
        t.feed_bytes(b"error --> Cargo.toml:12:4 failed\r\nsegunda linea");
        t.start_selection(0, 10);
        t.update_selection(0, 24);
        assert_eq!(t.selected_text().as_deref(), Some("Cargo.toml:12:4"));

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let link = t.link_at(0, 14, &root).expect("debe detectar Cargo.toml:12:4");
        assert!(link.path.ends_with("Cargo.toml"));
        assert_eq!(link.line, Some(12));
        assert_eq!(link.col, Some(4));
        assert_eq!(link.start_col, 10);
        assert_eq!(link.end_col, 25);
    }
}
