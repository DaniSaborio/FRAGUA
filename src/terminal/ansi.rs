//! Parser VT100 / ANSI y paleta de colores para la terminal integrada (`ansi`).
//!
//! Implementa la máquina de estados que interpreta secuencias de control (`CSI`, `OSC`, `SGR`),
//! UTF-8 fragmentado entre lecturas, pantalla alterna (`?1049h`/`?1049l`) y colores
//! ANSI de 16, 256 y 24 bits (Truecolor).

use crate::terminal::{CellStyle, MAX_SCROLLBACK, ParserMode, TermCell, TerminalState};
use crate::ui::{Rgba8, Theme};

impl TerminalState {
    /// Alimenta una secuencia de bytes provenientes del PTY en la máquina de estados VT100.
    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.process_byte(b);
        }
    }

    fn process_byte(&mut self, b: u8) {
        match self.parser {
            ParserMode::Ground => self.process_ground(b),
            ParserMode::Escape => self.process_escape(b),
            ParserMode::EscapeCharset => {
                self.parser = ParserMode::Ground;
            }
            ParserMode::Csi => self.process_csi(b),
            ParserMode::Osc => {
                if b == 0x07 {
                    self.finish_osc();
                    self.parser = ParserMode::Ground;
                } else if b == 0x1b {
                    self.parser = ParserMode::OscEsc;
                } else if self.osc_buf.len() < 512 {
                    self.osc_buf.push(b);
                }
            }
            ParserMode::OscEsc => {
                if b == b'\\' {
                    self.finish_osc();
                }
                self.osc_buf.clear();
                self.parser = ParserMode::Ground;
            }
            ParserMode::Dcs => {
                if b == 0x1b {
                    self.parser = ParserMode::DcsEsc;
                } else if b == 0x07 || b == 0x18 || b == 0x1a {
                    self.parser = ParserMode::Ground;
                }
            }
            ParserMode::DcsEsc => {
                if b == b'\\' {
                    self.parser = ParserMode::Ground;
                } else if b != 0x1b {
                    self.parser = ParserMode::Dcs;
                }
            }
        }
    }

    fn process_ground(&mut self, b: u8) {
        if !self.utf8_buf.is_empty() {
            if (b & 0xC0) == 0x80 {
                self.utf8_buf.push(b);
                let expected = utf8_expected_len(self.utf8_buf[0]);
                if self.utf8_buf.len() >= expected {
                    if let Ok(s) = std::str::from_utf8(&self.utf8_buf) {
                        let chars: Vec<char> = s.chars().collect();
                        self.utf8_buf.clear();
                        for ch in chars {
                            self.put_char(ch);
                        }
                    } else {
                        self.utf8_buf.clear();
                    }
                }
                return;
            } else {
                // Secuencia UTF-8 interrumpida; descartar y procesar el byte actual.
                self.utf8_buf.clear();
            }
        }

        match b {
            0x1b => self.parser = ParserMode::Escape,
            0x07 => {} // BEL
            0x08 => {
                // BS
                self.pending_wrap = false;
                if self.cursor_col > 0 {
                    self.cursor_col -= 1;
                }
            }
            0x09 => {
                // TAB
                self.pending_wrap = false;
                let next_tab = ((self.cursor_col / 8) + 1) * 8;
                self.cursor_col = next_tab.min(self.cols.saturating_sub(1));
            }
            0x0A..=0x0C => self.line_feed(),
            0x0D => {
                // CR
                self.pending_wrap = false;
                self.cursor_col = 0;
            }
            0x20..=0x7E => self.put_char(b as char),
            0xC2..=0xF4 => {
                self.utf8_buf.clear();
                self.utf8_buf.push(b);
            }
            _ => {}
        }
    }

    fn process_escape(&mut self, b: u8) {
        match b {
            b'[' => {
                self.csi_buf.clear();
                self.parser = ParserMode::Csi;
            }
            b']' => {
                self.osc_buf.clear();
                self.parser = ParserMode::Osc;
            }
            b'P' | b'_' | b'^' | b'X' => {
                // DCS (XTGETTCAP en fish 4.x), APC, PM, SOS: consumir hasta ST (`ESC \`).
                self.parser = ParserMode::Dcs;
            }
            b'(' | b')' | b'*' | b'+' => {
                self.parser = ParserMode::EscapeCharset;
            }
            b'7' => {
                self.saved_cursor = (self.cursor_row, self.cursor_col);
                self.parser = ParserMode::Ground;
            }
            b'8' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows.saturating_sub(1));
                self.cursor_col = self.saved_cursor.1.min(self.cols.saturating_sub(1));
                self.pending_wrap = false;
                self.parser = ParserMode::Ground;
            }
            b'M' => {
                // Reverse Index
                self.pending_wrap = false;
                if self.cursor_row == self.scroll_top {
                    self.scroll_down_region(1);
                } else if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                }
                self.parser = ParserMode::Ground;
            }
            b'D' => {
                self.line_feed();
                self.parser = ParserMode::Ground;
            }
            b'E' => {
                self.cursor_col = 0;
                self.line_feed();
                self.parser = ParserMode::Ground;
            }
            b'c' => {
                self.clear_all();
                self.style = CellStyle::default();
                self.parser = ParserMode::Ground;
            }
            _ => {
                self.parser = ParserMode::Ground;
            }
        }
    }

    fn process_csi(&mut self, b: u8) {
        if (0x40..=0x7E).contains(&b) {
            let final_byte = b;
            let raw = std::mem::take(&mut self.csi_buf);
            self.parser = ParserMode::Ground;
            self.execute_csi(&raw, final_byte);
        } else if self.csi_buf.len() < 128 {
            self.csi_buf.push(b);
        }
    }

    fn finish_osc(&mut self) {
        let text = String::from_utf8_lossy(&self.osc_buf).into_owned();
        self.osc_buf.clear();
        if let Some((code, rest)) = text.split_once(';') {
            match code {
                "0" | "2" => {
                    let trimmed = rest.trim();
                    if !trimmed.is_empty() {
                        self.title = Some(trimmed.to_string());
                    }
                }
                "11" if rest.trim() == "?" => {
                    // Responder color de fondo oscuro (#0D0F14) para que fish elija paleta oscura.
                    self.reply_pty(b"\x1b]11;rgb:0d0d/0f0f/1414\x1b\\");
                }
                _ => {}
            }
        }
    }

    fn execute_csi(&mut self, raw: &[u8], final_byte: u8) {
        let s = std::str::from_utf8(raw).unwrap_or("");
        let (private, param_str) = if let Some(stripped) = s.strip_prefix('?') {
            (true, stripped)
        } else if s.starts_with('>') || s.starts_with('<') || s.starts_with('=') {
            // Secondary DA, Kitty keyboard protocol (`CSI = ... u` / `CSI < u`), modifyOtherKeys:
            // ignorar de forma segura sin disparar comandos estándar como `CSI u` (restore cursor).
            return;
        } else {
            (false, s)
        };

        // Secuencias con bytes intermedios (ej. `CSI 2 SP q` DECSCUSR, `CSI ? ... $ p` DECRQM):
        // ignorarlas con seguridad para evitar efectos secundarios en el cursor.
        if param_str
            .bytes()
            .any(|b| !(b.is_ascii_digit() || b == b';' || b == b':'))
        {
            return;
        }

        if !private && final_byte == b'm' {
            self.apply_sgr_str(param_str);
            return;
        }

        let params: Vec<u16> = if param_str.is_empty() {
            Vec::new()
        } else {
            param_str
                .split(';')
                .map(|p| p.split(':').next().unwrap_or("").parse::<u16>().unwrap_or(0))
                .collect()
        };

        let p = |idx: usize, default: usize| -> usize {
            params
                .get(idx)
                .copied()
                .map(|v| if v == 0 { default } else { v as usize })
                .unwrap_or(default)
        };

        if private {
            match final_byte {
                b'h' => {
                    for &mode in &params {
                        match mode {
                            1 => self.app_cursor_keys = true,
                            25 => self.cursor_visible = true,
                            47 | 1047 | 1049 => self.enter_alt_screen(),
                            2004 => self.bracketed_paste = true,
                            _ => {}
                        }
                    }
                }
                b'l' => {
                    for &mode in &params {
                        match mode {
                            1 => self.app_cursor_keys = false,
                            25 => self.cursor_visible = false,
                            47 | 1047 | 1049 => self.leave_alt_screen(),
                            2004 => self.bracketed_paste = false,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        match final_byte {
            b'A' => {
                // CUU
                self.pending_wrap = false;
                let n = p(0, 1);
                self.cursor_row = self.cursor_row.saturating_sub(n).max(self.scroll_top);
            }
            b'B' => {
                // CUD
                self.pending_wrap = false;
                let n = p(0, 1);
                self.cursor_row = (self.cursor_row + n).min(self.scroll_bottom);
            }
            b'C' => {
                // CUF
                self.pending_wrap = false;
                let n = p(0, 1);
                self.cursor_col = (self.cursor_col + n).min(self.cols.saturating_sub(1));
            }
            b'D' => {
                // CUB
                self.pending_wrap = false;
                let n = p(0, 1);
                self.cursor_col = self.cursor_col.saturating_sub(n);
            }
            b'E' => {
                // CNL
                self.pending_wrap = false;
                let n = p(0, 1);
                self.cursor_row = (self.cursor_row + n).min(self.rows.saturating_sub(1));
                self.cursor_col = 0;
            }
            b'F' => {
                // CPL
                self.pending_wrap = false;
                let n = p(0, 1);
                self.cursor_row = self.cursor_row.saturating_sub(n);
                self.cursor_col = 0;
            }
            b'G' => {
                // CHA
                self.pending_wrap = false;
                let col = p(0, 1).saturating_sub(1);
                self.cursor_col = col.min(self.cols.saturating_sub(1));
            }
            b'H' | b'f' => {
                // CUP
                self.pending_wrap = false;
                let row = p(0, 1).saturating_sub(1);
                let col = p(1, 1).saturating_sub(1);
                self.cursor_row = row.min(self.rows.saturating_sub(1));
                self.cursor_col = col.min(self.cols.saturating_sub(1));
            }
            b'd' => {
                // VPA
                self.pending_wrap = false;
                let row = p(0, 1).saturating_sub(1);
                self.cursor_row = row.min(self.rows.saturating_sub(1));
            }
            b'J' => {
                // ED (Erase in Display)
                let mode = params.first().copied().unwrap_or(0);
                let blank = self.blank_cell();
                match mode {
                    0 => {
                        for c in self.cursor_col..self.cols {
                            self.grid[self.cursor_row][c] = blank;
                        }
                        for r in (self.cursor_row + 1)..self.rows {
                            self.grid[r].fill(blank);
                        }
                    }
                    1 => {
                        for r in 0..self.cursor_row {
                            self.grid[r].fill(blank);
                        }
                        for c in 0..=self.cursor_col.min(self.cols.saturating_sub(1)) {
                            self.grid[self.cursor_row][c] = blank;
                        }
                    }
                    2 | 3 => {
                        for r in 0..self.rows {
                            self.grid[r].fill(blank);
                        }
                        if mode == 3 && !self.in_alt_screen {
                            self.scrollback.clear();
                            self.scroll_offset = 0;
                        }
                    }
                    _ => {}
                }
            }
            b'K' => {
                // EL (Erase in Line)
                let mode = params.first().copied().unwrap_or(0);
                let blank = self.blank_cell();
                let r = self.cursor_row;
                match mode {
                    0 => {
                        for c in self.cursor_col..self.cols {
                            self.grid[r][c] = blank;
                        }
                    }
                    1 => {
                        for c in 0..=self.cursor_col.min(self.cols.saturating_sub(1)) {
                            self.grid[r][c] = blank;
                        }
                    }
                    2 => self.grid[r].fill(blank),
                    _ => {}
                }
            }
            b'L' => {
                // Insert Lines
                let n = p(0, 1).min(self.rows);
                let blank = self.blank_cell();
                if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
                    for _ in 0..n {
                        if self.scroll_bottom < self.grid.len() {
                            self.grid.remove(self.scroll_bottom);
                            self.grid.insert(self.cursor_row, vec![blank; self.cols]);
                        }
                    }
                }
            }
            b'M' => {
                // Delete Lines
                let n = p(0, 1).min(self.rows);
                let blank = self.blank_cell();
                if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
                    for _ in 0..n {
                        if self.cursor_row < self.grid.len() {
                            self.grid.remove(self.cursor_row);
                            self.grid
                                .insert(self.scroll_bottom, vec![blank; self.cols]);
                        }
                    }
                }
            }
            b'P' => {
                // Delete Chars
                let n = p(0, 1).min(self.cols);
                let blank = self.blank_cell();
                let row = &mut self.grid[self.cursor_row];
                let col = self.cursor_col.min(self.cols.saturating_sub(1));
                for _ in 0..n {
                    if col < row.len() {
                        row.remove(col);
                        row.push(blank);
                    }
                }
            }
            b'@' => {
                // Insert Chars
                let n = p(0, 1).min(self.cols);
                let blank = self.blank_cell();
                let row = &mut self.grid[self.cursor_row];
                let col = self.cursor_col.min(self.cols.saturating_sub(1));
                for _ in 0..n {
                    row.pop();
                    row.insert(col, blank);
                }
            }
            b'X' => {
                // Erase Chars
                let n = p(0, 1);
                let blank = self.blank_cell();
                let end = (self.cursor_col + n).min(self.cols);
                for c in self.cursor_col..end {
                    self.grid[self.cursor_row][c] = blank;
                }
            }
            b'S' => {
                let n = p(0, 1);
                self.scroll_up_region(n);
            }
            b'T' => {
                let n = p(0, 1);
                self.scroll_down_region(n);
            }
            b'r' => {
                // DECSTBM (Set Top and Bottom Margins)
                let top = p(0, 1).saturating_sub(1).min(self.rows.saturating_sub(1));
                let bottom = p(1, self.rows)
                    .saturating_sub(1)
                    .min(self.rows.saturating_sub(1));
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                } else {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows.saturating_sub(1);
                }
                self.cursor_row = 0;
                self.cursor_col = 0;
                self.pending_wrap = false;
            }
            b's' => {
                self.saved_cursor = (self.cursor_row, self.cursor_col);
            }
            b'u' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows.saturating_sub(1));
                self.cursor_col = self.saved_cursor.1.min(self.cols.saturating_sub(1));
                self.pending_wrap = false;
            }
            b'c' => {
                // DA1 (Primary Device Attributes): responder como VT220 con color ANSI
                // para evitar bloqueos de arranque en fish 4.x.
                if params.is_empty() || params.first().copied() == Some(0) {
                    self.reply_pty(b"\x1b[?62;22c");
                }
            }
            b'n' if params.first().copied() == Some(6) => {
                // DSR: Cursor Position Report (evita bloqueos en prompts fish/zsh/starship).
                let reply = format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                self.reply_pty(reply.as_bytes());
            }
            _ => {}
        }
    }

    fn apply_sgr_str(&mut self, param_str: &str) {
        if param_str.is_empty() {
            self.style = CellStyle::default();
            return;
        }

        let tokens: Vec<&str> = param_str.split(';').collect();
        let mut i = 0;
        while i < tokens.len() {
            let tok = tokens[i];
            if tok.contains(':') {
                let subs: Vec<Option<u16>> = tok
                    .split(':')
                    .map(|p| if p.is_empty() { None } else { p.parse::<u16>().ok() })
                    .collect();
                match subs.first().copied().flatten() {
                    Some(38) => {
                        if let Some(col) = parse_colon_extended_color(&subs[1..]) {
                            self.style.fg = Some(col);
                        }
                    }
                    Some(48) => {
                        if let Some(col) = parse_colon_extended_color(&subs[1..]) {
                            self.style.bg = Some(col);
                        }
                    }
                    _ => {}
                }
                i += 1;
                continue;
            }

            let code = if tok.is_empty() {
                0
            } else {
                match tok.parse::<u16>() {
                    Ok(v) => v,
                    Err(_) => {
                        i += 1;
                        continue;
                    }
                }
            };

            match code {
                0 => self.style = CellStyle::default(),
                1 => self.style.bold = true,
                2 => self.style.dim = true,
                7 => self.style.reverse = true,
                22 => {
                    self.style.bold = false;
                    self.style.dim = false;
                }
                27 => self.style.reverse = false,
                30..=37 => self.style.fg = Some(ansi_16_color((code - 30) as u8)),
                38 => {
                    let rest: Vec<u16> = tokens[i + 1..]
                        .iter()
                        .take(4)
                        .map(|t| t.parse::<u16>().unwrap_or(0))
                        .collect();
                    if let Some((col, consumed)) = parse_extended_color(&rest) {
                        self.style.fg = Some(col);
                        i += consumed;
                    }
                }
                39 => self.style.fg = None,
                40..=47 => self.style.bg = Some(ansi_16_color((code - 40) as u8)),
                48 => {
                    let rest: Vec<u16> = tokens[i + 1..]
                        .iter()
                        .take(4)
                        .map(|t| t.parse::<u16>().unwrap_or(0))
                        .collect();
                    if let Some((col, consumed)) = parse_extended_color(&rest) {
                        self.style.bg = Some(col);
                        i += consumed;
                    }
                }
                49 => self.style.bg = None,
                90..=97 => self.style.fg = Some(ansi_16_color((code - 90 + 8) as u8)),
                100..=107 => self.style.bg = Some(ansi_16_color((code - 100 + 8) as u8)),
                _ => {}
            }
            i += 1;
        }
    }

    fn enter_alt_screen(&mut self) {
        if self.in_alt_screen {
            return;
        }
        self.alt_grid = Some(std::mem::replace(
            &mut self.grid,
            vec![vec![TermCell::default(); self.cols]; self.rows],
        ));
        self.alt_cursor = Some((self.cursor_row, self.cursor_col));
        self.in_alt_screen = true;
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows.saturating_sub(1);
        self.pending_wrap = false;
    }

    fn leave_alt_screen(&mut self) {
        if !self.in_alt_screen {
            return;
        }
        if let Some(main_grid) = self.alt_grid.take() {
            self.grid = main_grid;
            if self.grid.len() != self.rows
                || self.grid.first().map(Vec::len).unwrap_or(0) != self.cols
            {
                let mut resized = vec![vec![TermCell::default(); self.cols]; self.rows];
                for (r, row) in self.grid.iter().take(self.rows).enumerate() {
                    let n = row.len().min(self.cols);
                    resized[r][..n].copy_from_slice(&row[..n]);
                }
                self.grid = resized;
            }
        }
        if let Some((r, c)) = self.alt_cursor.take() {
            self.cursor_row = r.min(self.rows.saturating_sub(1));
            self.cursor_col = c.min(self.cols.saturating_sub(1));
        }
        self.in_alt_screen = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows.saturating_sub(1);
        self.pending_wrap = false;
    }

    fn blank_cell(&self) -> TermCell {
        TermCell {
            ch: ' ',
            fg: None,
            bg: self.style.bg,
            bold: false,
            dim: false,
            reverse: false,
        }
    }

    fn put_char(&mut self, ch: char) {
        if self.pending_wrap {
            self.cursor_col = 0;
            self.line_feed();
            self.pending_wrap = false;
        }

        if self.cursor_row < self.rows && self.cursor_col < self.cols {
            self.grid[self.cursor_row][self.cursor_col] = TermCell {
                ch,
                fg: self.style.fg,
                bg: self.style.bg,
                bold: self.style.bold,
                dim: self.style.dim,
                reverse: self.style.reverse,
            };
        }

        if self.cursor_col + 1 >= self.cols {
            self.pending_wrap = true;
        } else {
            self.cursor_col += 1;
        }
    }

    fn line_feed(&mut self) {
        self.pending_wrap = false;
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn scroll_up_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows.saturating_sub(1));
        let bottom = self.scroll_bottom.min(self.rows.saturating_sub(1));
        if top > bottom {
            return;
        }
        for _ in 0..count {
            let removed = self.grid.remove(top);
            if !self.in_alt_screen && top == 0 && bottom == self.rows - 1 {
                if self.scrollback.len() >= MAX_SCROLLBACK {
                    self.scrollback.pop_front();
                }
                self.scrollback.push_back(removed);
                if self.scroll_offset > 0 {
                    self.scroll_offset = (self.scroll_offset + 1).min(self.scrollback.len());
                }
            }
            self.grid.insert(bottom, vec![TermCell::default(); self.cols]);
        }
    }

    fn scroll_down_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows.saturating_sub(1));
        let bottom = self.scroll_bottom.min(self.rows.saturating_sub(1));
        if top > bottom {
            return;
        }
        for _ in 0..count {
            self.grid.remove(bottom);
            self.grid.insert(top, vec![TermCell::default(); self.cols]);
        }
    }
}

/// Resuelve los colores efectivos `(fg, bg)` de una celda aplicando `bold`, `dim` y `reverse`.
pub fn resolve_cell_colors(cell: &TermCell, theme: &Theme) -> (Rgba8, Option<Rgba8>) {
    let mut fg = cell.fg.unwrap_or(theme.text_code);
    let mut bg = cell.bg;

    if cell.dim {
        fg = Rgba8::new(
            (fg.r as u16 * 65 / 100) as u8,
            (fg.g as u16 * 65 / 100) as u8,
            (fg.b as u16 * 65 / 100) as u8,
            fg.a,
        );
    } else if cell.bold && cell.fg.is_none() {
        fg = theme.text_primary;
    }

    if cell.reverse {
        let effective_bg = bg.unwrap_or(theme.bg_terminal);
        bg = Some(fg);
        fg = effective_bg;
    }

    (fg, bg)
}

fn utf8_expected_len(first: u8) -> usize {
    if first & 0xE0 == 0xC0 {
        2
    } else if first & 0xF0 == 0xE0 {
        3
    } else if first & 0xF8 == 0xF0 {
        4
    } else {
        1
    }
}

/// Paleta ANSI estándar de 16 colores armonizada con el tema oscuro.
pub(crate) fn ansi_16_color(idx: u8) -> Rgba8 {
    match idx {
        0 => Rgba8::hex(0x18181B),  // Black
        1 => Rgba8::hex(0xFF4D6D),  // Red
        2 => Rgba8::hex(0x14F1C9),  // Green
        3 => Rgba8::hex(0xFFD13B),  // Yellow
        4 => Rgba8::hex(0x6366F1),  // Blue
        5 => Rgba8::hex(0xC81DF5),  // Magenta
        6 => Rgba8::hex(0x00D2FF),  // Cyan
        7 => Rgba8::hex(0xD4D4D8),  // White
        8 => Rgba8::hex(0x71717A),  // Bright Black
        9 => Rgba8::hex(0xFF7B1C),  // Bright Red
        10 => Rgba8::hex(0x5EEAD4), // Bright Green
        11 => Rgba8::hex(0xFDE047), // Bright Yellow
        12 => Rgba8::hex(0x818CF8), // Bright Blue
        13 => Rgba8::hex(0xE879F9), // Bright Magenta
        14 => Rgba8::hex(0x67E8F9), // Bright Cyan
        _ => Rgba8::hex(0xFFFFFF),  // Bright White
    }
}

fn ansi_256_color(n: u8) -> Rgba8 {
    if n < 16 {
        return ansi_16_color(n);
    }
    if n >= 232 {
        let v = 8 + (n - 232) * 10;
        return Rgba8::new(v, v, v, 255);
    }
    let idx = n - 16;
    let r = idx / 36;
    let g = (idx % 36) / 6;
    let b = idx % 6;
    let map = |c: u8| if c == 0 { 0 } else { 55 + c * 40 };
    Rgba8::new(map(r), map(g), map(b), 255)
}

fn parse_extended_color(rest: &[u16]) -> Option<(Rgba8, usize)> {
    match rest.first().copied()? {
        5 => {
            let idx = *rest.get(1)? as u8;
            Some((ansi_256_color(idx), 2))
        }
        2 => {
            let r = *rest.get(1)? as u8;
            let g = *rest.get(2)? as u8;
            let b = *rest.get(3)? as u8;
            Some((Rgba8::new(r, g, b, 255), 4))
        }
        _ => None,
    }
}

/// Parsea colores extendidos con subparámetros separados por `:` (ITU T.416 / fish / kitty):
/// `38:5:n`, `38:2:cs:r:g:b` o `38:2:r:g:b`.
fn parse_colon_extended_color(rest: &[Option<u16>]) -> Option<Rgba8> {
    match rest.first().copied().flatten()? {
        5 => {
            let idx = rest.get(1).copied().flatten()? as u8;
            Some(ansi_256_color(idx))
        }
        2 => {
            let (r, g, b) = if rest.len() >= 5 {
                (
                    rest.get(2).copied().flatten()? as u8,
                    rest.get(3).copied().flatten()? as u8,
                    rest.get(4).copied().flatten()? as u8,
                )
            } else {
                (
                    rest.get(1).copied().flatten()? as u8,
                    rest.get(2).copied().flatten()? as u8,
                    rest.get(3).copied().flatten()? as u8,
                )
            };
            Some(Rgba8::new(r, g, b, 255))
        }
        _ => None,
    }
}
