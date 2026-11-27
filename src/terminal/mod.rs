//! Terminal PTY integrada en memoria (`terminal`).
//!
//! Organizada en tres subcomponentes claros:
//! - [`TerminalState`] (este archivo): rejilla visible, scrollback (2000 líneas),
//!   comandos rápidos contextuales ([`QuickCommand`]) y traducción de teclado.
//! - [`ansi`]: Emulador VT100/ANSI (colores 16/256/Truecolor, CSI, OSC, pantalla alterna).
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
use crate::terminal::pty::{PtyProcess, detect_shell, spawn_pty};
use crate::ui::Rgba8;

pub use ansi::resolve_cell_colors;

pub(crate) const MAX_SCROLLBACK: usize = 2000;

/// Comando rápido de un clic mostrado debajo de la terminal integrada.
#[derive(Debug, Clone)]
pub struct QuickCommand {
    pub label: String,
    pub command: String,
    pub accent: QuickAccent,
}

/// Color de acento visual para cada botón de comando rápido.
#[derive(Debug, Clone, Copy)]
pub enum QuickAccent {
    Orange,
    Cyan,
    Yellow,
    Green,
}

impl QuickCommand {
    /// Elige 4 comandos útiles según el tipo de proyecto detectado en `root`.
    pub fn for_workspace(root: &Path) -> [QuickCommand; 4] {
        if root.join("Cargo.toml").exists() {
            [
                QuickCommand {
                    label: "cargo check".into(),
                    command: "cargo check".into(),
                    accent: QuickAccent::Orange,
                },
                QuickCommand {
                    label: "cargo test".into(),
                    command: "cargo test".into(),
                    accent: QuickAccent::Green,
                },
                QuickCommand {
                    label: "git status".into(),
                    command: "git status -sb".into(),
                    accent: QuickAccent::Cyan,
                },
                QuickCommand {
                    label: "ls -la".into(),
                    command: "ls -la".into(),
                    accent: QuickAccent::Yellow,
                },
            ]
        } else if root.join("package.json").exists() {
            [
                QuickCommand {
                    label: "npm test".into(),
                    command: "npm test".into(),
                    accent: QuickAccent::Green,
                },
                QuickCommand {
                    label: "git status".into(),
                    command: "git status -sb".into(),
                    accent: QuickAccent::Cyan,
                },
                QuickCommand {
                    label: "ls -la".into(),
                    command: "ls -la".into(),
                    accent: QuickAccent::Yellow,
                },
                QuickCommand {
                    label: "pwd".into(),
                    command: "pwd".into(),
                    accent: QuickAccent::Orange,
                },
            ]
        } else if root.join("composer.json").exists() {
            [
                QuickCommand {
                    label: "composer test".into(),
                    command: "composer test".into(),
                    accent: QuickAccent::Green,
                },
                QuickCommand {
                    label: "php -v".into(),
                    command: "php -v".into(),
                    accent: QuickAccent::Orange,
                },
                QuickCommand {
                    label: "git status".into(),
                    command: "git status -sb".into(),
                    accent: QuickAccent::Cyan,
                },
                QuickCommand {
                    label: "ls -la".into(),
                    command: "ls -la".into(),
                    accent: QuickAccent::Yellow,
                },
            ]
        } else {
            [
                QuickCommand {
                    label: "git status".into(),
                    command: "git status -sb".into(),
                    accent: QuickAccent::Cyan,
                },
                QuickCommand {
                    label: "ls -la".into(),
                    command: "ls -la".into(),
                    accent: QuickAccent::Orange,
                },
                QuickCommand {
                    label: "pwd".into(),
                    command: "pwd".into(),
                    accent: QuickAccent::Yellow,
                },
                QuickCommand {
                    label: "uname -sr".into(),
                    command: "uname -sr".into(),
                    accent: QuickAccent::Green,
                },
            ]
        }
    }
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
    pub quick_commands: [QuickCommand; 4],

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
        wake: F,
    ) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let cols = cols.max(16);
        let rows = rows.max(4);
        let shell_path = detect_shell();
        let shell_label = Path::new(&shell_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sh")
            .to_ascii_uppercase();
        let quick_commands = QuickCommand::for_workspace(&workspace_root);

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
            quick_commands,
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

    /// Cambia el directorio del proyecto, actualiza los comandos rápidos y reinicia el shell ahí.
    pub fn open_workspace(&mut self, root: PathBuf) {
        self.workspace_root = root;
        self.quick_commands = QuickCommand::for_workspace(&self.workspace_root);
        self.restart();
    }

    fn spawn_shell(&mut self) {
        self.pty = None;
        let shell_path = detect_shell();
        match spawn_pty(
            &shell_path,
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
                let msg = format!("\r\n[Terminal] Error iniciando PTY ({shell_path}): {err}\r\n");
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
        let seq: Option<&[u8]> = match &event.logical_key {
            Key::Named(NamedKey::Enter) => Some(b"\r"),
            Key::Named(NamedKey::Backspace) => {
                if alt {
                    Some(b"\x1b\x7f")
                } else {
                    Some(b"\x7f")
                }
            }
            Key::Named(NamedKey::Tab) => {
                if shift {
                    Some(b"\x1b[Z")
                } else {
                    Some(b"\t")
                }
            }
            Key::Named(NamedKey::Escape) => Some(b"\x1b"),
            Key::Named(NamedKey::ArrowUp) => Some(if app { b"\x1bOA" } else { b"\x1b[A" }),
            Key::Named(NamedKey::ArrowDown) => Some(if app { b"\x1bOB" } else { b"\x1b[B" }),
            Key::Named(NamedKey::ArrowRight) => Some(if app { b"\x1bOC" } else { b"\x1b[C" }),
            Key::Named(NamedKey::ArrowLeft) => Some(if app { b"\x1bOD" } else { b"\x1b[D" }),
            Key::Named(NamedKey::Home) => Some(if app { b"\x1bOH" } else { b"\x1b[H" }),
            Key::Named(NamedKey::End) => Some(if app { b"\x1bOF" } else { b"\x1b[F" }),
            Key::Named(NamedKey::Insert) => Some(b"\x1b[2~"),
            Key::Named(NamedKey::Delete) => Some(b"\x1b[3~"),
            Key::Named(NamedKey::PageUp) => Some(b"\x1b[5~"),
            Key::Named(NamedKey::PageDown) => Some(b"\x1b[6~"),
            Key::Named(NamedKey::Space) => {
                if ctrl {
                    Some(b"\x00")
                } else {
                    Some(b" ")
                }
            }
            _ => None,
        };

        if let Some(bytes) = seq {
            self.write_bytes(bytes);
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
            quick_commands: QuickCommand::for_workspace(Path::new(".")),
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
}
