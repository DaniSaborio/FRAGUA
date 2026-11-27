//! Banner pixel art ANSI Truecolor de **ForgeSH** para la terminal PTY integrada.
//!
//! Renderiza un emblema 12×12 píxeles (yunque + llama de fragua) mediante medios bloques
//! Unicode (`▀`, `▄`, `█`) con colores RGB de 24 bits junto al logotipo pixel art `FORGESH`.

use std::fmt::Write as _;
use std::path::Path;

use crate::app::welcome::shorten_home;
use crate::ui::Rgba8;

/// Matriz 12×12 del icono pixel art de ForgeSH / Fragua (llama de fragua sobre yunque de acero).
pub const ANVIL_PIXELS: [&str; 12] = [
    ".....Y..C...",
    "....OYO.....",
    "...ROYYO....",
    "...ROYYOR...",
    ".C..ROOR....",
    "............",
    ".LLLLLLLLLL.",
    "LMMMMMMMMMMM",
    "..DMMMMMMMD.",
    "....MMMM....",
    "...MMMMMM...",
    "..DDDDDDDD..",
];

/// Logotipo pixel art `FORGESH` (5 filas de píxeles × 28 columnas).
/// Los primeros 19 píxeles corresponden a `FORGE` (fuego) y los últimos 9 a `SH` (cian/índigo).
const WORDMARK_PIXELS: [&str; 6] = [
    "### ### ##. #### ### ### # #",
    "#.. #.# #.# #... #.. #.. #.#",
    "##. #.# ##. #.## ##. ### ###",
    "#.. #.# #.# #..# #.. ..# #.#",
    "#.. ### #.# #### ### ### #.#",
    "............................",
];

pub fn anvil_color(ch: u8) -> Option<(u8, u8, u8)> {
    match ch {
        b'Y' => Some((255, 224, 71)),  // Núcleo amarillo incandescente
        b'O' => Some((255, 123, 28)),  // Llama naranja Fragua
        b'R' => Some((255, 77, 109)),  // Brasa rojo coral
        b'C' => Some((0, 210, 255)),   // Chispa cian eléctrica
        b'L' => Some((224, 230, 245)), // Filo iluminado del yunque
        b'M' => Some((138, 148, 176)), // Acero medio del yunque
        b'D' => Some((78, 86, 114)),   // Base sombreada del yunque
        _ => None,
    }
}

/// Versión [`Rgba8`] del color de cada píxel del emblema para renderizado GPU directo.
pub fn anvil_pixel_rgba(ch: u8) -> Option<Rgba8> {
    anvil_color(ch).map(|(r, g, b)| Rgba8::new(r, g, b, 255))
}

fn wordmark_color(row: usize, col: usize, ch: u8) -> Option<(u8, u8, u8)> {
    if ch != b'#' {
        return None;
    }
    // `FORGE` (cols 0..20): degradado de fragua (oro → naranja → coral)
    // `SH` (cols 20..28): degradado eléctrico (cian → índigo)
    if col < 20 {
        match row {
            0 => Some((255, 218, 74)),
            1 => Some((255, 168, 44)),
            2 => Some((255, 123, 28)),
            3 => Some((255, 96, 62)),
            _ => Some((255, 77, 109)),
        }
    } else {
        match row {
            0 => Some((0, 230, 255)),
            1 => Some((0, 210, 255)),
            2 => Some((56, 176, 252)),
            3 => Some((99, 132, 246)),
            _ => Some((124, 108, 245)),
        }
    }
}

fn append_half_block_row<F>(out: &mut String, width: usize, mut pixel_at: F)
where
    F: FnMut(usize, bool) -> Option<(u8, u8, u8)>,
{
    for col in 0..width {
        let top = pixel_at(col, true);
        let bot = pixel_at(col, false);
        match (top, bot) {
            (None, None) => {
                out.push_str("\x1b[0m ");
            }
            (Some((r, g, b)), None) => {
                let _ = write!(out, "\x1b[0m\x1b[38;2;{r};{g};{b}m▀");
            }
            (None, Some((r, g, b))) => {
                let _ = write!(out, "\x1b[0m\x1b[38;2;{r};{g};{b}m▄");
            }
            (Some(t), Some(bt)) if t == bt => {
                let _ = write!(out, "\x1b[0m\x1b[38;2;{};{};{}m█", t.0, t.1, t.2);
            }
            (Some((tr, tg, tb)), Some((br, bg, bb))) => {
                let _ = write!(
                    out,
                    "\x1b[38;2;{tr};{tg};{tb}m\x1b[48;2;{br};{bg};{bb}m▀"
                );
            }
        }
    }
    out.push_str("\x1b[0m");
}

fn truncate_display(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return "…".into();
    }
    let keep = max_chars - 1;
    let tail: String = s.chars().skip(count.saturating_sub(keep)).collect();
    format!("…{tail}")
}

/// Genera el banner ANSI Truecolor en pixel art de **ForgeSH** adaptado al ancho `cols`.
pub fn build_forgesh_banner(cols: usize, shell_label: &str, workspace_root: &Path) -> String {
    let mut out = String::with_capacity(4096);
    let compact = cols < 43;
    let right_budget = cols.saturating_sub(15).max(12);
    let dir_short = truncate_display(&shorten_home(workspace_root), right_budget.saturating_sub(4).max(8));

    for term_row in 0..6 {
        let py_top = term_row * 2;
        let py_bot = py_top + 1;
        let top_bytes = ANVIL_PIXELS[py_top].as_bytes();
        let bot_bytes = ANVIL_PIXELS[py_bot].as_bytes();

        out.push(' ');
        append_half_block_row(&mut out, 12, |c, is_top| {
            let b = if is_top { top_bytes[c] } else { bot_bytes[c] };
            anvil_color(b)
        });
        out.push_str("  ");

        if !compact {
            match term_row {
                0..=2 => {
                    let wt = WORDMARK_PIXELS[py_top].as_bytes();
                    let wb = WORDMARK_PIXELS[py_bot].as_bytes();
                    append_half_block_row(&mut out, wt.len(), |c, is_top| {
                        let (r_idx, b) = if is_top {
                            (py_top, wt[c])
                        } else {
                            (py_bot, wb[c])
                        };
                        wordmark_color(r_idx, c, b)
                    });
                }
                3 => {
                    let _ = write!(
                        out,
                        "\x1b[38;2;255;123;28m━━━━━━━━━━━━\x1b[38;2;0;210;255m━━━━━━━━━━━━━━━━\x1b[0m"
                    );
                }
                4 => {
                    let _ = write!(
                        out,
                        "\x1b[1m\x1b[38;2;255;255;255mForgeSH\x1b[0m \x1b[38;2;113;113;122m·\x1b[0m \x1b[38;2;0;210;255m{shell_label}\x1b[0m \x1b[38;2;113;113;122m·\x1b[0m \x1b[38;2;20;241;201mPTY nativo\x1b[0m"
                    );
                }
                _ => {
                    let _ = write!(
                        out,
                        "\x1b[38;2;161;161;170mdir \x1b[38;2;255;209;59m{dir_short}\x1b[0m"
                    );
                }
            }
        } else {
            match term_row {
                1 => {
                    let _ = write!(
                        out,
                        "\x1b[1m\x1b[38;2;255;123;28mFORGE\x1b[38;2;0;210;255mSH\x1b[0m"
                    );
                }
                2 => {
                    let _ = write!(
                        out,
                        "\x1b[38;2;255;123;28m━━━━\x1b[38;2;0;210;255m━━━━\x1b[0m"
                    );
                }
                3 => {
                    let _ = write!(
                        out,
                        "\x1b[38;2;0;210;255m{shell_label}\x1b[0m \x1b[38;2;20;241;201mPTY\x1b[0m"
                    );
                }
                4 => {
                    let _ = write!(out, "\x1b[38;2;255;209;59m{dir_short}\x1b[0m");
                }
                _ => {}
            }
        }

        out.push_str("\x1b[0m\r\n");
    }

    out.push_str("\x1b[0m\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_full_and_compact_forgesh_pixel_banners() {
        let full = build_forgesh_banner(48, "BASH", Path::new("/tmp/proyecto"));
        assert!(full.contains("ForgeSH"));
        assert!(full.contains("BASH"));
        assert!(full.contains('▀') || full.contains('█'));

        let compact = build_forgesh_banner(30, "ZSH", Path::new("/tmp/proyecto"));
        assert!(compact.contains("FORGE"));
        assert!(compact.contains("SH"));
        assert!(compact.contains("ZSH"));
    }
}
