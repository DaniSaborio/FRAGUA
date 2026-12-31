//! Construcción de la escena GPU (rectángulos y tarjetas) para la vista del editor.
//!
//! Cada sección visual está dividida en su propia función pequeña para facilitar
//! la lectura y el mantenimiento:
//! - [`push_top_search_bar`]: Barra superior dedicada únicamente al buscador `Ctrl+F`.
//! - [`push_sidebar`]: Panel izquierdo de archivos y tarjeta de resumen.
//! - [`push_code_editor`]: Área central de edición, selección, coincidencias y cursor.
//! - [`push_terminal_wing`]: Terminal PTY derecha a altura completa.
//! - [`push_bottom_bar`]: Barra inferior con toda la información y botones de control.
//! - [`push_finder_overlay`]: Modal flotante `Ctrl+P`.

use crate::diagnostics::{diagnostic_counts, diagnostic_on_line};
use crate::editor::{EditorState, WrappedRow};
use crate::input::FocusTarget;
use crate::lsp::client::LspServerKind;
use crate::lsp::protocol::{LspSeverity, utf16_col_to_char_col};
use crate::lsp::{
    CodeActionPopup, CompletionPopup, HoverPopup, LspManager, LspServerModal, LspServerRowState,
    LspStatusState, RenamePrompt, SignatureHelpPopup,
};
use crate::renderer::rects::RectRenderer;
use crate::renderer::text::TextLayer;
use crate::renderer::text::helpers::visual_col_for_char_col;
use crate::terminal::{TerminalState, resolve_cell_colors};
use crate::ui::layout::{FINDER_HEADER_H, LSP_MODAL_HEADER_H, SIDEBAR_HEADER_H, TERM_HEADER_H};
use crate::ui::{EditorLayout, Rect, Rgba8, Theme};
use crate::workspace::{FuzzyFinder, GlobalSearch, WorkspaceExplorer};

/// Máximo de filas visibles simultáneamente en el popup de autocompletado LSP.
pub const LSP_COMPLETION_MAX_ROWS: usize = 8;

/// Altura física de cada fila de servidor dentro del Gestor de Servidores LSP.
pub fn lsp_modal_row_height(scale: f32) -> f32 {
    (38.0 * scale).round().max(28.0)
}

/// Rellena `rects` con todas las capas de la vista del editor.
///
/// Devuelve `(base_rect_end, overlay_rect_end)` para renderizar primero la UI base
/// (y su texto) y luego los modales flotantes por encima.
#[allow(clippy::too_many_arguments)]
pub fn build_editor_scene(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    focus: FocusTarget,
    hover_pos: (f32, f32),
    ctrl_held: bool,
    editor: &EditorState,
    terminal: &TerminalState,
    explorer: &WorkspaceExplorer,
    finder: Option<&FuzzyFinder>,
    global_search: Option<&GlobalSearch>,
    lsp: &LspManager,
    lsp_modal: Option<&LspServerModal>,
) -> (u32, u32) {
    rects.clear();
    let modal_open = finder.is_some()
        || global_search.is_some()
        || lsp_modal.is_some()
        || lsp.rename_prompt.is_some();
    let allow_hover = !modal_open;

    push_top_search_bar(rects, layout, theme, hover_pos, allow_hover, editor);
    push_sidebar(rects, text, layout, theme, hover_pos, allow_hover, editor, explorer);
    push_code_editor(
        rects,
        text,
        layout,
        theme,
        focus,
        hover_pos,
        allow_hover,
        editor,
        !modal_open,
    );
    push_terminal_wing(
        rects,
        text,
        layout,
        theme,
        focus,
        hover_pos,
        allow_hover,
        ctrl_held,
        terminal,
        &explorer.root,
    );
    push_bottom_bar(
        rects,
        layout,
        theme,
        focus,
        hover_pos,
        allow_hover,
        editor,
        lsp,
        lsp_modal.is_some(),
    );

    let base_rect_end = rects.len() as u32;

    if let Some(f) = finder {
        push_finder_overlay(rects, layout, theme, f);
    } else if let Some(gs) = global_search {
        push_global_search_overlay(rects, layout, theme, gs);
    } else if let Some(modal) = lsp_modal {
        push_lsp_manager_overlay(rects, layout, theme, hover_pos, editor, lsp, modal);
    } else if let Some(rename) = &lsp.rename_prompt {
        push_rename_overlay(rects, text, layout, theme, editor, rename);
    } else if let Some(ca) = &lsp.code_actions {
        push_code_action_overlay(rects, text, layout, theme, editor, ca);
    } else if let Some(popup) = &lsp.completion {
        push_completion_overlay(rects, text, layout, theme, editor, popup);
    } else if let Some(sig) = &lsp.signature_help {
        push_signature_overlay(rects, text, layout, theme, editor, sig);
    } else if let Some(hover) = &lsp.hover {
        push_hover_overlay(rects, text, layout, theme, editor, hover);
    }

    let overlay_rect_end = rects.len() as u32;
    (base_rect_end, overlay_rect_end)
}

/// 1. Barra superior: únicamente el buscador de código (`Ctrl+F`) y sus botones `[↑] [↓] [×]`.
fn push_top_search_bar(
    rects: &mut RectRenderer,
    layout: &EditorLayout,
    theme: &Theme,
    hover_pos: (f32, f32),
    allow_hover: bool,
    editor: &EditorState,
) {
    let scale = layout.scale;
    let pill_r = 0.0;
    let bw = (1.0 * scale).max(1.0);
    let (hx, hy) = hover_pos;

    let search_active = editor.search.active;
    let search_hover = allow_hover && layout.search_bar.contains(hx, hy);
    let fill = if search_active {
        theme.bg_panel
    } else if search_hover {
        theme.bg_panel_hover
    } else {
        theme.bg_elevated
    };
    let border = if search_active {
        theme.border_focus_editor
    } else if search_hover {
        theme.accent_primary.with_alpha(140)
    } else {
        theme.border
    };
    let search_bw = if search_active {
        (1.4 * scale).max(1.2)
    } else {
        bw
    };

    rects.push_card(layout.search_bar, fill, border, search_bw, 0.0);
    if search_active {
        rects.push_gradient_rect(
            Rect::new(
                layout.search_bar.x + search_bw,
                layout.search_bar.y + search_bw,
                (layout.search_bar.w - search_bw * 2.0).max(12.0),
                (2.0 * scale).max(1.5),
            ),
            theme.accent_primary,
            theme.accent_cyan,
            false,
            0.0,
        );
    }

    let has_matches = !editor.search.matches.is_empty();
    let has_query = search_active || !editor.search.query.is_empty();
    if editor.search.replace_mode {
        rects.push_pill(
            layout.btn_replace_one,
            has_matches,
            theme.accent_primary,
            allow_hover && layout.btn_replace_one.contains(hx, hy),
            theme,
            bw,
            pill_r,
        );
        rects.push_pill(
            layout.btn_replace_all,
            has_matches,
            theme.accent_orange,
            allow_hover && layout.btn_replace_all.contains(hx, hy),
            theme,
            bw,
            pill_r,
        );
    }
    rects.push_pill(
        layout.btn_search_prev,
        has_matches,
        theme.accent_cyan,
        allow_hover && layout.btn_search_prev.contains(hx, hy),
        theme,
        bw,
        pill_r,
    );
    rects.push_pill(
        layout.btn_search_next,
        has_matches,
        theme.accent_cyan,
        allow_hover && layout.btn_search_next.contains(hx, hy),
        theme,
        bw,
        pill_r,
    );
    rects.push_pill(
        layout.btn_search_clear,
        has_query,
        theme.accent_orange,
        allow_hover && layout.btn_search_clear.contains(hx, hy),
        theme,
        bw,
        pill_r,
    );
}

/// 2. Panel lateral izquierdo: explorador de archivos y tarjeta de resumen del archivo.
#[allow(clippy::too_many_arguments)]
fn push_sidebar(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    hover_pos: (f32, f32),
    allow_hover: bool,
    editor: &EditorState,
    explorer: &WorkspaceExplorer,
) {
    let scale = layout.scale;
    let pill_r = 0.0;
    let bw = (1.0 * scale).max(1.0);
    let (hx, hy) = hover_pos;

    if let Some(files_rect) = layout.sidebar_files {
        rects.push_card(files_rect, theme.bg_surface, theme.border, bw, 0.0);
        let div_y = files_rect.y + (SIDEBAR_HEADER_H * scale).round();
        rects.push_rect(
            Rect::new(
                files_rect.x + 10.0 * scale,
                div_y,
                (files_rect.w - 20.0 * scale).max(1.0),
                bw,
            ),
            theme.border_subtle,
            0.0,
        );

        rects.push_pill(
            layout.btn_tree_collapse,
            false,
            theme.accent_yellow,
            allow_hover && layout.btn_tree_collapse.contains(hx, hy),
            theme,
            bw,
            pill_r * 0.85,
        );

        let row_h = (theme.ui_line_height * scale).round();
        let list_top = files_rect.y + ((SIDEBAR_HEADER_H + 4.0) * scale).round();
        let max_rows = text.sidebar_visible_rows(layout, theme);
        let active_path = editor.file_path.as_deref();
        let row_right_pad = if explorer.rows.len() > max_rows {
            16.0 * scale
        } else {
            12.0 * scale
        };

        for (i, row) in explorer
            .rows
            .iter()
            .skip(explorer.scroll)
            .take(max_rows)
            .enumerate()
        {
            let ry = list_top + i as f32 * row_h;
            let row_rect = Rect::new(
                files_rect.x + 6.0 * scale,
                ry,
                (files_rect.w - row_right_pad).max(10.0),
                row_h,
            );
            let is_active = !row.is_dir && active_path.is_some_and(|p| p == row.path.as_path());
            let is_hovered = allow_hover && row_rect.contains(hx, hy);

            if is_active {
                rects.push_card(
                    row_rect,
                    theme.bg_panel,
                    theme.accent_primary.with_alpha(110),
                    bw,
                    pill_r * 0.85,
                );
                rects.push_rect(
                    Rect::new(
                        row_rect.x + 2.0 * scale,
                        ry + 3.0 * scale,
                        (2.5 * scale).max(2.0),
                        (row_h - 6.0 * scale).max(4.0),
                    ),
                    theme.accent_primary,
                    1.5 * scale,
                );
            } else if is_hovered {
                let hover_bg = if row.is_dir {
                    theme.bg_panel.with_alpha(180)
                } else {
                    theme.bg_panel.with_alpha(145)
                };
                rects.push_rect(row_rect, hover_bg, pill_r * 0.85);
            }
        }

        // Scrollbar vertical del árbol de directorios
        if explorer.rows.len() > max_rows && max_rows > 0 {
            rects.push_rect(
                layout.sidebar_scrollbar,
                theme.border_subtle,
                layout.sidebar_scrollbar.w * 0.5,
            );
            let total = explorer.rows.len();
            let thumb_ratio = (max_rows as f32 / total as f32).clamp(0.08, 1.0);
            let thumb_h = (layout.sidebar_scrollbar.h * thumb_ratio).max(20.0 * scale);
            let scroll_ratio =
                explorer.scroll as f32 / (total.saturating_sub(max_rows)).max(1) as f32;
            let thumb_y = layout.sidebar_scrollbar.y
                + (layout.sidebar_scrollbar.h - thumb_h) * scroll_ratio.clamp(0.0, 1.0);
            rects.push_rect(
                Rect::new(
                    layout.sidebar_scrollbar.x,
                    thumb_y,
                    layout.sidebar_scrollbar.w,
                    thumb_h,
                ),
                theme.accent_yellow.with_alpha(165),
                layout.sidebar_scrollbar.w * 0.5,
            );
        }
    }

    if let Some(stats_rect) = layout.sidebar_stats {
        rects.push_card(stats_rect, theme.bg_surface, theme.border, bw, 0.0);

        // Barra segmentada de progreso dentro del documento (12 bloques).
        let gauge_pad = 12.0 * scale;
        let gauge_h = (6.0 * scale).round();
        let gauge_y = stats_rect.bottom() - gauge_pad - gauge_h;
        let gauge_w = (stats_rect.w - gauge_pad * 2.0).max(24.0);
        if gauge_y > stats_rect.y + 34.0 * scale {
            let segments = 12usize;
            let seg_gap = (3.0 * scale).round();
            let seg_w =
                ((gauge_w - seg_gap * (segments - 1) as f32) / segments as f32).max(3.0);
            let (cur_line, _) = editor.cursor_line_col();
            let ratio = ((cur_line + 1) as f32 / editor.total_lines() as f32).clamp(0.08, 1.0);
            let lit_count = ((ratio * segments as f32).ceil() as usize).clamp(1, segments);

            for idx in 0..segments {
                let sx = stats_rect.x + gauge_pad + idx as f32 * (seg_w + seg_gap);
                let seg_rect = Rect::new(sx, gauge_y, seg_w, gauge_h);
                if idx < lit_count {
                    let color = if idx < 6 {
                        theme.accent_primary
                    } else {
                        theme.accent_cyan
                    };
                    rects.push_rect(seg_rect, color, 2.0 * scale);
                } else {
                    rects.push_rect(seg_rect, theme.bg_panel, 2.0 * scale);
                }
            }
        }
    }
}

/// 3. Panel central: editor de código, gutter, línea activa, selección, diagnósticos, matches, cursor y banner de consejos.
#[allow(clippy::too_many_arguments)]
fn push_code_editor(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    focus: FocusTarget,
    hover_pos: (f32, f32),
    allow_hover: bool,
    editor: &EditorState,
    finder_closed: bool,
) {
    let scale = layout.scale;
    let pill_r = 0.0;
    let bw = (1.0 * scale).max(1.0);
    let (hx, hy) = hover_pos;

    let editor_focused = focus == FocusTarget::Editor;
    let editor_border = if editor_focused {
        theme.border_focus_editor
    } else {
        theme.border
    };
    let editor_bw = if editor_focused {
        (1.4 * scale).max(1.2)
    } else {
        bw
    };
    rects.push_card(layout.editor_card, theme.bg_editor, editor_border, editor_bw, 0.0);

    if editor_focused {
        rects.push_gradient_rect(
            Rect::new(
                layout.editor_card.x + editor_bw,
                layout.editor_card.y + editor_bw,
                (layout.editor_card.w - editor_bw * 2.0).max(20.0),
                (2.2 * scale).max(1.8),
            ),
            theme.accent_primary,
            theme.accent_cyan,
            false,
            0.0,
        );
    }

    // Gutter (números de línea)
    rects.push_rect(
        Rect::new(
            layout.gutter.x + 4.0 * scale,
            layout.gutter.y + 4.0 * scale,
            (layout.gutter.w - 6.0 * scale).max(1.0),
            (layout.gutter.h - 8.0 * scale).max(1.0),
        ),
        theme.bg_surface.with_alpha(165),
        0.0,
    );
    rects.push_rect(
        Rect::new(
            layout.gutter.right(),
            layout.editor_card.y + 10.0 * scale,
            bw,
            (layout.editor_card.h - 20.0 * scale).max(1.0),
        ),
        theme.border_subtle,
        0.0,
    );

    let visible_lines = text.visible_code_lines(layout);
    let visible_cols = text.visible_code_cols(layout);
    let total_lines = editor.total_lines();
    let start_line = editor.scroll_y.min(total_lines.saturating_sub(1));
    let wrapped_rows: Option<Vec<WrappedRow>> = editor
        .word_wrap
        .then(|| editor.visible_wrapped_rows(visible_lines, visible_cols, theme.tab_width));
    let end_line = if let Some(wrows) = &wrapped_rows {
        wrows
            .last()
            .map(|r| (r.logical_line + 1).min(total_lines))
            .unwrap_or(start_line)
    } else {
        (start_line + visible_lines).min(total_lines)
    };
    let line_h = text.code_line_height;
    let char_w = text.char_width;
    let (cursor_line, cursor_col) = editor.cursor_line_col();

    // Helper para proyectar un rango horizontal [v0, v1) de `line_idx` en rectángulos de pantalla.
    let map_line_span_rects = |line_idx: usize, v0: usize, v1: usize| -> Vec<(f32, f32, f32)> {
        let mut out = Vec::new();
        if let Some(wrows) = &wrapped_rows {
            for (screen_r, wr) in wrows.iter().enumerate() {
                if wr.logical_line != line_idx {
                    continue;
                }
                let seg_end = if wr.is_last_segment {
                    v1.max(wr.vis_end)
                } else {
                    wr.vis_end
                };
                let s = v0.max(wr.vis_start);
                let e = v1.min(seg_end);
                if e > s {
                    let x0 = layout.code_area.x + (s - wr.vis_start) as f32 * char_w;
                    let x1 = (layout.code_area.x + (e - wr.vis_start) as f32 * char_w)
                        .min(layout.code_area.right());
                    if x1 > x0 {
                        let ly = layout.code_area.y + screen_r as f32 * line_h;
                        out.push((x0, ly, x1 - x0));
                    }
                }
            }
        } else if line_idx >= start_line && line_idx < end_line && v1 > editor.scroll_x {
            let x0 = layout.code_area.x + (v0.saturating_sub(editor.scroll_x) as f32) * char_w;
            let x1 = (layout.code_area.x + (v1.saturating_sub(editor.scroll_x) as f32) * char_w)
                .min(layout.code_area.right());
            if x1 > x0 {
                let ly = layout.code_area.y + ((line_idx - start_line) as f32) * line_h;
                out.push((x0, ly, x1 - x0));
            }
        }
        out
    };

    // Helper para proyectar una celda puntual `(line_idx, vis_col)` a `(x, y)`.
    let map_point_to_xy = |line_idx: usize, vis_col: usize| -> Option<(f32, f32)> {
        if let Some(wrows) = &wrapped_rows {
            for (screen_r, wr) in wrows.iter().enumerate() {
                if wr.logical_line == line_idx
                    && vis_col >= wr.vis_start
                    && (vis_col < wr.vis_end || wr.is_last_segment)
                {
                    let cx = layout.code_area.x + (vis_col - wr.vis_start) as f32 * char_w;
                    let cy = layout.code_area.y + screen_r as f32 * line_h;
                    return (cx < layout.code_area.right()).then_some((cx, cy));
                }
            }
            None
        } else if line_idx >= start_line && line_idx < end_line && vis_col >= editor.scroll_x {
            let cx = layout.code_area.x + ((vis_col - editor.scroll_x) as f32) * char_w;
            let cy = layout.code_area.y + ((line_idx - start_line) as f32) * line_h;
            (cx < layout.code_area.right()).then_some((cx, cy))
        } else {
            None
        }
    };

    // Resaltado de línea activa
    let active_screen_rows: Vec<usize> = if let Some(wrows) = &wrapped_rows {
        wrows
            .iter()
            .enumerate()
            .filter_map(|(i, wr)| (wr.logical_line == cursor_line).then_some(i))
            .collect()
    } else if cursor_line >= start_line && cursor_line < end_line {
        vec![cursor_line - start_line]
    } else {
        Vec::new()
    };
    for (idx, row) in active_screen_rows.iter().enumerate() {
        let ly = layout.code_area.y + (*row as f32) * line_h;
        rects.push_rect(
            Rect::new(
                layout.editor_card.x + 6.0 * scale,
                ly,
                (layout.editor_card.w - 18.0 * scale).max(10.0),
                line_h,
            ),
            theme.active_line_bg,
            3.0 * scale,
        );
        if idx == 0 {
            rects.push_rect(
                Rect::new(
                    layout.editor_card.x + 6.0 * scale,
                    ly + 2.0 * scale,
                    (2.8 * scale).max(2.0),
                    (line_h - 4.0 * scale).max(4.0),
                ),
                if editor_focused {
                    theme.accent_primary
                } else {
                    theme.text_muted
                },
                1.5 * scale,
            );
        }
    }

    // Selección de texto
    if let Some((sel_start, sel_end)) = editor.selection_range() {
        let (s_line, s_col) = editor.char_to_line_col(sel_start);
        let (e_line, e_col) = editor.char_to_line_col(sel_end);

        let vis_start = s_line.max(start_line);
        let vis_end = e_line.min(end_line.saturating_sub(1));
        for line_idx in vis_start..=vis_end {
            let raw_line = editor.line_string(line_idx);
            let line_len = raw_line.chars().count();
            let c0 = if line_idx == s_line { s_col } else { 0 };
            let c1 = if line_idx == e_line {
                e_col
            } else {
                line_len + 1
            };
            let v0 = visual_col_for_char_col(&raw_line, c0, theme.tab_width);
            let v1 = if c1 > line_len {
                visual_col_for_char_col(&raw_line, line_len, theme.tab_width) + 1
            } else {
                visual_col_for_char_col(&raw_line, c1, theme.tab_width)
            };
            for (x0, ly, w) in map_line_span_rects(line_idx, v0, v1) {
                rects.push_rect(Rect::new(x0, ly, w, line_h), theme.selection_bg, 2.0 * scale);
            }
        }
    }

    // Resaltado de llaves / paréntesis / corchetes emparejados (#8)
    if let Some((open_idx, close_idx)) = editor.matching_bracket_pair() {
        for idx in [open_idx, close_idx] {
            let (b_line, b_col) = editor.char_to_line_col(idx);
            if b_line >= start_line && b_line < end_line {
                let raw_line = editor.line_string(b_line);
                let vis_col = visual_col_for_char_col(&raw_line, b_col, theme.tab_width);
                if let Some((bx, by)) = map_point_to_xy(b_line, vis_col) {
                    rects.push_card(
                        Rect::new(bx, by + 1.0 * scale, char_w.max(6.0), line_h - 2.0 * scale),
                        theme.accent_cyan.with_alpha(46),
                        theme.accent_cyan.with_alpha(185),
                        bw,
                        1.5 * scale,
                    );
                }
            }
        }
    }

    // Diagnósticos en vivo (sintaxis tree-sitter + LSP): tinte sutil de línea, marcador en gutter y subrayado
    let diagnostics = &editor.diagnostics;
    if !diagnostics.is_empty() {
        let diag_screen_rows: Vec<(usize, usize, bool)> = if let Some(wrows) = &wrapped_rows {
            wrows
                .iter()
                .enumerate()
                .map(|(sr, wr)| (sr, wr.logical_line, wr.wrap_idx == 0))
                .collect()
        } else {
            (start_line..end_line)
                .map(|l| (l - start_line, l, true))
                .collect()
        };

        for &(screen_r, line_idx, is_first) in &diag_screen_rows {
            if let Some(diag) = diagnostic_on_line(diagnostics, line_idx) {
                let tint = match diag.severity {
                    LspSeverity::Error => Some(theme.accent_red.with_alpha(20)),
                    LspSeverity::Warning => Some(theme.accent_yellow.with_alpha(14)),
                    _ => None,
                };
                if let Some(bg) = tint {
                    let ly = layout.code_area.y + screen_r as f32 * line_h;
                    rects.push_rect(
                        Rect::new(
                            layout.code_area.x - 4.0 * scale,
                            ly,
                            (layout.code_area.w + 4.0 * scale).max(10.0),
                            line_h,
                        ),
                        bg,
                        3.0 * scale,
                    );
                }
                if is_first {
                    let diag_col = match diag.severity {
                        LspSeverity::Error => theme.accent_red,
                        LspSeverity::Warning => theme.accent_yellow,
                        LspSeverity::Information => theme.accent_cyan,
                        LspSeverity::Hint => theme.text_muted,
                    };
                    let ly = layout.code_area.y + screen_r as f32 * line_h;
                    rects.push_rect(
                        Rect::new(
                            layout.gutter.x + 5.0 * scale,
                            ly + 3.0 * scale,
                            (3.0 * scale).max(2.2),
                            (line_h - 6.0 * scale).max(4.0),
                        ),
                        diag_col,
                        1.5 * scale,
                    );
                }
            }
        }

        for diag in diagnostics {
            let d_start_line = diag.range.start.line as usize;
            let d_end_line = (diag.range.end.line as usize).max(d_start_line);
            if d_end_line < start_line || d_start_line >= end_line {
                continue;
            }
            let diag_col = match diag.severity {
                LspSeverity::Error => theme.accent_red,
                LspSeverity::Warning => theme.accent_yellow,
                LspSeverity::Information => theme.accent_cyan,
                LspSeverity::Hint => theme.text_muted,
            };

            let vis_s = d_start_line.max(start_line);
            let vis_e = d_end_line.min(end_line.saturating_sub(1));
            for line_idx in vis_s..=vis_e {
                let raw_line = editor.line_string(line_idx);
                let line_chars = raw_line.chars().count();
                let c0 = if line_idx == d_start_line {
                    utf16_col_to_char_col(&raw_line, diag.range.start.character).min(line_chars)
                } else {
                    0
                };
                let c1 = if line_idx == d_end_line {
                    utf16_col_to_char_col(&raw_line, diag.range.end.character)
                        .min(line_chars)
                        .max(c0 + 1)
                } else {
                    line_chars.max(c0 + 1)
                };
                let v0 = visual_col_for_char_col(&raw_line, c0, theme.tab_width);
                let v1 = visual_col_for_char_col(&raw_line, c1.min(line_chars), theme.tab_width)
                    .max(v0 + 1);
                let ul_h = (2.4 * scale).max(2.0);
                for (x0, ly, w) in map_line_span_rects(line_idx, v0, v1) {
                    rects.push_rect(
                        Rect::new(x0, ly + line_h - ul_h - 1.0 * scale, w.max(char_w), ul_h),
                        diag_col.with_alpha(235),
                        1.0 * scale,
                    );
                }
            }
        }
    }

    // Coincidencias de búsqueda (`Ctrl+F` / `Ctrl+H`)
    if editor.search.active && !editor.search.matches.is_empty() {
        for (idx, &(m_start, m_end)) in editor.search.matches.iter().enumerate() {
            let (m_line, m_c0) = editor.char_to_line_col(m_start);
            if m_line < start_line || m_line >= end_line {
                continue;
            }
            let (_, m_c1) = editor.char_to_line_col(m_end);
            let raw_line = editor.line_string(m_line);
            let v0 = visual_col_for_char_col(&raw_line, m_c0, theme.tab_width);
            let v1 = visual_col_for_char_col(&raw_line, m_c1, theme.tab_width);
            let col = if idx == editor.search.current {
                theme.search_current_bg
            } else {
                theme.search_match_bg
            };
            for (x0, ly, w) in map_line_span_rects(m_line, v0, v1) {
                rects.push_rect(Rect::new(x0, ly, w, line_h), col, 2.0 * scale);
            }
        }
    }

    // Scrollbar vertical del código
    rects.push_rect(layout.scrollbar, theme.border_subtle, layout.scrollbar.w * 0.5);
    if total_lines > visible_lines {
        let thumb_ratio = (visible_lines as f32 / total_lines as f32).clamp(0.06, 1.0);
        let thumb_h = (layout.scrollbar.h * thumb_ratio).max(24.0 * scale);
        let scroll_ratio =
            editor.scroll_y as f32 / (total_lines.saturating_sub(visible_lines)).max(1) as f32;
        let thumb_y =
            layout.scrollbar.y + (layout.scrollbar.h - thumb_h) * scroll_ratio.clamp(0.0, 1.0);
        rects.push_gradient_rect(
            Rect::new(layout.scrollbar.x, thumb_y, layout.scrollbar.w, thumb_h),
            theme.accent_primary.with_alpha(200),
            theme.accent_cyan.with_alpha(200),
            true,
            layout.scrollbar.w * 0.5,
        );
    }

    // Cursor GPU del editor
    if editor_focused && !editor.search.active && finder_closed {
        let raw_line = editor.line_string(cursor_line);
        let vis_col = visual_col_for_char_col(&raw_line, cursor_col, theme.tab_width);
        if let Some((cx, cy)) = map_point_to_xy(cursor_line, vis_col) {
            rects.push_rect(
                Rect::new(
                    cx,
                    cy + 1.0 * scale,
                    (2.4 * scale).max(2.0),
                    line_h - 2.0 * scale,
                ),
                theme.accent_orange,
                0.0,
            );
        }
    }

    // Banner contextual de Error Advice en la parte inferior del editor cuando hay diagnósticos
    if let Some(banner) = layout.error_banner {
        let active_diag = diagnostic_on_line(&editor.diagnostics, cursor_line);
        let (errs, _) = diagnostic_counts(&editor.diagnostics);
        let accent = match active_diag.map(|d| d.severity) {
            Some(LspSeverity::Error) => theme.accent_red,
            Some(LspSeverity::Warning) => theme.accent_yellow,
            Some(LspSeverity::Information) => theme.accent_cyan,
            Some(LspSeverity::Hint) => theme.text_secondary,
            None => {
                if errs > 0 {
                    theme.accent_red
                } else {
                    theme.accent_yellow
                }
            }
        };
        let hovered = allow_hover
            && banner.contains(hx, hy)
            && !layout.btn_diag_prev.contains(hx, hy)
            && !layout.btn_diag_next.contains(hx, hy);
        let fill = if hovered {
            theme.bg_panel
        } else {
            theme.bg_elevated
        };
        rects.push_card(banner, fill, accent.with_alpha(135), bw, pill_r * 1.1);
        rects.push_rect(
            Rect::new(
                banner.x + 2.0 * scale,
                banner.y + 4.0 * scale,
                (3.0 * scale).max(2.5),
                (banner.h - 8.0 * scale).max(6.0),
            ),
            accent,
            1.5 * scale,
        );
        rects.push_pill(
            layout.btn_diag_prev,
            false,
            accent,
            allow_hover && layout.btn_diag_prev.contains(hx, hy),
            theme,
            bw,
            pill_r * 0.85,
        );
        rects.push_pill(
            layout.btn_diag_next,
            false,
            accent,
            allow_hover && layout.btn_diag_next.contains(hx, hy),
            theme,
            bw,
            pill_r * 0.85,
        );
    }
}

/// 4. Panel lateral derecho: terminal PTY a altura completa.
#[allow(clippy::too_many_arguments)]
fn push_terminal_wing(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    focus: FocusTarget,
    hover_pos: (f32, f32),
    allow_hover: bool,
    ctrl_held: bool,
    terminal: &TerminalState,
    workspace_root: &std::path::Path,
) {
    let scale = layout.scale;
    let pill_r = 0.0;
    let bw = (1.0 * scale).max(1.0);
    let (hx, hy) = hover_pos;

    if let Some(t_card) = layout.terminal_card {
        let term_focused = focus == FocusTarget::Terminal;
        let term_border = if term_focused {
            theme.border_focus_terminal
        } else {
            theme.border
        };
        let term_bw = if term_focused {
            (1.4 * scale).max(1.2)
        } else {
            bw
        };
        rects.push_card(t_card, theme.bg_terminal, term_border, term_bw, 0.0);

        if term_focused {
            rects.push_gradient_rect(
                Rect::new(
                    t_card.x + term_bw,
                    t_card.y + term_bw,
                    (t_card.w - term_bw * 2.0).max(20.0),
                    (2.2 * scale).max(1.8),
                ),
                theme.accent_cyan,
                theme.accent_purple,
                false,
                0.0,
            );
        }

        let t_div_y = t_card.y + (TERM_HEADER_H * scale).round();
        rects.push_rect(
            Rect::new(
                t_card.x + 10.0 * scale,
                t_div_y,
                (t_card.w - 20.0 * scale).max(1.0),
                bw,
            ),
            theme.border_subtle,
            0.0,
        );

        if terminal.can_switch_shell() && layout.btn_switch_shell.w > 0.0 {
            rects.push_pill(
                layout.btn_switch_shell,
                false,
                theme.accent_primary,
                allow_hover && layout.btn_switch_shell.contains(hx, hy),
                theme,
                bw,
                pill_r,
            );
        }

        rects.push_pill(
            layout.btn_clear_term,
            false,
            theme.accent_cyan,
            allow_hover && layout.btn_clear_term.contains(hx, hy),
            theme,
            bw,
            pill_r,
        );

        // Fondos ANSI agrupados horizontalmente por fila
        let t_cw = text.term_char_width;
        let t_lh = text.term_line_height;
        for r_idx in 0..terminal.rows {
            let Some(row_cells) = terminal.visible_row(r_idx) else {
                continue;
            };
            let ry = layout.terminal_area.y + r_idx as f32 * t_lh;
            if ry + t_lh > layout.terminal_area.bottom() + 2.0 {
                break;
            }
            let mut c = 0usize;
            let max_c = row_cells.len().min(terminal.cols);
            while c < max_c {
                let (_, bg_opt) = resolve_cell_colors(&row_cells[c], theme);
                if let Some(bg_col) = bg_opt {
                    let start_c = c;
                    while c < max_c && resolve_cell_colors(&row_cells[c], theme).1 == Some(bg_col) {
                        c += 1;
                    }
                    let rx = layout.terminal_area.x + start_c as f32 * t_cw;
                    let rw =
                        ((c - start_c) as f32 * t_cw).min(layout.terminal_area.right() - rx);
                    if rw > 0.0 {
                        rects.push_rect(Rect::new(rx, ry, rw, t_lh), bg_col, 0.0);
                    }
                } else {
                    c += 1;
                }
            }
        }

        // Selección con ratón en la terminal (#13)
        for r_idx in 0..terminal.rows {
            if let Some((c0, c1)) = terminal.selected_cols_for_view_row(r_idx) {
                let ry = layout.terminal_area.y + r_idx as f32 * t_lh;
                if ry + t_lh > layout.terminal_area.bottom() + 2.0 {
                    break;
                }
                let rx = layout.terminal_area.x + c0 as f32 * t_cw;
                let rw = ((c1 - c0) as f32 * t_cw).min(layout.terminal_area.right() - rx);
                if rw > 0.0 {
                    rects.push_rect(Rect::new(rx, ry, rw, t_lh), theme.selection_bg, 1.5 * scale);
                }
            }
        }

        // Subrayado de enlace clicable al mantener `Ctrl` sobre `archivo.rs:linea:col` (#13)
        if allow_hover && ctrl_held && layout.terminal_area.contains(hx, hy) {
            let hover_row = ((hy - layout.terminal_area.y) / t_lh.max(1.0)).floor() as usize;
            let hover_col = ((hx - layout.terminal_area.x) / t_cw.max(1.0)).floor() as usize;
            if let Some(link) = terminal.link_at(hover_row, hover_col, workspace_root) {
                let ry = layout.terminal_area.y + hover_row as f32 * t_lh;
                let rx = layout.terminal_area.x + link.start_col as f32 * t_cw;
                let rw = ((link.end_col - link.start_col) as f32 * t_cw)
                    .min(layout.terminal_area.right() - rx);
                if rw > 0.0 && ry + t_lh <= layout.terminal_area.bottom() + 2.0 {
                    rects.push_rect(
                        Rect::new(rx, ry + t_lh - (2.0 * scale).max(1.6), rw, (1.8 * scale).max(1.5)),
                        theme.accent_cyan,
                        0.0,
                    );
                }
            }
        }

        // Cursor GPU de la terminal
        if let Some((cr, cc)) = terminal.visible_cursor() {
            let cx = layout.terminal_area.x + cc as f32 * t_cw;
            let cy = layout.terminal_area.y + cr as f32 * t_lh;
            if cx < layout.terminal_area.right() && cy < layout.terminal_area.bottom() {
                let cur_rect = Rect::new(cx, cy + 1.0 * scale, t_cw.max(6.0), t_lh - 2.0 * scale);
                if term_focused {
                    rects.push_rect(cur_rect, theme.accent_cyan.with_alpha(155), 2.0 * scale);
                } else {
                    rects.push_card(
                        cur_rect,
                        Rgba8::new(0, 0, 0, 0),
                        theme.accent_cyan.with_alpha(120),
                        bw,
                        2.0 * scale,
                    );
                }
            }
        }

        // Scrollbar del historial de la terminal
        let sb_len = terminal.scrollback_len();
        rects.push_rect(
            layout.terminal_scrollbar,
            theme.border_subtle,
            layout.terminal_scrollbar.w * 0.5,
        );
        if sb_len > 0 {
            let total_t = sb_len + terminal.rows;
            let thumb_ratio = (terminal.rows as f32 / total_t as f32).clamp(0.08, 1.0);
            let thumb_h = (layout.terminal_scrollbar.h * thumb_ratio).max(20.0 * scale);
            let pos_from_top = (sb_len - terminal.scroll_offset) as f32 / sb_len.max(1) as f32;
            let thumb_y = layout.terminal_scrollbar.y
                + (layout.terminal_scrollbar.h - thumb_h) * pos_from_top.clamp(0.0, 1.0);
            rects.push_gradient_rect(
                Rect::new(
                    layout.terminal_scrollbar.x,
                    thumb_y,
                    layout.terminal_scrollbar.w,
                    thumb_h,
                ),
                theme.accent_cyan.with_alpha(200),
                theme.accent_purple.with_alpha(200),
                true,
                layout.terminal_scrollbar.w * 0.5,
            );
        }
    }
}

/// 5. Barra inferior: concentra toda la información de estado y botones de acción.
#[allow(clippy::too_many_arguments)]
fn push_bottom_bar(
    rects: &mut RectRenderer,
    layout: &EditorLayout,
    theme: &Theme,
    focus: FocusTarget,
    hover_pos: (f32, f32),
    allow_hover: bool,
    editor: &EditorState,
    lsp: &LspManager,
    lsp_modal_open: bool,
) {
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);
    let (hx, hy) = hover_pos;

    // 5A. Tarjeta izquierda: [Inicio] + Foco activo
    let focus_accent = match focus {
        FocusTarget::Editor => theme.accent_primary,
        FocusTarget::Terminal => theme.accent_cyan,
    };
    let focus_hover = allow_hover && layout.status_focus.contains(hx, hy);
    rects.push_card(
        layout.bottom_nav,
        if focus_hover {
            theme.bg_panel
        } else {
            theme.bg_elevated
        },
        if focus_hover {
            focus_accent.with_alpha(180)
        } else {
            theme.border
        },
        bw,
        0.0,
    );
    rects.push_pill(
        layout.btn_home,
        false,
        theme.accent_primary,
        allow_hover && layout.btn_home.contains(hx, hy),
        theme,
        bw,
        0.0,
    );

    // 5B. Tarjeta central: archivo actual + estado + [LSP] [Abrir] [Guardar]
    rects.push_card(layout.bottom_file, theme.bg_elevated, theme.border, bw, 0.0);
    let (lsp_active, lsp_accent) = match lsp.status_for_language(editor.language) {
        LspStatusState::Ready(_) => (true, theme.accent_green),
        LspStatusState::Starting(_) => (true, theme.accent_yellow),
        LspStatusState::Failed(_) => (true, theme.accent_red),
        LspStatusState::Disabled => (false, theme.text_muted),
        LspStatusState::Unsupported | LspStatusState::Unavailable(_) => {
            if lsp.running_server_count() > 0 {
                (true, theme.accent_cyan)
            } else {
                (false, theme.accent_primary)
            }
        }
    };
    rects.push_pill(
        layout.btn_lsp,
        lsp_modal_open || lsp_active,
        lsp_accent,
        allow_hover && layout.btn_lsp.contains(hx, hy),
        theme,
        bw,
        0.0,
    );
    rects.push_pill(
        layout.btn_open,
        false,
        theme.text_secondary,
        allow_hover && layout.btn_open.contains(hx, hy),
        theme,
        bw,
        0.0,
    );
    rects.push_pill(
        layout.btn_save,
        editor.modified,
        if editor.modified {
            theme.accent_orange
        } else {
            theme.accent_green
        },
        allow_hover && layout.btn_save.contains(hx, hy),
        theme,
        bw,
        0.0,
    );

    // 5C. Tarjeta derecha: coordenadas + controles [Archivos] [Terminal] [↺]
    rects.push_card(
        layout.bottom_controls,
        theme.bg_elevated,
        theme.border,
        bw,
        0.0,
    );

    // Mini barra de progreso del documento bajo la zona de coordenadas
    let (cursor_line, _) = editor.cursor_line_col();
    let ratio = ((cursor_line + 1) as f32 / editor.total_lines() as f32).clamp(0.05, 1.0);
    let info_right = if layout.btn_toggle_sidebar.w > 0.0 {
        layout.btn_toggle_sidebar.x - 10.0 * scale
    } else if layout.btn_toggle_terminal.w > 0.0 {
        layout.btn_toggle_terminal.x - 10.0 * scale
    } else {
        layout.bottom_controls.right() - 12.0 * scale
    };
    let prog_w = (info_right - (layout.bottom_controls.x + 12.0 * scale)).max(0.0);
    if prog_w >= 32.0 * scale {
        rects.push_gradient_rect(
            Rect::new(
                layout.bottom_controls.x + 12.0 * scale,
                layout.bottom_controls.bottom() - 4.0 * scale,
                (prog_w * ratio).max(4.0),
                (2.0 * scale).max(1.5),
            ),
            theme.accent_primary,
            theme.accent_cyan,
            false,
            0.0,
        );
    }

    rects.push_pill(
        layout.btn_toggle_sidebar,
        editor.show_sidebar,
        theme.accent_yellow,
        allow_hover && layout.btn_toggle_sidebar.contains(hx, hy),
        theme,
        bw,
        0.0,
    );
    rects.push_pill(
        layout.btn_toggle_terminal,
        editor.show_terminal,
        theme.accent_cyan,
        allow_hover && layout.btn_toggle_terminal.contains(hx, hy),
        theme,
        bw,
        0.0,
    );
    rects.push_pill(
        layout.btn_restart_term,
        false,
        theme.accent_orange,
        allow_hover && layout.btn_restart_term.contains(hx, hy),
        theme,
        bw,
        0.0,
    );
}

/// 6. Overlay flotante para el buscador fuzzy de archivos (`Ctrl+P`).
fn push_finder_overlay(
    rects: &mut RectRenderer,
    layout: &EditorLayout,
    theme: &Theme,
    finder: &FuzzyFinder,
) {
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);

    rects.push_rect(layout.window, theme.modal_scrim, 0.0);
    let modal = layout.finder_modal;
    rects.push_card(modal, theme.bg_elevated, theme.border_focus_editor, bw, 0.0);

    let header_h = (FINDER_HEADER_H * scale).round();
    rects.push_gradient_rect(
        Rect::new(
            modal.x + bw,
            modal.y + bw,
            (modal.w - bw * 2.0).max(16.0),
            (2.0 * scale).max(1.5),
        ),
        theme.accent_primary,
        theme.accent_cyan,
        false,
        0.0,
    );
    rects.push_rect(
        Rect::new(
            modal.x + 10.0 * scale,
            modal.y + header_h,
            modal.w - 20.0 * scale,
            bw,
        ),
        theme.border,
        0.0,
    );

    let row_h = (theme.ui_line_height * scale).round().max(1.0);
    let list_top = modal.y + ((FINDER_HEADER_H + 6.0) * scale).round();
    let list_h = (modal.h - (FINDER_HEADER_H + 14.0) * scale).max(20.0);
    let max_items = ((list_h / row_h).floor() as usize).max(1);
    if finder.match_count() > 0 {
        let sel_offset = finder.visible_selected_offset(max_items);
        let sel_y = list_top + sel_offset as f32 * row_h;
        if sel_y + row_h <= modal.bottom() - 4.0 * scale {
            let sel_rect = Rect::new(modal.x + 8.0 * scale, sel_y, modal.w - 16.0 * scale, row_h);
            rects.push_card(
                sel_rect,
                theme.bg_panel,
                theme.accent_primary.with_alpha(120),
                bw,
                0.0,
            );
            rects.push_rect(
                Rect::new(
                    sel_rect.x + 2.0 * scale,
                    sel_y + 3.0 * scale,
                    (3.0 * scale).max(2.0),
                    (row_h - 6.0 * scale).max(4.0),
                ),
                theme.accent_primary,
                0.0,
            );
        }
    }
}

/// Calcula el rectángulo anclado al cursor para el popup flotante de autocompletado LSP.
pub fn completion_popup_rect(
    layout: &EditorLayout,
    text: &TextLayer,
    theme: &Theme,
    editor: &EditorState,
    popup: &CompletionPopup,
) -> Option<Rect> {
    if popup.is_empty() {
        return None;
    }
    let scale = layout.scale;
    let (cursor_line, cursor_col) = editor.cursor_line_col();
    let row_offset = cursor_line.checked_sub(editor.scroll_y)?;
    let raw_line = editor.line_string(cursor_line);
    let vis_col = visual_col_for_char_col(&raw_line, cursor_col, theme.tab_width);

    let row_h = (theme.small_line_height * scale).round().max(1.0);
    let visible_rows = popup.len().min(LSP_COMPLETION_MAX_ROWS);
    let pad = (8.0 * scale).round();
    let popup_w = (440.0 * scale).min(layout.window.w - 24.0 * scale).max(220.0);
    let popup_h = pad * 2.0 + visible_rows as f32 * row_h;

    let anchor_x = layout.code_area.x
        + (vis_col.saturating_sub(editor.scroll_x) as f32) * text.char_width;
    let cursor_y = layout.code_area.y + row_offset as f32 * text.code_line_height;

    let x = anchor_x
        .clamp(
            layout.code_area.x,
            (layout.window.right() - popup_w - 12.0 * scale).max(layout.code_area.x),
        )
        .round();
    let below_y = cursor_y + text.code_line_height + 4.0 * scale;
    let y = if below_y + popup_h <= layout.editor_card.bottom() {
        below_y
    } else {
        (cursor_y - popup_h - 4.0 * scale).max(layout.editor_card.y + 4.0 * scale)
    }
    .round();

    Some(Rect::new(x, y, popup_w, popup_h))
}

/// Calcula el rectángulo anclado al cursor para la tarjeta flotante de documentación LSP (`hover`).
pub fn hover_popup_rect(
    layout: &EditorLayout,
    text: &TextLayer,
    theme: &Theme,
    editor: &EditorState,
    hover: &HoverPopup,
) -> Option<Rect> {
    if hover.lines.is_empty() {
        return None;
    }
    let scale = layout.scale;
    let row_offset = hover.anchor_line.checked_sub(editor.scroll_y)?;
    let raw_line = editor.line_string(hover.anchor_line);
    let vis_col = visual_col_for_char_col(&raw_line, hover.anchor_col, theme.tab_width);

    let row_h = (theme.small_line_height * scale).round().max(1.0);
    let pad = (10.0 * scale).round();
    let max_chars = hover
        .lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(20)
        .clamp(22, 68);
    let est_w = (max_chars as f32 * (theme.small_font_size * 0.64 * scale) + pad * 2.4).round();
    let popup_w = est_w
        .clamp(250.0 * scale, (620.0 * scale).min(layout.window.w - 24.0 * scale));
    let popup_h = (pad * 2.0 + hover.lines.len().min(12) as f32 * row_h).round();

    let anchor_x = layout.code_area.x
        + (vis_col.saturating_sub(editor.scroll_x) as f32) * text.char_width;
    let cursor_y = layout.code_area.y + row_offset as f32 * text.code_line_height;

    let x = anchor_x
        .clamp(
            layout.code_area.x,
            (layout.window.right() - popup_w - 12.0 * scale).max(layout.code_area.x),
        )
        .round();
    let above_y = cursor_y - popup_h - 6.0 * scale;
    let y = if above_y >= layout.editor_card.y + 4.0 * scale {
        above_y
    } else {
        (cursor_y + text.code_line_height + 4.0 * scale)
            .min((layout.editor_card.bottom() - popup_h).max(layout.editor_card.y + 4.0 * scale))
    }
    .round();

    Some(Rect::new(x, y, popup_w, popup_h))
}

/// 7. Overlay flotante de autocompletado LSP.
fn push_completion_overlay(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    editor: &EditorState,
    popup: &CompletionPopup,
) {
    let Some(rect) = completion_popup_rect(layout, text, theme, editor, popup) else {
        return;
    };
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);
    let pad = (8.0 * scale).round();
    let row_h = (theme.small_line_height * scale).round().max(1.0);

    rects.push_card(rect, theme.bg_elevated, theme.border_focus_editor, bw, 0.0);
    rects.push_gradient_rect(
        Rect::new(
            rect.x + bw,
            rect.y + bw,
            (rect.w - bw * 2.0).max(12.0),
            (1.8 * scale).max(1.5),
        ),
        theme.accent_primary,
        theme.accent_cyan,
        false,
        0.0,
    );

    if popup.selected >= popup.scroll && popup.selected < popup.scroll + LSP_COMPLETION_MAX_ROWS {
        let sel_row = popup.selected - popup.scroll;
        let sel_y = rect.y + pad + sel_row as f32 * row_h;
        let sel_rect = Rect::new(rect.x + 5.0 * scale, sel_y, rect.w - 10.0 * scale, row_h);
        rects.push_card(
            sel_rect,
            theme.bg_panel,
            theme.accent_primary.with_alpha(120),
            bw,
            0.0,
        );
        rects.push_rect(
            Rect::new(
                sel_rect.x + 2.0 * scale,
                sel_y + 2.0 * scale,
                (2.5 * scale).max(2.0),
                (row_h - 4.0 * scale).max(4.0),
            ),
            theme.accent_cyan,
            0.0,
        );
    }
}

/// 8. Overlay flotante de documentación `hover` LSP.
fn push_hover_overlay(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    editor: &EditorState,
    hover: &HoverPopup,
) {
    let Some(rect) = hover_popup_rect(layout, text, theme, editor, hover) else {
        return;
    };
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);

    rects.push_card(rect, theme.bg_elevated, theme.accent_cyan.with_alpha(170), bw, 0.0);
    rects.push_gradient_rect(
        Rect::new(
            rect.x + bw,
            rect.y + bw,
            (rect.w - bw * 2.0).max(12.0),
            (1.8 * scale).max(1.5),
        ),
        theme.accent_cyan,
        theme.accent_primary,
        false,
        0.0,
    );
}

/// 6B. Overlay flotante para la búsqueda global en proyecto (`Ctrl+Shift+F`).
fn push_global_search_overlay(
    rects: &mut RectRenderer,
    layout: &EditorLayout,
    theme: &Theme,
    gs: &GlobalSearch,
) {
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);

    rects.push_rect(layout.window, theme.modal_scrim, 0.0);
    let modal = layout.finder_modal;
    rects.push_card(modal, theme.bg_elevated, theme.accent_cyan, bw, 0.0);

    let header_h = (FINDER_HEADER_H * scale).round();
    rects.push_gradient_rect(
        Rect::new(
            modal.x + bw,
            modal.y + bw,
            (modal.w - bw * 2.0).max(16.0),
            (2.0 * scale).max(1.5),
        ),
        theme.accent_cyan,
        theme.accent_primary,
        false,
        0.0,
    );
    rects.push_rect(
        Rect::new(
            modal.x + 10.0 * scale,
            modal.y + header_h,
            modal.w - 20.0 * scale,
            bw,
        ),
        theme.border,
        0.0,
    );

    let row_h = (theme.ui_line_height * scale).round().max(1.0);
    let list_top = modal.y + ((FINDER_HEADER_H + 6.0) * scale).round();
    let list_h = (modal.h - (FINDER_HEADER_H + 14.0) * scale).max(20.0);
    let max_items = ((list_h / row_h).floor() as usize).max(1);
    if !gs.matches.is_empty() {
        let sel_offset = gs.visible_selected_offset(max_items);
        let sel_y = list_top + sel_offset as f32 * row_h;
        if sel_y + row_h <= modal.bottom() - 4.0 * scale {
            let sel_rect = Rect::new(modal.x + 8.0 * scale, sel_y, modal.w - 16.0 * scale, row_h);
            rects.push_card(
                sel_rect,
                theme.bg_panel,
                theme.accent_cyan.with_alpha(130),
                bw,
                0.0,
            );
            rects.push_rect(
                Rect::new(
                    sel_rect.x + 2.0 * scale,
                    sel_y + 3.0 * scale,
                    (3.0 * scale).max(2.0),
                    (row_h - 6.0 * scale).max(4.0),
                ),
                theme.accent_cyan,
                0.0,
            );
        }
    }
}

/// Rectángulo flotante para el menú de acciones rápidas LSP (`Ctrl+.`).
pub fn code_action_popup_rect(
    layout: &EditorLayout,
    text: &TextLayer,
    theme: &Theme,
    editor: &EditorState,
    popup: &CodeActionPopup,
) -> Option<Rect> {
    if popup.actions.is_empty() {
        return None;
    }
    let scale = layout.scale;
    let row_offset = popup.anchor_line.checked_sub(editor.scroll_y)?;
    let raw_line = editor.line_string(popup.anchor_line);
    let vis_col = visual_col_for_char_col(&raw_line, popup.anchor_col, theme.tab_width);

    let row_h = (theme.small_line_height * scale).round().max(1.0);
    let visible_rows = popup.actions.len().min(LSP_COMPLETION_MAX_ROWS);
    let pad = (8.0 * scale).round();
    let popup_w = (480.0 * scale).min(layout.window.w - 24.0 * scale).max(240.0);
    let popup_h = pad * 2.0 + (visible_rows + 1) as f32 * row_h;

    let anchor_x = layout.code_area.x
        + (vis_col.saturating_sub(editor.scroll_x) as f32) * text.char_width;
    let cursor_y = layout.code_area.y + row_offset as f32 * text.code_line_height;

    let x = anchor_x
        .clamp(
            layout.code_area.x,
            (layout.window.right() - popup_w - 12.0 * scale).max(layout.code_area.x),
        )
        .round();
    let below_y = cursor_y + text.code_line_height + 4.0 * scale;
    let y = if below_y + popup_h <= layout.editor_card.bottom() {
        below_y
    } else {
        (cursor_y - popup_h - 4.0 * scale).max(layout.editor_card.y + 4.0 * scale)
    }
    .round();

    Some(Rect::new(x, y, popup_w, popup_h))
}

fn push_code_action_overlay(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    editor: &EditorState,
    popup: &CodeActionPopup,
) {
    let Some(rect) = code_action_popup_rect(layout, text, theme, editor, popup) else {
        return;
    };
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);
    let pad = (8.0 * scale).round();
    let row_h = (theme.small_line_height * scale).round().max(1.0);

    rects.push_card(rect, theme.bg_elevated, theme.accent_yellow, bw, 0.0);
    rects.push_gradient_rect(
        Rect::new(
            rect.x + bw,
            rect.y + bw,
            (rect.w - bw * 2.0).max(12.0),
            (1.8 * scale).max(1.5),
        ),
        theme.accent_yellow,
        theme.accent_orange,
        false,
        0.0,
    );

    if popup.selected < LSP_COMPLETION_MAX_ROWS {
        let sel_y = rect.y + pad + (popup.selected + 1) as f32 * row_h;
        let sel_rect = Rect::new(rect.x + 5.0 * scale, sel_y, rect.w - 10.0 * scale, row_h);
        rects.push_card(
            sel_rect,
            theme.bg_panel,
            theme.accent_yellow.with_alpha(140),
            bw,
            0.0,
        );
        rects.push_rect(
            Rect::new(
                sel_rect.x + 2.0 * scale,
                sel_y + 2.0 * scale,
                (2.5 * scale).max(2.0),
                (row_h - 4.0 * scale).max(4.0),
            ),
            theme.accent_yellow,
            0.0,
        );
    }
}

/// Rectángulo flotante para Signature Help (`textDocument/signatureHelp`).
pub fn signature_popup_rect(
    layout: &EditorLayout,
    text: &TextLayer,
    theme: &Theme,
    editor: &EditorState,
    sig: &SignatureHelpPopup,
) -> Option<Rect> {
    let scale = layout.scale;
    let row_offset = sig.anchor_line.checked_sub(editor.scroll_y)?;
    let raw_line = editor.line_string(sig.anchor_line);
    let vis_col = visual_col_for_char_col(&raw_line, sig.anchor_col, theme.tab_width);

    let row_h = (theme.small_line_height * scale).round().max(1.0);
    let pad = (9.0 * scale).round();
    let line_count = if sig.help.doc.is_some() { 2 } else { 1 };
    let max_chars = sig
        .help
        .label
        .chars()
        .count()
        .max(sig.help.doc.as_ref().map_or(0, |d| d.chars().count()))
        .clamp(24, 78);
    let est_w = (max_chars as f32 * (theme.small_font_size * 0.64 * scale) + pad * 2.4).round();
    let popup_w = est_w
        .clamp(240.0 * scale, (660.0 * scale).min(layout.window.w - 24.0 * scale));
    let popup_h = (pad * 2.0 + line_count as f32 * row_h).round();

    let anchor_x = layout.code_area.x
        + (vis_col.saturating_sub(editor.scroll_x) as f32) * text.char_width;
    let cursor_y = layout.code_area.y + row_offset as f32 * text.code_line_height;

    let x = anchor_x
        .clamp(
            layout.code_area.x,
            (layout.window.right() - popup_w - 12.0 * scale).max(layout.code_area.x),
        )
        .round();
    let above_y = cursor_y - popup_h - 6.0 * scale;
    let y = if above_y >= layout.editor_card.y + 4.0 * scale {
        above_y
    } else {
        (cursor_y + text.code_line_height + 4.0 * scale)
            .min((layout.editor_card.bottom() - popup_h).max(layout.editor_card.y + 4.0 * scale))
    }
    .round();

    Some(Rect::new(x, y, popup_w, popup_h))
}

fn push_signature_overlay(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    editor: &EditorState,
    sig: &SignatureHelpPopup,
) {
    let Some(rect) = signature_popup_rect(layout, text, theme, editor, sig) else {
        return;
    };
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);
    rects.push_card(rect, theme.bg_elevated, theme.accent_primary.with_alpha(180), bw, 0.0);
    rects.push_gradient_rect(
        Rect::new(
            rect.x + bw,
            rect.y + bw,
            (rect.w - bw * 2.0).max(12.0),
            (1.8 * scale).max(1.5),
        ),
        theme.accent_primary,
        theme.accent_cyan,
        false,
        0.0,
    );
}

/// Rectángulo flotante para el diálogo compacto de renombrado de símbolo (`F2`).
pub fn rename_prompt_rect(
    layout: &EditorLayout,
    text: &TextLayer,
    theme: &Theme,
    editor: &EditorState,
    rename: &RenamePrompt,
) -> Rect {
    let scale = layout.scale;
    let popup_w = (420.0 * scale).min(layout.window.w - 32.0 * scale).max(240.0);
    let popup_h = (56.0 * scale).round();
    let row_offset = rename.line.saturating_sub(editor.scroll_y);
    let raw_line = editor.line_string(rename.line);
    let vis_col = visual_col_for_char_col(&raw_line, editor.cursor_line_col().1, theme.tab_width);

    let anchor_x = layout.code_area.x
        + (vis_col.saturating_sub(editor.scroll_x) as f32) * text.char_width;
    let cursor_y = layout.code_area.y + row_offset as f32 * text.code_line_height;

    let x = anchor_x
        .clamp(
            layout.code_area.x,
            (layout.window.right() - popup_w - 16.0 * scale).max(layout.code_area.x),
        )
        .round();
    let y = (cursor_y + text.code_line_height + 6.0 * scale)
        .min((layout.editor_card.bottom() - popup_h - 8.0 * scale).max(layout.editor_card.y + 8.0 * scale))
        .round();

    Rect::new(x, y, popup_w, popup_h)
}

fn push_rename_overlay(
    rects: &mut RectRenderer,
    text: &TextLayer,
    layout: &EditorLayout,
    theme: &Theme,
    editor: &EditorState,
    rename: &RenamePrompt,
) {
    let rect = rename_prompt_rect(layout, text, theme, editor, rename);
    let scale = layout.scale;
    let bw = (1.4 * scale).max(1.2);
    rects.push_card(rect, theme.bg_elevated, theme.accent_orange, bw, 0.0);
    rects.push_gradient_rect(
        Rect::new(
            rect.x + bw,
            rect.y + bw,
            (rect.w - bw * 2.0).max(12.0),
            (2.0 * scale).max(1.5),
        ),
        theme.accent_orange,
        theme.accent_yellow,
        false,
        0.0,
    );
}

/// 9. Overlay flotante del Gestor de Servidores LSP (`Ctrl+L` o botón `[LSP]`).
#[allow(clippy::too_many_arguments)]
fn push_lsp_manager_overlay(
    rects: &mut RectRenderer,
    layout: &EditorLayout,
    theme: &Theme,
    hover_pos: (f32, f32),
    editor: &EditorState,
    lsp: &LspManager,
    modal_state: &LspServerModal,
) {
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);
    let (hx, hy) = hover_pos;

    rects.push_rect(layout.window, theme.modal_scrim, 0.0);

    let modal = layout.lsp_modal;
    rects.push_card(modal, theme.bg_elevated, theme.border_focus_editor, bw, 0.0);
    rects.push_gradient_rect(
        Rect::new(
            modal.x + bw,
            modal.y + bw,
            (modal.w - bw * 2.0).max(16.0),
            (2.2 * scale).max(1.8),
        ),
        theme.accent_cyan,
        theme.accent_primary,
        false,
        0.0,
    );

    let header_h = (LSP_MODAL_HEADER_H * scale).round();
    rects.push_rect(
        Rect::new(
            modal.x + 12.0 * scale,
            modal.y + header_h,
            (modal.w - 24.0 * scale).max(1.0),
            bw,
        ),
        theme.border,
        0.0,
    );

    rects.push_pill(
        layout.lsp_modal_btn_rescan,
        false,
        theme.accent_cyan,
        layout.lsp_modal_btn_rescan.contains(hx, hy),
        theme,
        bw,
        0.0,
    );
    rects.push_pill(
        layout.lsp_modal_btn_close,
        false,
        theme.accent_orange,
        layout.lsp_modal_btn_close.contains(hx, hy),
        theme,
        bw,
        0.0,
    );

    // Filas de servidores LSP (8 familias)
    let rows = lsp.server_rows(editor.language);
    let row_h = lsp_modal_row_height(scale);
    let max_rows = ((layout.lsp_modal_list.h / row_h).floor() as usize).max(1);
    for (i, row) in rows.iter().take(max_rows).enumerate() {
        let ry = layout.lsp_modal_list.y + i as f32 * row_h;
        let row_rect = Rect::new(
            layout.lsp_modal_list.x,
            ry + 1.0 * scale,
            layout.lsp_modal_list.w,
            (row_h - 3.0 * scale).max(16.0),
        );
        let is_selected = i == modal_state.selected;
        let is_hovered = row_rect.contains(hx, hy);
        let accent = match &row.state {
            LspServerRowState::Running => theme.accent_green,
            LspServerRowState::Starting => theme.accent_yellow,
            LspServerRowState::Available => theme.accent_cyan,
            LspServerRowState::Disabled => theme.text_muted,
            LspServerRowState::Failed(_) => theme.accent_red,
            LspServerRowState::Missing => theme.accent_orange,
        };

        if is_selected {
            rects.push_card(
                row_rect,
                theme.bg_panel,
                accent.with_alpha(155),
                bw,
                0.0,
            );
            rects.push_rect(
                Rect::new(
                    row_rect.x + bw,
                    row_rect.y + 3.0 * scale,
                    (3.0 * scale).max(2.0),
                    (row_rect.h - 6.0 * scale).max(6.0),
                ),
                accent,
                0.0,
            );
        } else if is_hovered {
            rects.push_card(row_rect, theme.bg_panel_hover, theme.border, bw, 0.0);
        } else {
            rects.push_card(
                row_rect,
                theme.bg_surface.with_alpha(180),
                theme.border_subtle,
                bw,
                0.0,
            );
            rects.push_rect(
                Rect::new(
                    row_rect.x + bw,
                    row_rect.y + 6.0 * scale,
                    (2.0 * scale).max(1.5),
                    (row_rect.h - 12.0 * scale).max(4.0),
                ),
                accent.with_alpha(140),
                0.0,
            );
        }
    }

    // Separador antes del bloque de detalles/acciones
    let sep_y = layout.lsp_modal_list.bottom() + 4.0 * scale;
    rects.push_rect(
        Rect::new(
            modal.x + 12.0 * scale,
            sep_y,
            (modal.w - 24.0 * scale).max(1.0),
            bw,
        ),
        theme.border,
        0.0,
    );

    // Campo de comando personalizado del servidor seleccionado
    let cmd_hover = layout.lsp_modal_cmd_input.contains(hx, hy);
    rects.push_card(
        layout.lsp_modal_cmd_input,
        if modal_state.editing_command {
            theme.bg_panel
        } else if cmd_hover {
            theme.bg_panel_hover
        } else {
            theme.bg_editor
        },
        if modal_state.editing_command {
            theme.border_focus_editor
        } else if cmd_hover {
            theme.accent_primary.with_alpha(140)
        } else {
            theme.border
        },
        if modal_state.editing_command {
            (1.4 * scale).max(1.2)
        } else {
            bw
        },
        0.0,
    );

    // 5 botones de acción para el servidor seleccionado
    let selected_row = rows
        .get(modal_state.selected)
        .or_else(|| rows.first());
    let (is_running, is_disabled, has_multi) = selected_row
        .map(|r| {
            (
                r.state.is_active(),
                matches!(r.state, LspServerRowState::Disabled),
                r.detected_count > 1,
            )
        })
        .unwrap_or((false, false, false));

    let action_specs = [
        (true, if is_running { theme.accent_cyan } else { theme.accent_green }),
        (is_running, theme.accent_orange),
        (is_disabled, theme.accent_yellow),
        (modal_state.editing_command || has_multi, theme.accent_primary),
        (false, theme.accent_magenta),
    ];

    for (i, &(active, accent)) in action_specs.iter().enumerate() {
        let rect = layout.lsp_modal_actions[i];
        rects.push_pill(
            rect,
            active,
            accent,
            rect.contains(hx, hy),
            theme,
            bw,
            0.0,
        );
    }

    let _ = LspServerKind::ALL;
}
