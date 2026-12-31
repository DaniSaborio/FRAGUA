//! Utilidades de texto, tabulaciones, columnas visuales y fuentes monoespaciadas.
//!
//! Mantiene la correspondencia exacta entre índices de caracteres en el `Rope`,
//! columnas visuales (con tabs expandidos) y posiciones de clic en pantalla.

use glyphon::{Attrs, Buffer, FontSystem, Shaping, TextArea, TextBounds, Weight};

use crate::syntax::HighlightSpan;
use crate::ui::{Rect, Rgba8};

/// Da forma al texto de un botón pill usando el tamaño de su rectángulo.
pub fn shape_pill_buf(
    font_system: &mut FontSystem,
    buf: &mut Buffer,
    rect: Rect,
    text: &str,
    attrs: &Attrs<'_>,
    col: Rgba8,
) {
    if rect.w <= 0.0 {
        return;
    }
    buf.set_size(Some(rect.w), Some(rect.h));
    buf.set_text(
        text,
        &attrs.clone().color(col.to_glyphon()),
        Shaping::Advanced,
        None,
    );
    buf.shape_until_scroll(font_system, false);
}

/// Construye un [`TextArea`] centrado horizontal y verticalmente dentro de un botón pill.
pub fn centered_pill_area<'a>(
    buf: &'a Buffer,
    rect: Rect,
    line_height: f32,
    scale: f32,
    default_color: Rgba8,
) -> Option<TextArea<'a>> {
    if rect.w <= 0.0 {
        return None;
    }
    let line_w = buf.layout_runs().next().map(|r| r.line_w).unwrap_or(0.0);
    let lx = rect.x + ((rect.w - line_w) * 0.5).max(4.0 * scale);
    let ly = rect.y + ((rect.h - line_height) * 0.5).max(0.0);
    Some(TextArea {
        buffer: buf,
        left: lx,
        top: ly,
        scale: 1.0,
        bounds: rect_bounds(rect),
        default_color: default_color.to_glyphon(),
        custom_glyphs: &[],
    })
}

/// Fuentes pixel-art vectoriales **Cozette** embebidas en el binario (licencia MIT, cero caché en disco).
const COZETTE_REGULAR_TTF: &[u8] = include_bytes!("../../../assets/fonts/CozetteVector.ttf");
const COZETTE_BOLD_TTF: &[u8] = include_bytes!("../../../assets/fonts/CozetteVectorBold.ttf");

/// Registra en memoria las fuentes Cozette embebidas dentro de `font_system`.
pub fn load_embedded_fonts(font_system: &mut FontSystem) {
    font_system
        .db_mut()
        .load_font_data(COZETTE_REGULAR_TTF.to_vec());
    font_system
        .db_mut()
        .load_font_data(COZETTE_BOLD_TTF.to_vec());
}

/// Busca la fuente monoespaciada preferida (`FRAGUA_FONT` > Cozette > fallbacks del sistema)
/// devolviendo `(familia, peso_real)` para que `cosmic-text` haga match exacto (ej. `Weight(500)` en CozetteVector).
pub fn detect_preferred_mono(font_system: &FontSystem) -> Option<(String, Weight)> {
    if let Ok(custom) = std::env::var("FRAGUA_FONT") {
        let wanted = custom.trim();
        if !wanted.is_empty() {
            if let Some(found) = find_family_with_weight(font_system, wanted) {
                return Some(found);
            }
        }
    }

    let candidates = [
        "CozetteVector",
        "CozetteCrossedSevenVector",
        "CozetteHiDpi",
        "Cozette",
        "JetBrains Mono",
        "Iosevka Nerd Font Mono",
        "Fira Code",
        "Cascadia Mono",
        "Adwaita Mono",
        "Noto Sans Mono",
    ];
    for wanted in candidates {
        if let Some(found) = find_family_with_weight(font_system, wanted) {
            return Some(found);
        }
    }
    None
}

/// Resuelve la familia en negrita dedicada cuando existe como familia separada (ej. `CozetteVectorBold`).
pub fn detect_preferred_mono_bold(
    font_system: &FontSystem,
    base_family: Option<&str>,
) -> Option<(String, Weight)> {
    let base = base_family?;
    if base.eq_ignore_ascii_case("CozetteVector") {
        return find_family_with_weight(font_system, "CozetteVectorBold");
    }
    None
}

fn find_family_with_weight(font_system: &FontSystem, wanted: &str) -> Option<(String, Weight)> {
    let mut best: Option<(String, Weight, u16)> = None;
    for face in font_system.db().faces() {
        if face.style != glyphon::Style::Normal {
            continue;
        }
        if let Some((fam, _)) = face
            .families
            .iter()
            .find(|(fam, _)| fam.eq_ignore_ascii_case(wanted))
        {
            let dist = face.weight.0.abs_diff(Weight::NORMAL.0);
            if best.as_ref().is_none_or(|(_, _, b_dist)| dist < *b_dist) {
                best = Some((fam.clone(), face.weight, dist));
            }
        }
    }
    best.map(|(fam, weight, _)| (fam, weight))
}

/// Convierte un [`Rect`] en [`TextBounds`] de recorte para `glyphon`.
pub fn rect_bounds(r: Rect) -> TextBounds {
    TextBounds {
        left: r.x.floor() as i32,
        top: r.y.floor() as i32,
        right: r.right().ceil() as i32,
        bottom: r.bottom().ceil() as i32,
    }
}

/// Expande los caracteres `\t` de una línea a espacios respetando paradas de `tab_width`.
pub fn expand_tabs(line: &str, tab_width: usize) -> String {
    if !line.contains('\t') {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + 8);
    let mut col = 0;
    for ch in line.chars() {
        if ch == '\t' {
            let spaces = tab_width - (col % tab_width);
            for _ in 0..spaces {
                out.push(' ');
            }
            col += spaces;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

/// Convierte una columna en caracteres crudos a columna visual (considerando tabs).
pub fn visual_col_for_char_col(raw_line: &str, char_col: usize, tab_width: usize) -> usize {
    let mut visual = 0;
    for ch in raw_line.chars().take(char_col) {
        if ch == '\t' {
            visual += tab_width - (visual % tab_width);
        } else {
            visual += 1;
        }
    }
    visual
}

/// Inversa de [`visual_col_for_char_col`]: traduce una columna visual (clic) a índice de carácter.
pub fn char_col_for_visual_col(raw_line: &str, target_visual: usize, tab_width: usize) -> usize {
    let mut visual = 0;
    for (idx, ch) in raw_line.chars().enumerate() {
        let step = if ch == '\t' {
            tab_width - (visual % tab_width)
        } else {
            1
        };
        if visual + step / 2 >= target_visual {
            return idx;
        }
        visual += step;
    }
    raw_line.chars().count()
}

/// Añade a `out` los segmentos coloreados de una línea tras aplicar desplazamiento horizontal `scroll_x`.
pub fn append_scrolled_line_spans(
    line: &str,
    spans: &[HighlightSpan],
    scroll_x: usize,
    default_color: Rgba8,
    out: &mut Vec<(String, Rgba8)>,
) {
    let start_byte = match line.char_indices().nth(scroll_x) {
        Some((b, _)) => b,
        None => return,
    };
    let end_byte = line.len();
    if start_byte >= end_byte {
        return;
    }

    let mut cursor = start_byte;
    for span in spans {
        if span.range.end <= cursor {
            continue;
        }
        if span.range.start >= end_byte {
            break;
        }
        let s = span.range.start.max(cursor).min(end_byte);
        let e = span.range.end.min(end_byte);
        if s > cursor {
            if let Some(seg) = line.get(cursor..s) {
                out.push((seg.to_string(), default_color));
            }
        }
        if e > s {
            if let Some(seg) = line.get(s..e) {
                out.push((seg.to_string(), span.color));
            }
            cursor = e;
        }
    }

    if cursor < end_byte {
        if let Some(seg) = line.get(cursor..end_byte) {
            out.push((seg.to_string(), default_color));
        }
    }
}

/// Añade a `out` los segmentos coloreados de una ventana `[start_col, end_col)` de `line` (Word Wrap).
pub fn append_windowed_line_spans(
    line: &str,
    spans: &[HighlightSpan],
    start_col: usize,
    end_col: usize,
    default_color: Rgba8,
    out: &mut Vec<(String, Rgba8)>,
) {
    if start_col >= end_col {
        return;
    }
    let start_byte = match line.char_indices().nth(start_col) {
        Some((b, _)) => b,
        None => return,
    };
    let end_byte = line
        .char_indices()
        .nth(end_col)
        .map(|(b, _)| b)
        .unwrap_or(line.len());
    if start_byte >= end_byte {
        return;
    }

    let mut cursor = start_byte;
    for span in spans {
        if span.range.end <= cursor {
            continue;
        }
        if span.range.start >= end_byte {
            break;
        }
        let s = span.range.start.max(cursor).min(end_byte);
        let e = span.range.end.min(end_byte);
        if s > cursor
            && let Some(seg) = line.get(cursor..s)
        {
            out.push((seg.to_string(), default_color));
        }
        if e > s {
            if let Some(seg) = line.get(s..e) {
                out.push((seg.to_string(), span.color));
            }
            cursor = e;
        }
    }

    if cursor < end_byte
        && let Some(seg) = line.get(cursor..end_byte)
    {
        out.push((seg.to_string(), default_color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_selects_embedded_cozette_vector_fonts() {
        let mut fs = FontSystem::new();
        load_embedded_fonts(&mut fs);
        let (mono_name, mono_weight) = detect_preferred_mono(&fs).expect("CozetteVector esperada");
        assert_eq!(mono_name, "CozetteVector");
        let (bold_name, bold_weight) =
            detect_preferred_mono_bold(&fs, Some(&mono_name)).expect("CozetteVectorBold esperada");
        assert_eq!(bold_name, "CozetteVectorBold");

        let coz_reg_id = fs
            .db()
            .faces()
            .find(|f| f.families.iter().any(|(n, _)| n == "CozetteVector"))
            .expect("face CozetteVector")
            .id;
        let coz_bold_id = fs
            .db()
            .faces()
            .find(|f| f.families.iter().any(|(n, _)| n == "CozetteVectorBold"))
            .expect("face CozetteVectorBold")
            .id;

        let mut swash = glyphon::SwashCache::new();
        for (fam, weight, expected_id) in [
            (mono_name.as_str(), mono_weight, coz_reg_id),
            (bold_name.as_str(), bold_weight, coz_bold_id),
        ] {
            let mut buf = Buffer::new(&mut fs, glyphon::Metrics::new(18.0, 26.0));
            buf.set_size(Some(400.0), Some(100.0));
            let attrs = Attrs::new()
                .family(glyphon::Family::Name(fam))
                .weight(weight);
            buf.set_text(
                "fn main() { println!(\"Hola Fragua\"); }",
                &attrs,
                Shaping::Advanced,
                None,
            );
            buf.shape_until_scroll(&mut fs, false);

            let mut used_expected = 0usize;
            let mut rasterized = 0usize;
            for run in buf.layout_runs() {
                for g in run.glyphs {
                    if g.font_id == expected_id {
                        used_expected += 1;
                    }
                    let phys = g.physical((0.0, 0.0), 1.0);
                    if let Some(img) = swash.get_image(&mut fs, phys.cache_key) {
                        if img.placement.width > 0 && img.placement.height > 0 {
                            rasterized += 1;
                        }
                    }
                }
            }
            assert_eq!(used_expected, 38, "{fam} debe moldear todos los glifos");
            assert!(rasterized > 25, "{fam} debe rasterizar sus glifos");
        }
    }
}
