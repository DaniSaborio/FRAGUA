//! Preparación de buffers de texto y [`TextArea`]s para la vista del editor.
//!
//! Refleja la distribución de [`EditorLayout`]:
//! - Arriba: exclusivamente el buscador `Ctrl+F` (`↑`, `↓`, `×`).
//! - Centro: explorador lateral, resumen, código con `tree-sitter` y terminal PTY.
//! - Abajo: toda la información de estado y botones (`Inicio`, foco, archivo, `Abrir`,
//!   `Guardar`, coordenadas, `Archivos`, `Terminal`, `↺`).

use glyphon::{Attrs, Buffer, Family, Resolution, Shaping, TextArea, Weight, Wrap};

use crate::app::welcome::shorten_home;
use crate::diagnostics::{diagnostic_counts, diagnostic_on_line};
use crate::editor::EditorState;
use crate::input::FocusTarget;
use crate::lsp::protocol::{LspSeverity, completion_kind_tag};
use crate::lsp::{
    CodeActionPopup, CompletionPopup, HoverPopup, LspManager, LspServerModal, LspServerRowState,
    LspStatusState, RenamePrompt, SignatureHelpPopup,
};
use crate::renderer::scene::{
    LSP_COMPLETION_MAX_ROWS, code_action_popup_rect, completion_popup_rect, hover_popup_rect,
    lsp_modal_row_height, rename_prompt_rect, signature_popup_rect,
};
use crate::renderer::text::helpers::{
    append_scrolled_line_spans, append_windowed_line_spans, centered_pill_area, expand_tabs,
    rect_bounds, shape_pill_buf,
};
use crate::renderer::text::{TextLayer, scaled_metrics};
use crate::syntax::{Language, SyntaxEngine};
use crate::terminal::{TerminalState, resolve_cell_colors};
use crate::ui::layout::{FINDER_HEADER_H, LSP_MODAL_HEADER_H, SIDEBAR_HEADER_H, TERM_HEADER_H};
use crate::ui::{EditorLayout, Rect, Rgba8, Theme};
use crate::workspace::{FuzzyFinder, GlobalSearch, WorkspaceExplorer};

impl TextLayer {
    /// Da forma a todos los textos de la vista del editor y prepara `base_renderer` y `overlay_renderer`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_editor(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &EditorLayout,
        theme: &Theme,
        focus: FocusTarget,
        editor: &EditorState,
        terminal: &TerminalState,
        explorer: &WorkspaceExplorer,
        finder: Option<&FuzzyFinder>,
        global_search: Option<&GlobalSearch>,
        lsp: &LspManager,
        lsp_modal: Option<&LspServerModal>,
        syntax: &mut SyntaxEngine,
    ) {
        self.viewport.update(
            queue,
            Resolution {
                width: layout.window.w as u32,
                height: layout.window.h as u32,
            },
        );

        let scale = layout.scale;
        let mono_owned = self.mono_family.clone();
        let mono_bold_owned = self.mono_bold_family.clone();
        let family = match &mono_owned {
            Some(name) => Family::Name(name.as_str()),
            None => Family::Monospace,
        };
        let base_attrs = Attrs::new().family(family).weight(self.mono_weight);
        let bold_attrs = match &mono_bold_owned {
            Some(name) => Attrs::new()
                .family(Family::Name(name.as_str()))
                .weight(self.mono_bold_weight),
            None => base_attrs.clone().weight(Weight::BOLD),
        };

        // ─── 1. Barra Superior (solo buscador Ctrl+F) ────────────────────────
        let search_text_w = self.shape_top_search(layout, theme, editor, &base_attrs, &bold_attrs);

        // ─── 2. Panel Izquierdo (Archivos + Resumen) ─────────────────────────
        self.shape_sidebar(layout, theme, editor, explorer, lsp, &base_attrs, &bold_attrs);

        // ─── 3. Área Central de Código (Gutter + Tree-Sitter + Error Lens + Banner) ─
        self.shape_code(layout, theme, editor, syntax, &base_attrs);
        let error_banner_text_w =
            self.shape_error_banner(layout, theme, editor, &base_attrs, &bold_attrs);

        // ─── 4. Panel Derecho (Terminal PTY) ─────────────────────────────────
        self.shape_terminal(layout, theme, focus, terminal, &base_attrs, &bold_attrs);

        // ─── 5. Barra Inferior (Información + Botones de Control) ────────────
        let (file_text_w, coords_text_w) = self.shape_bottom_bar(
            layout,
            theme,
            focus,
            editor,
            explorer,
            lsp,
            &base_attrs,
            &bold_attrs,
        );

        // ─── 6. Ensamblar TextAreas de la Capa Base ──────────────────────────
        let ui_h = (theme.ui_line_height * scale).round();
        let sm_h = (theme.small_line_height * scale).round();
        let mut base_areas: Vec<TextArea<'_>> = Vec::with_capacity(28);

        // Barra superior: texto de búsqueda y botones [↑] [↓] [×]
        let search_y = layout.search_bar.y + ((layout.search_bar.h - ui_h) * 0.5).max(0.0);
        base_areas.push(TextArea {
            buffer: &self.search_buf,
            left: layout.search_bar.x + 14.0 * scale,
            top: search_y,
            scale: 1.0,
            bounds: rect_bounds(Rect::new(
                layout.search_bar.x,
                layout.search_bar.y,
                search_text_w + 14.0 * scale,
                layout.search_bar.h,
            )),
            default_color: theme.text_primary.to_glyphon(),
            custom_glyphs: &[],
        });
        let nav_col = if !editor.search.matches.is_empty() {
            theme.accent_cyan
        } else {
            theme.text_muted
        };
        let clr_col = if editor.search.active || !editor.search.query.is_empty() {
            theme.accent_orange
        } else {
            theme.text_muted
        };
        if editor.search.replace_mode {
            for (buf, rect, col) in [
                (&self.btn_replace_one_buf, layout.btn_replace_one, nav_col),
                (&self.btn_replace_all_buf, layout.btn_replace_all, clr_col),
            ] {
                if let Some(area) = centered_pill_area(buf, rect, sm_h, scale, col) {
                    base_areas.push(area);
                }
            }
        }
        for (buf, rect, col) in [
            (&self.btn_search_prev_buf, layout.btn_search_prev, nav_col),
            (&self.btn_search_next_buf, layout.btn_search_next, nav_col),
            (&self.btn_search_clear_buf, layout.btn_search_clear, clr_col),
        ] {
            if let Some(area) = centered_pill_area(buf, rect, sm_h, scale, col) {
                base_areas.push(area);
            }
        }

        // Panel izquierdo (Árbol de directorios + botón colapsar/expandir)
        if let Some(files_rect) = layout.sidebar_files {
            let side_head_h = (SIDEBAR_HEADER_H * scale).round();
            let side_list_top = ((SIDEBAR_HEADER_H + 4.0) * scale).round();
            let head_w = if layout.btn_tree_collapse.w > 0.0 {
                (layout.btn_tree_collapse.x - files_rect.x - 16.0 * scale).max(40.0)
            } else {
                (files_rect.w - 20.0 * scale).max(40.0)
            };
            base_areas.push(TextArea {
                buffer: &self.sidebar_files_header_buf,
                left: files_rect.x + 12.0 * scale,
                top: files_rect.y + ((side_head_h - sm_h) * 0.5).max(4.0 * scale),
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    files_rect.x,
                    files_rect.y,
                    head_w + 12.0 * scale,
                    side_head_h,
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
            if let Some(area) = centered_pill_area(
                &self.sidebar_tree_toggle_buf,
                layout.btn_tree_collapse,
                sm_h,
                scale,
                theme.accent_yellow,
            ) {
                base_areas.push(area);
            }
            let list_right_pad = if explorer.rows.len() > self.sidebar_visible_rows(layout, theme) {
                18.0 * scale
            } else {
                12.0 * scale
            };
            base_areas.push(TextArea {
                buffer: &self.sidebar_files_buf,
                left: files_rect.x + 10.0 * scale,
                top: files_rect.y + side_list_top,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    files_rect.x + 6.0 * scale,
                    files_rect.y + side_head_h + 2.0 * scale,
                    (files_rect.w - list_right_pad).max(20.0),
                    (files_rect.h - side_list_top - 4.0 * scale).max(1.0),
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
        }

        if let Some(stats_rect) = layout.sidebar_stats {
            base_areas.push(TextArea {
                buffer: &self.sidebar_stats_buf,
                left: stats_rect.x + 12.0 * scale,
                top: stats_rect.y + 11.0 * scale,
                scale: 1.0,
                bounds: rect_bounds(stats_rect),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
        }

        // Editor central
        base_areas.push(TextArea {
            buffer: &self.gutter_buf,
            left: layout.gutter.x + (10.0 * scale).round(),
            top: layout.code_area.y,
            scale: 1.0,
            bounds: rect_bounds(Rect::new(
                layout.gutter.x,
                layout.code_area.y,
                layout.gutter.w,
                layout.code_area.h,
            )),
            default_color: theme.text_muted.to_glyphon(),
            custom_glyphs: &[],
        });
        base_areas.push(TextArea {
            buffer: &self.code_buf,
            left: layout.code_area.x,
            top: layout.code_area.y,
            scale: 1.0,
            bounds: rect_bounds(layout.code_area),
            default_color: theme.text_code.to_glyphon(),
            custom_glyphs: &[],
        });

        // Banner de Error Advice (parte inferior de `editor_card`)
        if let Some(banner) = layout.error_banner {
            let banner_y = banner.y + ((banner.h - sm_h) * 0.5).max(0.0);
            base_areas.push(TextArea {
                buffer: &self.error_banner_buf,
                left: banner.x + 12.0 * scale,
                top: banner_y,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    banner.x + 6.0 * scale,
                    banner.y,
                    error_banner_text_w + 10.0 * scale,
                    banner.h,
                )),
                default_color: theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });
            let (errs, _) = diagnostic_counts(&editor.diagnostics);
            let nav_col = if errs > 0 {
                theme.accent_red
            } else {
                theme.accent_yellow
            };
            for (buf, rect) in [
                (&self.btn_diag_prev_buf, layout.btn_diag_prev),
                (&self.btn_diag_next_buf, layout.btn_diag_next),
            ] {
                if let Some(area) = centered_pill_area(buf, rect, sm_h, scale, nav_col) {
                    base_areas.push(area);
                }
            }
        }

        // Panel derecho (Terminal PTY)
        if let Some(t_card) = layout.terminal_card {
            let term_head_h = (TERM_HEADER_H * scale).round();
            let t_head_y = t_card.y + ((term_head_h - sm_h) * 0.5).max(4.0 * scale);
            let show_switch_shell =
                terminal.can_switch_shell() && layout.btn_switch_shell.w > 0.0;
            let header_right = if show_switch_shell {
                layout.btn_switch_shell.x
            } else {
                layout.btn_clear_term.x
            };
            base_areas.push(TextArea {
                buffer: &self.term_header_buf,
                left: t_card.x + 12.0 * scale,
                top: t_head_y,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    t_card.x,
                    t_card.y,
                    (header_right - t_card.x - 4.0 * scale).max(20.0),
                    term_head_h,
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
            if show_switch_shell {
                if let Some(area) = centered_pill_area(
                    &self.term_shell_buf,
                    layout.btn_switch_shell,
                    sm_h,
                    scale,
                    theme.accent_cyan,
                ) {
                    base_areas.push(area);
                }
            }
            if let Some(area) = centered_pill_area(
                &self.term_clear_buf,
                layout.btn_clear_term,
                sm_h,
                scale,
                theme.text_secondary,
            ) {
                base_areas.push(area);
            }
            base_areas.push(TextArea {
                buffer: &self.term_buf,
                left: layout.terminal_area.x,
                top: layout.terminal_area.y,
                scale: 1.0,
                bounds: rect_bounds(layout.terminal_area),
                default_color: theme.text_code.to_glyphon(),
                custom_glyphs: &[],
            });
        }

        // Barra inferior: tarjeta izquierda ([Inicio] + foco), central (archivo + btns), derecha (coords + toggles)
        let bot_sm_y = layout.bottom_nav.y + ((layout.bottom_nav.h - sm_h) * 0.5).max(0.0);
        let bot_ui_y = layout.bottom_file.y + ((layout.bottom_file.h - ui_h) * 0.5).max(0.0);

        if let Some(area) = centered_pill_area(
            &self.btn_home_buf,
            layout.btn_home,
            sm_h,
            scale,
            theme.text_primary,
        ) {
            base_areas.push(area);
        }
        base_areas.push(TextArea {
            buffer: &self.status_focus_buf,
            left: layout.status_focus.x + 6.0 * scale,
            top: bot_sm_y,
            scale: 1.0,
            bounds: rect_bounds(layout.status_focus),
            default_color: theme.text_primary.to_glyphon(),
            custom_glyphs: &[],
        });

        base_areas.push(TextArea {
            buffer: &self.bottom_file_buf,
            left: layout.bottom_file.x + 14.0 * scale,
            top: bot_ui_y,
            scale: 1.0,
            bounds: rect_bounds(Rect::new(
                layout.bottom_file.x,
                layout.bottom_file.y,
                file_text_w + 14.0 * scale,
                layout.bottom_file.h,
            )),
            default_color: theme.text_primary.to_glyphon(),
            custom_glyphs: &[],
        });

        let lsp_btn_col = match lsp.status_for_language(editor.language) {
            LspStatusState::Ready(_) => theme.accent_green,
            LspStatusState::Starting(_) => theme.accent_yellow,
            LspStatusState::Failed(_) => theme.accent_red,
            LspStatusState::Disabled => theme.text_muted,
            LspStatusState::Unsupported | LspStatusState::Unavailable(_) => {
                if lsp.running_server_count() > 0 {
                    theme.accent_cyan
                } else {
                    theme.text_secondary
                }
            }
        };
        for (buf, rect, col) in [
            (&self.btn_lsp_buf, layout.btn_lsp, lsp_btn_col),
            (&self.btn_open_buf, layout.btn_open, theme.text_secondary),
            (&self.btn_save_buf, layout.btn_save, theme.text_primary),
            (&self.btn_side_buf, layout.btn_toggle_sidebar, theme.text_primary),
            (&self.btn_term_buf, layout.btn_toggle_terminal, theme.text_primary),
            (&self.btn_restart_buf, layout.btn_restart_term, theme.accent_orange),
        ] {
            if let Some(area) = centered_pill_area(buf, rect, sm_h, scale, col) {
                base_areas.push(area);
            }
        }

        if coords_text_w >= 40.0 * scale {
            base_areas.push(TextArea {
                buffer: &self.status_coords_buf,
                left: layout.bottom_controls.x + 12.0 * scale,
                top: bot_sm_y,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    layout.bottom_controls.x,
                    layout.bottom_controls.y,
                    coords_text_w + 12.0 * scale,
                    layout.bottom_controls.h,
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
        }

        let _ = self.base_renderer.prepare(
            device,
            queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            base_areas,
            &mut self.swash_cache,
        );

        // ─── 7. Overlay Flotante (Ctrl+P, Ctrl+Shift+F o Popups LSP) ─────────
        let mut overlay_areas: Vec<TextArea<'_>> = Vec::new();
        if let Some(f) = finder {
            self.shape_finder_overlay(layout, theme, f, &base_attrs, &bold_attrs);
            let modal = layout.finder_modal;
            let f_head_h = (FINDER_HEADER_H * scale).round();
            let list_top = modal.y + ((FINDER_HEADER_H + 6.0) * scale).round();
            let list_h = (modal.h - (FINDER_HEADER_H + 14.0) * scale).max(20.0);
            overlay_areas.push(TextArea {
                buffer: &self.finder_header_buf,
                left: modal.x + 14.0 * scale,
                top: modal.y + ((f_head_h - ui_h) * 0.5).max(0.0),
                scale: 1.0,
                bounds: rect_bounds(modal),
                default_color: theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });
            overlay_areas.push(TextArea {
                buffer: &self.finder_list_buf,
                left: modal.x + 12.0 * scale,
                top: list_top,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    modal.x + 8.0 * scale,
                    list_top,
                    modal.w - 16.0 * scale,
                    list_h,
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
        } else if let Some(gs) = global_search {
            self.shape_global_search_overlay(layout, theme, gs, &base_attrs, &bold_attrs);
            let modal = layout.finder_modal;
            let f_head_h = (FINDER_HEADER_H * scale).round();
            let list_top = modal.y + ((FINDER_HEADER_H + 6.0) * scale).round();
            let list_h = (modal.h - (FINDER_HEADER_H + 14.0) * scale).max(20.0);
            overlay_areas.push(TextArea {
                buffer: &self.finder_header_buf,
                left: modal.x + 14.0 * scale,
                top: modal.y + ((f_head_h - ui_h) * 0.5).max(0.0),
                scale: 1.0,
                bounds: rect_bounds(modal),
                default_color: theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });
            overlay_areas.push(TextArea {
                buffer: &self.finder_list_buf,
                left: modal.x + 12.0 * scale,
                top: list_top,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    modal.x + 8.0 * scale,
                    list_top,
                    modal.w - 16.0 * scale,
                    list_h,
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
        } else if let Some(modal_state) = lsp_modal {
            let visible_rows = self.shape_lsp_manager_overlay(
                layout,
                theme,
                editor,
                lsp,
                modal_state,
                &base_attrs,
                &bold_attrs,
            );
            let modal = layout.lsp_modal;
            let header_h = (LSP_MODAL_HEADER_H * scale).round();
            let header_text_w = if layout.lsp_modal_btn_rescan.w > 0.0 {
                (layout.lsp_modal_btn_rescan.x - modal.x - 20.0 * scale).max(80.0)
            } else {
                (layout.lsp_modal_btn_close.x - modal.x - 20.0 * scale).max(80.0)
            };
            overlay_areas.push(TextArea {
                buffer: &self.lsp_modal_header_buf,
                left: modal.x + 14.0 * scale,
                top: modal.y + ((header_h - ui_h) * 0.5).max(0.0),
                scale: 1.0,
                bounds: rect_bounds(Rect::new(modal.x, modal.y, header_text_w + 14.0 * scale, header_h)),
                default_color: theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });
            if let Some(area) = centered_pill_area(
                &self.lsp_modal_rescan_buf,
                layout.lsp_modal_btn_rescan,
                sm_h,
                scale,
                theme.accent_cyan,
            ) {
                overlay_areas.push(area);
            }
            if let Some(area) = centered_pill_area(
                &self.lsp_modal_close_buf,
                layout.lsp_modal_btn_close,
                sm_h,
                scale,
                theme.accent_orange,
            ) {
                overlay_areas.push(area);
            }

            let row_h = lsp_modal_row_height(scale);
            for i in 0..visible_rows {
                let ry = layout.lsp_modal_list.y + i as f32 * row_h;
                let row_rect = Rect::new(layout.lsp_modal_list.x, ry, layout.lsp_modal_list.w, row_h);
                let text_y = ry + ((row_h - sm_h) * 0.5).max(0.0);
                overlay_areas.push(TextArea {
                    buffer: &self.lsp_modal_row_bufs[i],
                    left: layout.lsp_modal_list.x + 10.0 * scale,
                    top: text_y,
                    scale: 1.0,
                    bounds: rect_bounds(row_rect),
                    default_color: theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            let detail_y = layout.lsp_modal_list.bottom() + 9.0 * scale;
            let detail_h = (layout.lsp_modal_cmd_input.y - detail_y - 4.0 * scale).max(16.0);
            overlay_areas.push(TextArea {
                buffer: &self.lsp_modal_detail_buf,
                left: modal.x + 14.0 * scale,
                top: detail_y,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    modal.x + 10.0 * scale,
                    detail_y,
                    (modal.w - 20.0 * scale).max(80.0),
                    detail_h,
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });

            let cmd_text_y =
                layout.lsp_modal_cmd_input.y + ((layout.lsp_modal_cmd_input.h - sm_h) * 0.5).max(0.0);
            overlay_areas.push(TextArea {
                buffer: &self.lsp_modal_cmd_buf,
                left: layout.lsp_modal_cmd_input.x + 10.0 * scale,
                top: cmd_text_y,
                scale: 1.0,
                bounds: rect_bounds(layout.lsp_modal_cmd_input),
                default_color: theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });

            let action_cols = [
                theme.accent_green,
                theme.accent_orange,
                theme.accent_yellow,
                theme.accent_primary,
                theme.accent_magenta,
            ];
            for (i, rect) in layout.lsp_modal_actions.iter().enumerate() {
                if let Some(area) = centered_pill_area(
                    &self.lsp_modal_action_bufs[i],
                    *rect,
                    sm_h,
                    scale,
                    action_cols[i],
                ) {
                    overlay_areas.push(area);
                }
            }

            let footer_y = modal.bottom() - (26.0 * scale).round() + (2.0 * scale);
            overlay_areas.push(TextArea {
                buffer: &self.lsp_modal_footer_buf,
                left: modal.x + 14.0 * scale,
                top: footer_y,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    modal.x + 10.0 * scale,
                    footer_y - 2.0 * scale,
                    (modal.w - 20.0 * scale).max(80.0),
                    28.0 * scale,
                )),
                default_color: theme.text_muted.to_glyphon(),
                custom_glyphs: &[],
            });
        } else if let Some(rename) = &lsp.rename_prompt {
            let rect = rename_prompt_rect(layout, self, theme, editor, rename);
            self.shape_rename_overlay(rect, layout, theme, rename, &base_attrs, &bold_attrs);
            let pad = (9.0 * scale).round();
            overlay_areas.push(TextArea {
                buffer: &self.lsp_popup_buf,
                left: rect.x + pad,
                top: rect.y + pad,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    rect.x + 6.0 * scale,
                    rect.y + 6.0 * scale,
                    (rect.w - 12.0 * scale).max(20.0),
                    (rect.h - 12.0 * scale).max(12.0),
                )),
                default_color: theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });
        } else if let Some(ca) = &lsp.code_actions {
            if let Some(rect) = code_action_popup_rect(layout, self, theme, editor, ca) {
                self.shape_code_actions_overlay(rect, layout, theme, ca, &base_attrs, &bold_attrs);
                let pad = (8.0 * scale).round();
                overlay_areas.push(TextArea {
                    buffer: &self.lsp_popup_buf,
                    left: rect.x + 11.0 * scale,
                    top: rect.y + pad,
                    scale: 1.0,
                    bounds: rect_bounds(Rect::new(
                        rect.x + 6.0 * scale,
                        rect.y + pad,
                        (rect.w - 12.0 * scale).max(20.0),
                        (rect.h - pad * 2.0).max(12.0),
                    )),
                    default_color: theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        } else if let Some(popup) = &lsp.completion {
            if let Some(rect) = completion_popup_rect(layout, self, theme, editor, popup) {
                self.shape_completion_overlay(rect, layout, theme, popup, &base_attrs, &bold_attrs);
                let pad = (8.0 * scale).round();
                overlay_areas.push(TextArea {
                    buffer: &self.lsp_popup_buf,
                    left: rect.x + 11.0 * scale,
                    top: rect.y + pad,
                    scale: 1.0,
                    bounds: rect_bounds(Rect::new(
                        rect.x + 6.0 * scale,
                        rect.y + pad,
                        (rect.w - 12.0 * scale).max(20.0),
                        (rect.h - pad * 2.0).max(12.0),
                    )),
                    default_color: theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        } else if let Some(sig) = &lsp.signature_help {
            if let Some(rect) = signature_popup_rect(layout, self, theme, editor, sig) {
                self.shape_signature_overlay(rect, layout, theme, sig, &base_attrs, &bold_attrs);
                let pad = (9.0 * scale).round();
                overlay_areas.push(TextArea {
                    buffer: &self.lsp_popup_buf,
                    left: rect.x + pad,
                    top: rect.y + pad,
                    scale: 1.0,
                    bounds: rect_bounds(Rect::new(
                        rect.x + 6.0 * scale,
                        rect.y + 6.0 * scale,
                        (rect.w - 12.0 * scale).max(20.0),
                        (rect.h - 12.0 * scale).max(12.0),
                    )),
                    default_color: theme.text_code.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        } else if let Some(hover) = &lsp.hover {
            if let Some(rect) = hover_popup_rect(layout, self, theme, editor, hover) {
                self.shape_hover_overlay(rect, layout, theme, hover, &base_attrs, &bold_attrs);
                let pad = (10.0 * scale).round();
                overlay_areas.push(TextArea {
                    buffer: &self.lsp_popup_buf,
                    left: rect.x + pad,
                    top: rect.y + pad,
                    scale: 1.0,
                    bounds: rect_bounds(Rect::new(
                        rect.x + 6.0 * scale,
                        rect.y + 6.0 * scale,
                        (rect.w - 12.0 * scale).max(20.0),
                        (rect.h - 12.0 * scale).max(12.0),
                    )),
                    default_color: theme.text_code.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        }

        let _ = self.overlay_renderer.prepare(
            device,
            queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            overlay_areas,
            &mut self.swash_cache,
        );
    }

    fn shape_top_search(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        editor: &EditorState,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) -> f32 {
        let scale = layout.scale;
        let right_edge = if editor.search.replace_mode && layout.btn_replace_one.w > 0.0 {
            layout.btn_replace_one.x
        } else if layout.btn_search_prev.w > 0.0 {
            layout.btn_search_prev.x
        } else {
            layout.search_bar.right() - 4.0 * scale
        };
        let search_text_w = (right_edge - layout.search_bar.x - 20.0 * scale).max(60.0);
        let search_active = editor.search.active;
        let query_display = if editor.search.query.is_empty() {
            "Buscar en el archivo actual..."
        } else {
            editor.search.query.as_str()
        };
        let query_color = if editor.search.query.is_empty() {
            theme.text_muted
        } else if search_active && !editor.search.focus_replace {
            theme.text_primary
        } else {
            theme.text_secondary
        };

        let (find_cursor, count_label, count_color) = if search_active {
            let (lbl, col) = if editor.search.query.is_empty() {
                (
                    if editor.search.replace_mode {
                        "  Tab cambiar".to_string()
                    } else {
                        "  Enter sig · Ctrl+H remp · Esc".to_string()
                    },
                    theme.text_muted,
                )
            } else if editor.search.matches.is_empty() {
                ("  0/0".to_string(), theme.accent_red)
            } else {
                (
                    format!(
                        "  {}/{}",
                        editor.search.current + 1,
                        editor.search.matches.len()
                    ),
                    theme.accent_cyan,
                )
            };
            (if editor.search.focus_replace { "" } else { "│" }, lbl, col)
        } else {
            ("", "  [Ctrl+F · Ctrl+H · Ctrl+Shift+F]".to_string(), theme.text_muted)
        };
        let prefix_col = if search_active && !editor.search.focus_replace {
            theme.accent_cyan
        } else {
            theme.accent_primary
        };

        self.search_buf
            .set_size(Some(search_text_w), Some(layout.search_bar.h));
        if editor.search.replace_mode {
            let rep_disp = if editor.search.replace_text.is_empty() {
                "nuevo texto..."
            } else {
                editor.search.replace_text.as_str()
            };
            let rep_col = if editor.search.replace_text.is_empty() {
                theme.text_muted
            } else if editor.search.focus_replace {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let rep_prefix_col = if editor.search.focus_replace {
                theme.accent_orange
            } else {
                theme.text_muted
            };
            let rep_cursor = if editor.search.focus_replace { "│" } else { "" };
            self.search_buf.set_rich_text(
                [
                    ("Buscar › ", bold_attrs.clone().color(prefix_col.to_glyphon())),
                    (
                        query_display,
                        base_attrs.clone().color(query_color.to_glyphon()),
                    ),
                    (
                        find_cursor,
                        base_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                    ),
                    (
                        count_label.as_str(),
                        base_attrs.clone().color(count_color.to_glyphon()),
                    ),
                    (
                        "   │   Reemplazar › ",
                        bold_attrs.clone().color(rep_prefix_col.to_glyphon()),
                    ),
                    (rep_disp, base_attrs.clone().color(rep_col.to_glyphon())),
                    (
                        rep_cursor,
                        base_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                    ),
                ],
                base_attrs,
                Shaping::Advanced,
                None,
            );
        } else {
            self.search_buf.set_rich_text(
                [
                    ("Buscar › ", bold_attrs.clone().color(prefix_col.to_glyphon())),
                    (
                        query_display,
                        base_attrs.clone().color(query_color.to_glyphon()),
                    ),
                    (
                        find_cursor,
                        base_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                    ),
                    (
                        count_label.as_str(),
                        base_attrs.clone().color(count_color.to_glyphon()),
                    ),
                ],
                base_attrs,
                Shaping::Advanced,
                None,
            );
        }
        self.search_buf
            .shape_until_scroll(&mut self.font_system, false);

        let nav_col = if !editor.search.matches.is_empty() {
            theme.accent_cyan
        } else {
            theme.text_muted
        };
        let clr_col = if search_active || !editor.search.query.is_empty() {
            theme.accent_orange
        } else {
            theme.text_muted
        };
        if editor.search.replace_mode {
            shape_pill_buf(
                &mut self.font_system,
                &mut self.btn_replace_one_buf,
                layout.btn_replace_one,
                "Remp",
                bold_attrs,
                nav_col,
            );
            shape_pill_buf(
                &mut self.font_system,
                &mut self.btn_replace_all_buf,
                layout.btn_replace_all,
                "Todo",
                bold_attrs,
                clr_col,
            );
        }
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_search_prev_buf,
            layout.btn_search_prev,
            "↑",
            bold_attrs,
            nav_col,
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_search_next_buf,
            layout.btn_search_next,
            "↓",
            bold_attrs,
            nav_col,
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_search_clear_buf,
            layout.btn_search_clear,
            "×",
            bold_attrs,
            clr_col,
        );

        search_text_w
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_sidebar(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        editor: &EditorState,
        explorer: &WorkspaceExplorer,
        lsp: &LspManager,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;

        if let Some(files_rect) = layout.sidebar_files {
            let head_w = if layout.btn_tree_collapse.w > 0.0 {
                (layout.btn_tree_collapse.x - files_rect.x - 16.0 * scale).max(40.0)
            } else {
                (files_rect.w - 20.0 * scale).max(40.0)
            };
            self.sidebar_files_header_buf
                .set_size(Some(head_w), Some(28.0 * scale));
            let root_title = explorer.root_name.to_uppercase();
            let count_txt = if explorer.scanning {
                " …".to_string()
            } else {
                format!(" · {}", explorer.total_files)
            };
            self.sidebar_files_header_buf.set_rich_text(
                [
                    (
                        "▾ ",
                        bold_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                    ),
                    (
                        root_title.as_str(),
                        bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                    ),
                    (
                        count_txt.as_str(),
                        base_attrs.clone().color(theme.text_muted.to_glyphon()),
                    ),
                ],
                base_attrs,
                Shaping::Advanced,
                None,
            );
            self.sidebar_files_header_buf
                .shape_until_scroll(&mut self.font_system, false);

            shape_pill_buf(
                &mut self.font_system,
                &mut self.sidebar_tree_toggle_buf,
                layout.btn_tree_collapse,
                if explorer.any_expanded() { "−" } else { "+" },
                bold_attrs,
                theme.accent_yellow,
            );

            let max_rows = self.sidebar_visible_rows(layout, theme);
            let mut spans: Vec<(String, Rgba8, bool)> = Vec::new();
            let active_path = editor.file_path.as_deref();
            let (active_errs, active_warns) = diagnostic_counts(&editor.diagnostics);

            if explorer.rows.is_empty() {
                let msg = if explorer.scanning {
                    "  Escaneando árbol..."
                } else {
                    "  Carpeta vacía"
                };
                spans.push((msg.into(), theme.text_muted, false));
            } else {
                let guide_col = theme.text_muted.with_alpha(150);
                for row in explorer.rows.iter().skip(explorer.scroll).take(max_rows) {
                    // Conectores visuales del árbol (`│ `, `├─`, `└─`)
                    if row.depth > 0 {
                        let mut prefix = String::with_capacity(row.depth * 3 + 2);
                        for &continues in row.ancestor_continues.iter().skip(1) {
                            prefix.push_str(if continues { "│ " } else { "  " });
                        }
                        prefix.push_str(if row.is_last { "└─" } else { "├─" });
                        spans.push((prefix, guide_col, false));
                    }

                    if row.is_dir {
                        let (chev, chev_col) = if row.expanded {
                            ("▾ ", theme.accent_yellow)
                        } else {
                            ("▸ ", theme.accent_cyan)
                        };
                        spans.push((chev.into(), chev_col, true));
                        spans.push((format!("{}/\n", row.name), theme.text_primary, true));
                    } else {
                        let is_active = active_path.is_some_and(|p| p == row.path.as_path());
                        let dot_col = file_badge_color(&row.path, theme);
                        let dot = if is_active { "▸ " } else { "• " };
                        spans.push((dot.into(), dot_col, is_active));

                        let name_col = if is_active {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        };
                        spans.push((row.name.clone(), name_col, is_active));

                        // Indicador visual si el archivo tiene errores o avisos
                        let (f_err, f_warn) = if is_active {
                            (active_errs, active_warns)
                        } else {
                            lsp.diagnostic_counts(Some(row.path.as_path()))
                        };
                        if f_err > 0 {
                            spans.push((" ●".into(), theme.accent_red, true));
                        } else if f_warn > 0 {
                            spans.push((" ●".into(), theme.accent_yellow, true));
                        }
                        spans.push(("\n".into(), name_col, false));
                    }
                }
            }

            let list_right_pad = if explorer.rows.len() > max_rows {
                22.0 * scale
            } else {
                18.0 * scale
            };
            self.sidebar_files_buf.set_size(
                Some((files_rect.w - list_right_pad).max(40.0)),
                Some((files_rect.h - 36.0 * scale).max(20.0)),
            );
            let rich: Vec<(&str, Attrs<'_>)> = spans
                .iter()
                .map(|(s, c, is_bold)| {
                    let a = if *is_bold {
                        bold_attrs.clone()
                    } else {
                        base_attrs.clone()
                    };
                    (s.as_str(), a.color(c.to_glyphon()))
                })
                .collect();
            self.sidebar_files_buf
                .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
            self.sidebar_files_buf
                .shape_until_scroll(&mut self.font_system, false);
        }

        if let Some(stats_rect) = layout.sidebar_stats {
            let (cur_line, _) = editor.cursor_line_col();
            let total_lines = editor.total_lines();
            let progress_pct =
                (((cur_line + 1) as f32 / total_lines as f32) * 100.0).round() as u32;
            let chars = editor.total_chars();
            let bytes = editor.total_bytes();
            let size_label = if bytes >= 1024 {
                format!("{chars} ch · {:.1} KB", bytes as f32 / 1024.0)
            } else {
                format!("{chars} ch · {bytes} B")
            };

            let l_lines = format!("{total_lines}\n");
            let l_size = format!("{size_label}\n");
            let l_lang = format!("{}\n", editor.language.label());
            let l_pos = format!("{progress_pct}%\n");

            let (errs, warns) = diagnostic_counts(&editor.diagnostics);
            let (l_advice, advice_col) = if errs > 0 {
                (format!("✖ {errs}E {warns}W\n"), theme.accent_red)
            } else if warns > 0 {
                (format!("⚠ {warns}W\n"), theme.accent_yellow)
            } else {
                ("✓ Sin errores\n".to_string(), theme.accent_green)
            };

            let (l_lsp, lsp_col) = match lsp.status_for_language(editor.language) {
                LspStatusState::Unsupported => ("sintaxis\n".to_string(), theme.text_muted),
                LspStatusState::Disabled => ("deshabilitado\n".to_string(), theme.text_muted),
                LspStatusState::Starting(name) => (format!("{name}…\n"), theme.accent_yellow),
                LspStatusState::Ready(name) => (format!("{name}\n"), theme.accent_green),
                LspStatusState::Unavailable(bin) => (format!("sin {bin}\n"), theme.text_muted),
                LspStatusState::Failed(_) => ("detenido\n".to_string(), theme.accent_red),
            };

            let stats_lines = [
                ("RESUMEN\n\n", theme.text_primary),
                ("Líneas    ", theme.text_muted),
                (l_lines.as_str(), theme.text_primary),
                ("Tamaño    ", theme.text_muted),
                (l_size.as_str(), theme.text_primary),
                ("Lenguaje  ", theme.text_muted),
                (l_lang.as_str(), theme.accent_cyan),
                ("Errores   ", theme.text_muted),
                (l_advice.as_str(), advice_col),
                ("LSP       ", theme.text_muted),
                (l_lsp.as_str(), lsp_col),
                ("Posición  ", theme.text_muted),
                (l_pos.as_str(), theme.accent_primary),
            ];

            self.sidebar_stats_buf.set_size(
                Some((stats_rect.w - 22.0 * scale).max(40.0)),
                Some((stats_rect.h - 28.0 * scale).max(20.0)),
            );
            let rich: Vec<(&str, Attrs<'_>)> = stats_lines
                .iter()
                .map(|(t, c)| (*t, base_attrs.clone().color(c.to_glyphon())))
                .collect();
            self.sidebar_stats_buf
                .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
            self.sidebar_stats_buf
                .shape_until_scroll(&mut self.font_system, false);
        }
    }

    fn shape_code(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        editor: &EditorState,
        syntax: &mut SyntaxEngine,
        base_attrs: &Attrs<'_>,
    ) {
        let visible_lines = self.visible_code_lines(layout);
        let visible_cols = self.visible_code_cols(layout);
        let total_lines = editor.total_lines();
        let start_line = editor.scroll_y.min(total_lines.saturating_sub(1));
        let wrapped_rows = editor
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
        let (cursor_line, _) = editor.cursor_line_col();

        let context_start = start_line.saturating_sub(24);
        let prefix_lines: Vec<String> = (context_start..start_line)
            .map(|l| expand_tabs(&editor.line_string(l), theme.tab_width))
            .collect();
        let raw_visible_lines: Vec<String> = (start_line..end_line)
            .map(|l| expand_tabs(&editor.line_string(l), theme.tab_width))
            .collect();

        syntax.set_language(editor.language);
        let highlighted =
            syntax.highlight_viewport_lines(&prefix_lines, &raw_visible_lines, theme);

        let digits = total_lines.max(1).to_string().len().max(3);
        let mut gutter_owned: Vec<(String, Rgba8)> = Vec::with_capacity(visible_lines);
        let mut code_owned: Vec<(String, Rgba8)> = Vec::with_capacity(visible_lines * 6);

        if let Some(wrows) = &wrapped_rows {
            for wr in wrows {
                let line_idx = wr.logical_line;
                let color =
                    match diagnostic_on_line(&editor.diagnostics, line_idx).map(|d| d.severity) {
                        Some(LspSeverity::Error) => theme.accent_red,
                        Some(LspSeverity::Warning) => theme.accent_yellow,
                        _ if line_idx == cursor_line => theme.text_primary,
                        _ => theme.text_muted,
                    };
                if wr.wrap_idx == 0 {
                    gutter_owned.push((
                        format!("{:>width$}\n", line_idx + 1, width = digits),
                        color,
                    ));
                } else {
                    gutter_owned.push((
                        format!("{:>width$}\n", "·", width = digits),
                        theme.text_muted,
                    ));
                }

                let rel = line_idx - start_line;
                if let Some(line_str) = raw_visible_lines.get(rel) {
                    let line_spans = highlighted.get(rel).map(Vec::as_slice).unwrap_or(&[]);
                    append_windowed_line_spans(
                        line_str,
                        line_spans,
                        wr.vis_start,
                        wr.vis_end,
                        theme.text_code,
                        &mut code_owned,
                    );
                    if wr.is_last_segment
                        && let Some(diag) = diagnostic_on_line(&editor.diagnostics, line_idx)
                    {
                        let drawn_cols = wr.vis_end.saturating_sub(wr.vis_start);
                        if drawn_cols + 4 < visible_cols {
                            let avail = visible_cols.saturating_sub(drawn_cols + 3);
                            let raw_hint = diag.inline_summary();
                            let hint = truncate_chars(&raw_hint, avail.max(12));
                            let hint_col = match diag.severity {
                                LspSeverity::Error => theme.accent_red.with_alpha(230),
                                LspSeverity::Warning => theme.accent_yellow.with_alpha(220),
                                LspSeverity::Information => theme.accent_cyan.with_alpha(210),
                                LspSeverity::Hint => theme.text_muted,
                            };
                            code_owned.push((format!("   {hint}"), hint_col));
                        }
                    }
                }
                code_owned.push(("\n".into(), theme.text_code));
            }
        } else {
            for line_idx in start_line..end_line {
                let color =
                    match diagnostic_on_line(&editor.diagnostics, line_idx).map(|d| d.severity) {
                        Some(LspSeverity::Error) => theme.accent_red,
                        Some(LspSeverity::Warning) => theme.accent_yellow,
                        _ if line_idx == cursor_line => theme.text_primary,
                        _ => theme.text_muted,
                    };
                gutter_owned.push((
                    format!("{:>width$}\n", line_idx + 1, width = digits),
                    color,
                ));
            }

            for (row, line_str) in raw_visible_lines.iter().enumerate() {
                let line_idx = start_line + row;
                let line_spans = highlighted.get(row).map(Vec::as_slice).unwrap_or(&[]);
                append_scrolled_line_spans(
                    line_str,
                    line_spans,
                    editor.scroll_x,
                    theme.text_code,
                    &mut code_owned,
                );

                // Inline Error Advice (Error Lens) al final de cada línea con error o aviso
                if let Some(diag) = diagnostic_on_line(&editor.diagnostics, line_idx) {
                    let line_vis_len = line_str.chars().count();
                    let drawn_cols = line_vis_len.saturating_sub(editor.scroll_x);
                    if drawn_cols + 4 < visible_cols {
                        let avail = visible_cols.saturating_sub(drawn_cols + 3);
                        let raw_hint = diag.inline_summary();
                        let hint = truncate_chars(&raw_hint, avail.max(12));
                        let hint_col = match diag.severity {
                            LspSeverity::Error => theme.accent_red.with_alpha(230),
                            LspSeverity::Warning => theme.accent_yellow.with_alpha(220),
                            LspSeverity::Information => theme.accent_cyan.with_alpha(210),
                            LspSeverity::Hint => theme.text_muted,
                        };
                        code_owned.push((format!("   {hint}"), hint_col));
                    }
                }

                code_owned.push(("\n".into(), theme.text_code));
            }
        }

        self.gutter_buf.set_size(
            Some(layout.gutter.w),
            Some(layout.code_area.h + self.code_line_height),
        );
        let gutter_rich: Vec<(&str, Attrs<'_>)> = gutter_owned
            .iter()
            .map(|(s, c)| (s.as_str(), base_attrs.clone().color(c.to_glyphon())))
            .collect();
        self.gutter_buf
            .set_rich_text(gutter_rich, base_attrs, Shaping::Advanced, None);
        self.gutter_buf
            .shape_until_scroll(&mut self.font_system, false);

        self.code_buf.set_size(
            Some(layout.code_area.w + self.char_width * 4.0),
            Some(layout.code_area.h + self.code_line_height),
        );
        let code_rich: Vec<(&str, Attrs<'_>)> = code_owned
            .iter()
            .map(|(s, c)| (s.as_str(), base_attrs.clone().color(c.to_glyphon())))
            .collect();
        self.code_buf
            .set_rich_text(code_rich, base_attrs, Shaping::Advanced, None);
        self.code_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    fn shape_error_banner(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        editor: &EditorState,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) -> f32 {
        let Some(banner) = layout.error_banner else {
            return 0.0;
        };
        let scale = layout.scale;
        let text_w = if layout.btn_diag_prev.w > 0.0 {
            (layout.btn_diag_prev.x - banner.x - 18.0 * scale).max(60.0)
        } else {
            (banner.w - 20.0 * scale).max(60.0)
        };

        let (cursor_line, _) = editor.cursor_line_col();
        let (errs, warns) = diagnostic_counts(&editor.diagnostics);

        let mut spans: Vec<(String, Rgba8, bool)> = Vec::with_capacity(8);
        if let Some(diag) = diagnostic_on_line(&editor.diagnostics, cursor_line) {
            let (badge, col) = match diag.severity {
                LspSeverity::Error => ("✖ ERROR", theme.accent_red),
                LspSeverity::Warning => ("⚠ AVISO", theme.accent_yellow),
                LspSeverity::Information => ("ℹ INFO", theme.accent_cyan),
                LspSeverity::Hint => ("💡 TIP", theme.text_secondary),
            };
            let loc = format!(
                " · Ln {}:{} ",
                diag.range.start.line + 1,
                diag.range.start.character + 1
            );
            spans.push((badge.into(), col, true));
            spans.push((loc, theme.text_muted, false));
            spans.push((diag.message.clone(), theme.text_primary, true));
            if let Some(advice) = &diag.advice {
                spans.push(("   Consejo: ".into(), theme.accent_cyan, true));
                spans.push((advice.clone(), theme.text_code, false));
            }
        } else if let Some(first) = editor.diagnostics.first() {
            let col = if errs > 0 {
                theme.accent_red
            } else {
                theme.accent_yellow
            };
            let summary = match (errs, warns) {
                (e, 0) if e == 1 => "✖ 1 error".to_string(),
                (e, 0) => format!("✖ {e} errores"),
                (0, w) if w == 1 => "⚠ 1 aviso".to_string(),
                (0, w) => format!("⚠ {w} avisos"),
                (e, w) => format!("✖ {e}E · ⚠ {w}W"),
            };
            spans.push((summary, col, true));
            spans.push((
                format!("  ·  Ln {}: ", first.range.start.line + 1),
                theme.text_muted,
                false,
            ));
            spans.push((first.message.clone(), theme.text_primary, false));
            if let Some(advice) = &first.advice {
                spans.push((" · ".into(), theme.text_muted, false));
                spans.push((advice.clone(), theme.accent_cyan, false));
            }
            spans.push(("  [F8]".into(), theme.text_muted, false));
        }

        self.error_banner_buf
            .set_size(Some(text_w), Some(banner.h));
        let rich: Vec<(&str, Attrs<'_>)> = spans
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold {
                    bold_attrs.clone()
                } else {
                    base_attrs.clone()
                };
                (s.as_str(), a.color(c.to_glyphon()))
            })
            .collect();
        self.error_banner_buf
            .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
        self.error_banner_buf
            .shape_until_scroll(&mut self.font_system, false);

        let nav_col = if errs > 0 {
            theme.accent_red
        } else {
            theme.accent_yellow
        };
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_diag_prev_buf,
            layout.btn_diag_prev,
            "↑",
            bold_attrs,
            nav_col,
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_diag_next_buf,
            layout.btn_diag_next,
            "↓",
            bold_attrs,
            nav_col,
        );

        text_w
    }

    fn shape_terminal(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        focus: FocusTarget,
        terminal: &TerminalState,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;

        if let Some(t_card) = layout.terminal_card {
            let term_status = if !terminal.alive {
                ("  ● Detenida", theme.accent_red)
            } else if focus == FocusTarget::Terminal {
                ("  ● En foco", theme.accent_cyan)
            } else {
                ("  ● Activa", theme.accent_green)
            };
            let shell_txt = format!("FORGESH · {}", terminal.shell_label);
            let scroll_tag = if terminal.scroll_offset > 0 {
                format!("  [↑{}]", terminal.scroll_offset)
            } else {
                String::new()
            };

            let show_switch_shell =
                terminal.can_switch_shell() && layout.btn_switch_shell.w > 0.0;
            let header_right = if show_switch_shell {
                layout.btn_switch_shell.x
            } else {
                layout.btn_clear_term.x
            };
            self.term_header_buf.set_size(
                Some((header_right - t_card.x - 16.0 * scale).max(60.0)),
                Some(28.0 * scale),
            );
            self.term_header_buf.set_rich_text(
                [
                    (
                        shell_txt.as_str(),
                        bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                    ),
                    (
                        term_status.0,
                        base_attrs.clone().color(term_status.1.to_glyphon()),
                    ),
                    (
                        scroll_tag.as_str(),
                        base_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                    ),
                ],
                base_attrs,
                Shaping::Advanced,
                None,
            );
            self.term_header_buf
                .shape_until_scroll(&mut self.font_system, false);

            if show_switch_shell {
                shape_pill_buf(
                    &mut self.font_system,
                    &mut self.term_shell_buf,
                    layout.btn_switch_shell,
                    "Shell ⇄",
                    bold_attrs,
                    theme.accent_cyan,
                );
            }

            shape_pill_buf(
                &mut self.font_system,
                &mut self.term_clear_buf,
                layout.btn_clear_term,
                "Limpiar",
                bold_attrs,
                theme.text_secondary,
            );

            let mut term_spans: Vec<(String, Rgba8, bool)> =
                Vec::with_capacity(terminal.rows * 4);
            for r in 0..terminal.rows {
                if let Some(row_cells) = terminal.visible_row(r) {
                    let mut run_text = String::new();
                    let mut run_style: Option<(Rgba8, bool)> = None;
                    for cell in row_cells.iter().take(terminal.cols) {
                        let (fg, _bg) = resolve_cell_colors(cell, theme);
                        let key = (fg, cell.bold);
                        if run_style == Some(key) {
                            run_text.push(cell.ch);
                        } else {
                            if !run_text.is_empty() {
                                if let Some((c, b)) = run_style {
                                    term_spans.push((std::mem::take(&mut run_text), c, b));
                                }
                            }
                            run_style = Some(key);
                            run_text.push(cell.ch);
                        }
                    }
                    if !run_text.is_empty() {
                        if let Some((c, b)) = run_style {
                            term_spans.push((run_text, c, b));
                        }
                    }
                }
                term_spans.push(("\n".into(), theme.text_code, false));
            }

            self.term_buf.set_size(
                Some(layout.terminal_area.w + self.term_char_width * 2.0),
                Some(layout.terminal_area.h + self.term_line_height),
            );
            let term_rich: Vec<(&str, Attrs<'_>)> = term_spans
                .iter()
                .map(|(s, c, is_bold)| {
                    let a = if *is_bold {
                        bold_attrs.clone()
                    } else {
                        base_attrs.clone()
                    };
                    (s.as_str(), a.color(c.to_glyphon()))
                })
                .collect();
            self.term_buf
                .set_rich_text(term_rich, base_attrs, Shaping::Advanced, None);
            self.term_buf
                .shape_until_scroll(&mut self.font_system, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_bottom_bar(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        focus: FocusTarget,
        editor: &EditorState,
        explorer: &WorkspaceExplorer,
        lsp: &LspManager,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) -> (f32, f32) {
        let scale = layout.scale;

        // 1. Tarjeta izquierda: [Inicio] + Foco
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_home_buf,
            layout.btn_home,
            "Inicio",
            bold_attrs,
            theme.text_primary,
        );

        let (focus_icon, focus_name, focus_col) = match focus {
            FocusTarget::Editor => ("● ", "Editor", theme.accent_primary),
            FocusTarget::Terminal => ("❯ ", "Terminal", theme.accent_cyan),
        };
        self.status_focus_buf.set_size(
            Some((layout.status_focus.w - 12.0 * scale).max(30.0)),
            Some(layout.status_focus.h),
        );
        self.status_focus_buf.set_rich_text(
            [
                (focus_icon, bold_attrs.clone().color(focus_col.to_glyphon())),
                (
                    focus_name,
                    bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                ),
                (
                    " · Ctrl+`",
                    base_attrs.clone().color(theme.text_muted.to_glyphon()),
                ),
            ],
            base_attrs,
            Shaping::Advanced,
            None,
        );
        self.status_focus_buf
            .shape_until_scroll(&mut self.font_system, false);

        // 2. Tarjeta central: archivo activo + estado + lenguaje + botones [Abrir] [Guardar]
        let dirty_badge = if editor.modified {
            "  ● Modificado"
        } else {
            "  ● Guardado"
        };
        let dirty_color = if editor.modified {
            theme.accent_orange
        } else {
            theme.accent_green
        };
        let fname = editor.display_filename();
        let lang_badge = format!("  [{}]", editor.language.label());

        let (errs, warns) = diagnostic_counts(&editor.diagnostics);
        let (lsp_badge, lsp_badge_col) = if errs > 0 || warns > 0 {
            let col = if errs > 0 {
                theme.accent_red
            } else {
                theme.accent_yellow
            };
            (format!("  ✖ {errs}E {warns}W"), col)
        } else {
            match lsp.status_for_language(editor.language) {
                LspStatusState::Unsupported => (String::new(), theme.text_muted),
                LspStatusState::Disabled => ("  ⊘ LSP off".to_string(), theme.text_muted),
                LspStatusState::Starting(_) => ("  ● LSP…".to_string(), theme.accent_yellow),
                LspStatusState::Ready(_) => ("  ● LSP".to_string(), theme.accent_green),
                LspStatusState::Unavailable(bin) => (format!("  ○ sin {bin}"), theme.text_muted),
                LspStatusState::Failed(_) => ("  ✖ LSP".to_string(), theme.accent_red),
            }
        };

        let (cursor_line_now, _) = editor.cursor_line_col();
        let (trail_notice, trail_color) = if let Some(msg) = &editor.status_notice {
            (format!("  · {msg}"), theme.text_secondary)
        } else if let Some(diag) = diagnostic_on_line(&editor.diagnostics, cursor_line_now) {
            let col = match diag.severity {
                LspSeverity::Error => theme.accent_red,
                LspSeverity::Warning => theme.accent_yellow,
                LspSeverity::Information => theme.accent_cyan,
                LspSeverity::Hint => theme.text_secondary,
            };
            (format!("  · {}: {}", diag.severity.prefix(), diag.message), col)
        } else {
            let rel = editor.display_path(&explorer.root);
            if editor.file_path.is_some() && rel != fname {
                (format!("  · {rel}"), theme.text_secondary)
            } else {
                (String::new(), theme.text_secondary)
            }
        };
        let file_text_w = if layout.btn_lsp.w > 0.0 {
            (layout.btn_lsp.x - layout.bottom_file.x - 20.0 * scale).max(60.0)
        } else if layout.btn_open.w > 0.0 {
            (layout.btn_open.x - layout.bottom_file.x - 20.0 * scale).max(60.0)
        } else {
            (layout.bottom_file.w - 24.0 * scale).max(60.0)
        };
        self.bottom_file_buf
            .set_size(Some(file_text_w), Some(layout.bottom_file.h));
        self.bottom_file_buf.set_rich_text(
            [
                (
                    fname.as_str(),
                    bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                ),
                (
                    dirty_badge,
                    base_attrs.clone().color(dirty_color.to_glyphon()),
                ),
                (
                    lang_badge.as_str(),
                    base_attrs.clone().color(theme.accent_cyan.to_glyphon()),
                ),
                (
                    lsp_badge.as_str(),
                    base_attrs.clone().color(lsp_badge_col.to_glyphon()),
                ),
                (
                    trail_notice.as_str(),
                    base_attrs.clone().color(trail_color.to_glyphon()),
                ),
            ],
            base_attrs,
            Shaping::Advanced,
            None,
        );
        self.bottom_file_buf
            .shape_until_scroll(&mut self.font_system, false);

        let lsp_btn_label = if lsp.running_server_count() > 0 {
            format!("LSP {}", lsp.running_server_count())
        } else {
            "LSP".to_string()
        };
        let lsp_btn_col = match lsp.status_for_language(editor.language) {
            LspStatusState::Ready(_) => theme.accent_green,
            LspStatusState::Starting(_) => theme.accent_yellow,
            LspStatusState::Failed(_) => theme.accent_red,
            LspStatusState::Disabled => theme.text_muted,
            LspStatusState::Unsupported | LspStatusState::Unavailable(_) => {
                if lsp.running_server_count() > 0 {
                    theme.accent_cyan
                } else {
                    theme.text_secondary
                }
            }
        };
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_lsp_buf,
            layout.btn_lsp,
            &lsp_btn_label,
            bold_attrs,
            lsp_btn_col,
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_open_buf,
            layout.btn_open,
            "Abrir",
            bold_attrs,
            theme.text_secondary,
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_save_buf,
            layout.btn_save,
            "Guardar",
            bold_attrs,
            if editor.modified {
                theme.accent_orange
            } else {
                theme.accent_green
            },
        );

        // 3. Tarjeta derecha: coordenadas + botones de paneles [Archivos] [Terminal] [↺]
        let (cursor_line, cursor_col) = editor.cursor_line_col();
        let sel_info = editor
            .selection_range()
            .map(|(a, b)| format!(" ({}s)", b - a))
            .unwrap_or_default();
        let controls_left_limit = if layout.btn_toggle_sidebar.w > 0.0 {
            layout.btn_toggle_sidebar.x - 10.0 * scale
        } else if layout.btn_toggle_terminal.w > 0.0 {
            layout.btn_toggle_terminal.x - 10.0 * scale
        } else {
            layout.bottom_controls.right() - 12.0 * scale
        };
        let coords_text_w = (controls_left_limit - (layout.bottom_controls.x + 12.0 * scale)).max(0.0);

        let wrap_tag = if editor.word_wrap { " · Wrap" } else { "" };
        let fmt_tag = if editor.format_on_save { " · Fmt" } else { "" };
        let pos_text = if coords_text_w >= 210.0 * scale {
            format!(
                "Ln {}, Col {}{}{} · UTF-8",
                cursor_line + 1,
                cursor_col + 1,
                sel_info,
                format!("{wrap_tag}{fmt_tag}")
            )
        } else {
            format!("Ln {}:{}{}", cursor_line + 1, cursor_col + 1, wrap_tag)
        };
        if coords_text_w >= 40.0 * scale {
            self.status_coords_buf
                .set_size(Some(coords_text_w), Some(layout.bottom_controls.h));
            self.status_coords_buf.set_text(
                &pos_text,
                &base_attrs.clone().color(theme.text_secondary.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.status_coords_buf
                .shape_until_scroll(&mut self.font_system, false);
        }

        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_side_buf,
            layout.btn_toggle_sidebar,
            "Archivos",
            bold_attrs,
            if editor.show_sidebar {
                theme.accent_yellow
            } else {
                theme.text_muted
            },
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_term_buf,
            layout.btn_toggle_terminal,
            "Terminal",
            bold_attrs,
            if editor.show_terminal {
                theme.accent_cyan
            } else {
                theme.text_muted
            },
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.btn_restart_buf,
            layout.btn_restart_term,
            "↺",
            bold_attrs,
            theme.accent_orange,
        );

        (file_text_w, coords_text_w)
    }

    fn shape_finder_overlay(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        finder: &FuzzyFinder,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;
        let modal = layout.finder_modal;
        let status_txt = if finder.scanning {
            format!("  [Escaneando {}...]", finder.total_entries())
        } else {
            format!("  [{}/{}]", finder.match_count(), finder.total_entries())
        };
        let q_disp = if finder.query.is_empty() {
            "Escribe para filtrar archivos..."
        } else {
            finder.query.as_str()
        };
        let q_col = if finder.query.is_empty() {
            theme.text_muted
        } else {
            theme.text_primary
        };

        self.finder_header_buf
            .set_size(Some(modal.w - 24.0 * scale), Some(38.0 * scale));
        self.finder_header_buf.set_rich_text(
            [
                (
                    "Abrir archivo › ",
                    bold_attrs.clone().color(theme.accent_primary.to_glyphon()),
                ),
                (q_disp, base_attrs.clone().color(q_col.to_glyphon())),
                (
                    "│",
                    base_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                ),
                (
                    status_txt.as_str(),
                    base_attrs.clone().color(theme.accent_cyan.to_glyphon()),
                ),
            ],
            base_attrs,
            Shaping::Advanced,
            None,
        );
        self.finder_header_buf
            .shape_until_scroll(&mut self.font_system, false);

        let row_h = (theme.ui_line_height * scale).round().max(1.0);
        let list_h = (modal.h - (FINDER_HEADER_H + 14.0) * scale).max(20.0);
        let max_items = ((list_h / row_h).floor() as usize).max(1);
        let matches = finder.visible_matches(max_items);
        let sel_offset = finder.visible_selected_offset(max_items);

        let mut list_owned: Vec<(String, Rgba8)> = Vec::with_capacity(matches.len() + 1);
        if matches.is_empty() {
            let empty_msg = if finder.scanning {
                "  Escaneando proyecto..."
            } else {
                "  Sin coincidencias en el workspace."
            };
            list_owned.push((empty_msg.into(), theme.text_muted));
        } else {
            for (idx, entry) in matches.iter().enumerate() {
                let is_sel = idx == sel_offset;
                let prefix = if is_sel { "▸ " } else { "  " };
                let col = if is_sel {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                list_owned.push((format!("{prefix}{}\n", entry.display), col));
            }
        }

        self.finder_list_buf
            .set_size(Some(modal.w - 24.0 * scale), Some(list_h));
        let list_rich: Vec<(&str, Attrs<'_>)> = list_owned
            .iter()
            .map(|(s, c)| (s.as_str(), base_attrs.clone().color(c.to_glyphon())))
            .collect();
        self.finder_list_buf
            .set_rich_text(list_rich, base_attrs, Shaping::Advanced, None);
        self.finder_list_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    fn shape_completion_overlay(
        &mut self,
        rect: Rect,
        layout: &EditorLayout,
        theme: &Theme,
        popup: &CompletionPopup,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;
        let visible = popup.visible_items(LSP_COMPLETION_MAX_ROWS);
        let mut spans: Vec<(String, Rgba8, bool)> = Vec::with_capacity(visible.len() * 4);

        for (idx, item) in visible {
            let is_sel = idx == popup.selected;
            let tag = completion_kind_tag(item.kind);
            let tag_col = match item.kind {
                Some(2 | 3 | 4) => theme.accent_cyan,
                Some(7 | 8 | 13 | 22 | 25) => theme.accent_yellow,
                Some(14) => theme.accent_magenta,
                Some(15) => theme.accent_green,
                Some(5 | 6 | 10 | 21) => theme.accent_orange,
                _ => theme.accent_primary,
            };
            spans.push((format!("[{tag}] "), tag_col, true));
            spans.push((
                item.label.clone(),
                if is_sel {
                    theme.text_primary
                } else {
                    theme.text_code
                },
                is_sel,
            ));
            if let Some(detail) = &item.detail {
                spans.push((format!("  {detail}"), theme.text_muted, false));
            }
            spans.push(("\n".into(), theme.text_code, false));
        }

        self.lsp_popup_buf.set_size(
            Some((rect.w - 20.0 * scale).max(60.0)),
            Some((rect.h - 12.0 * scale).max(20.0)),
        );
        let rich: Vec<(&str, Attrs<'_>)> = spans
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold {
                    bold_attrs.clone()
                } else {
                    base_attrs.clone()
                };
                (s.as_str(), a.color(c.to_glyphon()))
            })
            .collect();
        self.lsp_popup_buf
            .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
        self.lsp_popup_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    fn shape_global_search_overlay(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        gs: &GlobalSearch,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;
        let modal = layout.finder_modal;
        let status_txt = if gs.scanning {
            format!("  [Buscando... {}]", gs.matches.len())
        } else if gs.query.trim().is_empty() {
            "  [Enter abrir · Esc cerrar]".to_string()
        } else {
            let plus = if gs.truncated { "+" } else { "" };
            format!(
                "  [{}{plus} en {} arch.]",
                gs.matches.len(),
                gs.distinct_file_count()
            )
        };
        let q_disp = if gs.query.is_empty() {
            "Buscar texto en todo el proyecto..."
        } else {
            gs.query.as_str()
        };
        let q_col = if gs.query.is_empty() {
            theme.text_muted
        } else {
            theme.text_primary
        };

        self.finder_header_buf
            .set_size(Some(modal.w - 24.0 * scale), Some(38.0 * scale));
        self.finder_header_buf.set_rich_text(
            [
                (
                    "Proyecto › ",
                    bold_attrs.clone().color(theme.accent_cyan.to_glyphon()),
                ),
                (q_disp, base_attrs.clone().color(q_col.to_glyphon())),
                (
                    "│",
                    base_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                ),
                (
                    status_txt.as_str(),
                    base_attrs.clone().color(theme.accent_cyan.to_glyphon()),
                ),
            ],
            base_attrs,
            Shaping::Advanced,
            None,
        );
        self.finder_header_buf
            .shape_until_scroll(&mut self.font_system, false);

        let row_h = (theme.ui_line_height * scale).round().max(1.0);
        let list_h = (modal.h - (FINDER_HEADER_H + 14.0) * scale).max(20.0);
        let max_items = ((list_h / row_h).floor() as usize).max(1);
        let matches = gs.visible_matches(max_items);
        let sel_offset = gs.visible_selected_offset(max_items);

        let mut list_owned: Vec<(String, Rgba8, bool)> = Vec::with_capacity(matches.len() * 3 + 1);
        if matches.is_empty() {
            let empty_msg = if gs.query.trim().is_empty() {
                "  Escribe para buscar en todos los archivos del proyecto."
            } else if gs.scanning {
                "  Buscando coincidencias..."
            } else {
                "  Sin coincidencias en el proyecto."
            };
            list_owned.push((empty_msg.into(), theme.text_muted, false));
        } else {
            for (idx, m) in matches.iter().enumerate() {
                let is_sel = idx == sel_offset;
                let prefix = if is_sel { "▸ " } else { "  " };
                let loc = format!("{prefix}{}:{}  ", m.display_path, m.line + 1);
                let loc_col = if is_sel {
                    theme.accent_cyan
                } else {
                    theme.accent_yellow
                };
                let prev_col = if is_sel {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                list_owned.push((loc, loc_col, is_sel));
                list_owned.push((format!("{}\n", truncate_chars(&m.preview, 72)), prev_col, false));
            }
        }

        self.finder_list_buf
            .set_size(Some(modal.w - 24.0 * scale), Some(list_h));
        let list_rich: Vec<(&str, Attrs<'_>)> = list_owned
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold {
                    bold_attrs.clone()
                } else {
                    base_attrs.clone()
                };
                (s.as_str(), a.color(c.to_glyphon()))
            })
            .collect();
        self.finder_list_buf
            .set_rich_text(list_rich, base_attrs, Shaping::Advanced, None);
        self.finder_list_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    fn shape_code_actions_overlay(
        &mut self,
        rect: Rect,
        layout: &EditorLayout,
        theme: &Theme,
        popup: &CodeActionPopup,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;
        let mut spans: Vec<(String, Rgba8, bool)> = Vec::with_capacity(popup.actions.len() * 3 + 2);
        spans.push((
            "⚡ Acciones rápidas (Enter aplicar · Esc cerrar)\n".into(),
            theme.accent_yellow,
            true,
        ));
        for (idx, act) in popup.actions.iter().take(LSP_COMPLETION_MAX_ROWS).enumerate() {
            let is_sel = idx == popup.selected;
            let prefix = if is_sel { "▸ " } else { "  " };
            let badge = if act.is_preferred { "★ " } else { "" };
            spans.push((
                format!("{prefix}{badge}"),
                if is_sel {
                    theme.accent_yellow
                } else {
                    theme.text_muted
                },
                is_sel,
            ));
            spans.push((
                format!("{}\n", truncate_chars(&act.title, 62)),
                if is_sel {
                    theme.text_primary
                } else {
                    theme.text_code
                },
                is_sel,
            ));
        }

        self.lsp_popup_buf.set_size(
            Some((rect.w - 20.0 * scale).max(60.0)),
            Some((rect.h - 12.0 * scale).max(20.0)),
        );
        let rich: Vec<(&str, Attrs<'_>)> = spans
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold {
                    bold_attrs.clone()
                } else {
                    base_attrs.clone()
                };
                (s.as_str(), a.color(c.to_glyphon()))
            })
            .collect();
        self.lsp_popup_buf
            .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
        self.lsp_popup_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    fn shape_signature_overlay(
        &mut self,
        rect: Rect,
        layout: &EditorLayout,
        theme: &Theme,
        sig: &SignatureHelpPopup,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;
        let label = &sig.help.label;
        let mut spans: Vec<(String, Rgba8, bool)> = Vec::new();

        // Resaltar el parámetro activo dentro de la firma si está disponible
        if let Some(active_idx) = sig.help.active_param
            && let Some(active_param) = sig.help.params.get(active_idx)
            && !active_param.is_empty()
            && let Some(pos) = label.find(active_param.as_str())
        {
            if pos > 0 {
                spans.push((label[..pos].to_string(), theme.text_code, false));
            }
            spans.push((active_param.clone(), theme.accent_yellow, true));
            let after = pos + active_param.len();
            if after < label.len() {
                spans.push((label[after..].to_string(), theme.text_code, false));
            }
            spans.push(("\n".into(), theme.text_code, false));
        } else {
            spans.push((format!("{label}\n"), theme.accent_cyan, true));
        }

        if let Some(doc) = &sig.help.doc {
            spans.push((truncate_chars(doc, 76), theme.text_secondary, false));
        }

        self.lsp_popup_buf.set_size(
            Some((rect.w - 18.0 * scale).max(60.0)),
            Some((rect.h - 12.0 * scale).max(20.0)),
        );
        let rich: Vec<(&str, Attrs<'_>)> = spans
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold {
                    bold_attrs.clone()
                } else {
                    base_attrs.clone()
                };
                (s.as_str(), a.color(c.to_glyphon()))
            })
            .collect();
        self.lsp_popup_buf
            .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
        self.lsp_popup_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    fn shape_rename_overlay(
        &mut self,
        rect: Rect,
        layout: &EditorLayout,
        theme: &Theme,
        rename: &RenamePrompt,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;
        let spans: Vec<(String, Rgba8, bool)> = vec![
            (
                format!("Renombrar `{}`  (Enter aplicar · Esc cancelar)\n", rename.original),
                theme.accent_orange,
                true,
            ),
            ("› ".into(), theme.accent_cyan, true),
            (rename.input.clone(), theme.text_primary, false),
            ("│".into(), theme.accent_yellow, true),
        ];

        self.lsp_popup_buf.set_size(
            Some((rect.w - 18.0 * scale).max(60.0)),
            Some((rect.h - 12.0 * scale).max(20.0)),
        );
        let rich: Vec<(&str, Attrs<'_>)> = spans
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold {
                    bold_attrs.clone()
                } else {
                    base_attrs.clone()
                };
                (s.as_str(), a.color(c.to_glyphon()))
            })
            .collect();
        self.lsp_popup_buf
            .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
        self.lsp_popup_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    fn shape_hover_overlay(
        &mut self,
        rect: Rect,
        layout: &EditorLayout,
        theme: &Theme,
        hover: &HoverPopup,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) {
        let scale = layout.scale;
        let mut spans: Vec<(String, Rgba8, bool)> = Vec::with_capacity(hover.lines.len());
        for (i, line) in hover.lines.iter().take(12).enumerate() {
            if i == 0 {
                spans.push((format!("{line}\n"), theme.accent_cyan, true));
            } else {
                spans.push((format!("{line}\n"), theme.text_code, false));
            }
        }

        self.lsp_popup_buf.set_size(
            Some((rect.w - 20.0 * scale).max(60.0)),
            Some((rect.h - 14.0 * scale).max(20.0)),
        );
        let rich: Vec<(&str, Attrs<'_>)> = spans
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold {
                    bold_attrs.clone()
                } else {
                    base_attrs.clone()
                };
                (s.as_str(), a.color(c.to_glyphon()))
            })
            .collect();
        self.lsp_popup_buf
            .set_rich_text(rich, base_attrs, Shaping::Advanced, None);
        self.lsp_popup_buf
            .shape_until_scroll(&mut self.font_system, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_lsp_manager_overlay(
        &mut self,
        layout: &EditorLayout,
        theme: &Theme,
        editor: &EditorState,
        lsp: &LspManager,
        modal_state: &LspServerModal,
        base_attrs: &Attrs<'_>,
        bold_attrs: &Attrs<'_>,
    ) -> usize {
        let scale = layout.scale;
        let modal = layout.lsp_modal;
        let rows = lsp.server_rows(editor.language);
        let running = lsp.running_server_count();
        let detected = lsp.detected_server_count();
        let total = rows.len();

        let header_w = if layout.lsp_modal_btn_rescan.w > 0.0 {
            (layout.lsp_modal_btn_rescan.x - modal.x - 24.0 * scale).max(100.0)
        } else {
            (layout.lsp_modal_btn_close.x - modal.x - 24.0 * scale).max(100.0)
        };
        let stats_txt = format!("  ·  {running} activos  ·  {detected}/{total} detectados");
        self.lsp_modal_header_buf
            .set_size(Some(header_w), Some(34.0 * scale));
        self.lsp_modal_header_buf.set_rich_text(
            [
                (
                    "GESTOR DE SERVIDORES LSP",
                    bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                ),
                (
                    stats_txt.as_str(),
                    base_attrs.clone().color(theme.accent_cyan.to_glyphon()),
                ),
            ],
            base_attrs,
            Shaping::Advanced,
            None,
        );
        self.lsp_modal_header_buf
            .shape_until_scroll(&mut self.font_system, false);

        shape_pill_buf(
            &mut self.font_system,
            &mut self.lsp_modal_rescan_buf,
            layout.lsp_modal_btn_rescan,
            "Reescanear",
            bold_attrs,
            theme.accent_cyan,
        );
        shape_pill_buf(
            &mut self.font_system,
            &mut self.lsp_modal_close_buf,
            layout.lsp_modal_btn_close,
            "×",
            bold_attrs,
            theme.accent_orange,
        );

        let row_h = lsp_modal_row_height(scale);
        let max_rows = ((layout.lsp_modal_list.h / row_h).floor() as usize).max(1);
        let visible_count = rows.len().min(max_rows);
        let (_, _, _, _, small_m) = scaled_metrics(theme, scale);
        while self.lsp_modal_row_bufs.len() < visible_count {
            let mut b = Buffer::new(&mut self.font_system, small_m);
            b.set_wrap(Wrap::None);
            self.lsp_modal_row_bufs.push(b);
        }

        let row_text_w = (layout.lsp_modal_list.w - 20.0 * scale).max(80.0);
        for (i, row) in rows.iter().take(visible_count).enumerate() {
            let is_sel = i == modal_state.selected;
            let (dot, state_col) = match &row.state {
                LspServerRowState::Running => ("● ", theme.accent_green),
                LspServerRowState::Starting => ("◐ ", theme.accent_yellow),
                LspServerRowState::Available => ("○ ", theme.accent_cyan),
                LspServerRowState::Disabled => ("⊘ ", theme.text_muted),
                LspServerRowState::Failed(_) => ("✖ ", theme.accent_red),
                LspServerRowState::Missing => ("— ", theme.accent_orange),
            };
            let prefix = if is_sel { "▸ " } else { "  " };
            let lang_col = if is_sel {
                theme.text_primary
            } else {
                theme.text_code
            };
            let lang_cell = format!("{:<13}", row.kind.label());
            let state_cell = format!("{dot}{:<13}", row.state.label());
            let current_tag = if row.is_current_language { " ★" } else { "" };
            let pid_tag = row
                .pid
                .map(|p| format!("  PID {p}"))
                .unwrap_or_default();
            let cand_tag = if row.custom_command.is_some() {
                "  [custom]".to_string()
            } else if row.detected_count > 1 {
                format!("  [{}/{}]", row.selected_candidate + 1, row.detected_count)
            } else {
                String::new()
            };
            let diag_tag = if row.diagnostic_count > 0 {
                format!("  ({} diag)", row.diagnostic_count)
            } else {
                String::new()
            };
            let ext_tail = format!("  {}", row.kind.extensions_label());

            let buf = &mut self.lsp_modal_row_bufs[i];
            buf.set_size(Some(row_text_w), Some(row_h));
            buf.set_rich_text(
                [
                    (prefix, bold_attrs.clone().color(theme.accent_primary.to_glyphon())),
                    (
                        lang_cell.as_str(),
                        if is_sel { bold_attrs } else { base_attrs }
                            .clone()
                            .color(lang_col.to_glyphon()),
                    ),
                    (
                        state_cell.as_str(),
                        bold_attrs.clone().color(state_col.to_glyphon()),
                    ),
                    (
                        row.server_name.as_str(),
                        base_attrs.clone().color(theme.text_primary.to_glyphon()),
                    ),
                    (
                        current_tag,
                        bold_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                    ),
                    (
                        pid_tag.as_str(),
                        base_attrs.clone().color(theme.accent_green.to_glyphon()),
                    ),
                    (
                        cand_tag.as_str(),
                        base_attrs.clone().color(theme.accent_primary.to_glyphon()),
                    ),
                    (
                        diag_tag.as_str(),
                        base_attrs.clone().color(theme.accent_orange.to_glyphon()),
                    ),
                    (
                        ext_tail.as_str(),
                        base_attrs.clone().color(theme.text_muted.to_glyphon()),
                    ),
                ],
                base_attrs,
                Shaping::Advanced,
                None,
            );
            buf.shape_until_scroll(&mut self.font_system, false);
        }

        // Detalles del servidor seleccionado
        let selected_row = rows.get(modal_state.selected).or_else(|| rows.first());
        let mut detail_spans: Vec<(String, Rgba8, bool)> = Vec::new();
        if let Some(row) = selected_row {
            let line1 = if let Some(path) = &row.resolved_path {
                format!("Binario: {}", shorten_home(path))
            } else {
                format!(
                    "No detectado · Instala con: {}",
                    row.kind.install_command()
                )
            };
            let line1_col = if row.resolved_path.is_some() {
                theme.text_code
            } else {
                theme.accent_orange
            };
            detail_spans.push((format!("{}  ", row.kind.label()), theme.accent_cyan, true));
            detail_spans.push((format!("{line1}\n"), line1_col, false));

            let second_line = match &row.state {
                LspServerRowState::Failed(err) => {
                    (format!("Último error: {err}"), theme.accent_red)
                }
                _ => (
                    format!(
                        "Env override: {}  ·  Extensiones: {}",
                        row.kind.env_override_var(),
                        row.kind.extensions_label()
                    ),
                    theme.text_muted,
                ),
            };
            detail_spans.push((second_line.0, second_line.1, false));
        }

        self.lsp_modal_detail_buf
            .set_size(Some((modal.w - 28.0 * scale).max(80.0)), Some(46.0 * scale));
        let detail_rich: Vec<(&str, Attrs<'_>)> = detail_spans
            .iter()
            .map(|(s, c, is_bold)| {
                let a = if *is_bold { bold_attrs } else { base_attrs };
                (s.as_str(), a.clone().color(c.to_glyphon()))
            })
            .collect();
        self.lsp_modal_detail_buf
            .set_rich_text(detail_rich, base_attrs, Shaping::Advanced, None);
        self.lsp_modal_detail_buf
            .shape_until_scroll(&mut self.font_system, false);

        // Campo de comando personalizado
        let (cmd_prefix_col, cmd_text, cmd_text_col, cmd_caret) = if modal_state.editing_command {
            let txt = if modal_state.command_input.is_empty() {
                "(vacío = autodetección)"
            } else {
                modal_state.command_input.as_str()
            };
            let col = if modal_state.command_input.is_empty() {
                theme.text_muted
            } else {
                theme.text_primary
            };
            (theme.accent_cyan, txt.to_string(), col, "│")
        } else {
            let txt = selected_row
                .map(|r| format!("{}  [E para editar]", r.command_line))
                .unwrap_or_default();
            (theme.accent_primary, txt, theme.text_secondary, "")
        };
        self.lsp_modal_cmd_buf.set_size(
            Some((layout.lsp_modal_cmd_input.w - 20.0 * scale).max(60.0)),
            Some(layout.lsp_modal_cmd_input.h),
        );
        self.lsp_modal_cmd_buf.set_rich_text(
            [
                (
                    "Comando › ",
                    bold_attrs.clone().color(cmd_prefix_col.to_glyphon()),
                ),
                (
                    cmd_text.as_str(),
                    base_attrs.clone().color(cmd_text_col.to_glyphon()),
                ),
                (
                    cmd_caret,
                    bold_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                ),
            ],
            base_attrs,
            Shaping::Advanced,
            None,
        );
        self.lsp_modal_cmd_buf
            .shape_until_scroll(&mut self.font_system, false);

        // Etiquetas de los 5 botones de acción
        let (is_active, is_disabled, has_multi) = selected_row
            .map(|r| {
                (
                    r.state.is_active(),
                    matches!(r.state, LspServerRowState::Disabled),
                    r.detected_count > 1,
                )
            })
            .unwrap_or((false, false, false));
        let action_labels = [
            (
                if is_active { "Reiniciar [R]" } else { "Iniciar [↵]" },
                if is_active { theme.accent_cyan } else { theme.accent_green },
            ),
            (
                "Detener [S]",
                if is_active { theme.accent_orange } else { theme.text_muted },
            ),
            (
                if is_disabled { "Habilitar [D]" } else { "Deshab. [D]" },
                theme.accent_yellow,
            ),
            (
                if modal_state.editing_command {
                    "Aplicar [↵]"
                } else if has_multi {
                    "Cambiar [C]"
                } else {
                    "Comando [E]"
                },
                theme.accent_primary,
            ),
            ("Instalar [I]", theme.accent_magenta),
        ];
        for (i, (label, col)) in action_labels.iter().enumerate() {
            shape_pill_buf(
                &mut self.font_system,
                &mut self.lsp_modal_action_bufs[i],
                layout.lsp_modal_actions[i],
                label,
                bold_attrs,
                *col,
            );
        }

        // Pie del modal: mensaje de estado o atajos rápidos
        let (footer_txt, footer_col) = if let Some(msg) = &modal_state.status_message {
            (msg.as_str(), theme.accent_yellow)
        } else {
            (
                "↑↓ Seleccionar · Enter Iniciar/Reiniciar · S Detener · D Activar/Desactivar · E Comando · I Instalar · F5 Reescanear · Esc Cerrar",
                theme.text_muted,
            )
        };
        self.lsp_modal_footer_buf
            .set_size(Some((modal.w - 28.0 * scale).max(80.0)), Some(22.0 * scale));
        self.lsp_modal_footer_buf.set_text(
            footer_txt,
            &base_attrs.clone().color(footer_col.to_glyphon()),
            Shaping::Advanced,
            None,
        );
        self.lsp_modal_footer_buf
            .shape_until_scroll(&mut self.font_system, false);

        visible_count
    }
}

/// Color discreto por tipo de archivo para el icono del árbol lateral.
fn file_badge_color(path: &std::path::Path, theme: &Theme) -> Rgba8 {
    match Language::from_path(Some(path)) {
        Language::Rust => theme.accent_orange,
        Language::TypeScript | Language::Tsx => theme.accent_cyan,
        Language::JavaScript | Language::Jsx => theme.accent_yellow,
        Language::Php => theme.accent_magenta,
        Language::Python => theme.accent_primary,
        Language::Bash => theme.accent_green,
        Language::Json | Language::Toml => theme.accent_yellow,
        Language::Css => theme.accent_cyan,
        Language::Markdown => theme.accent_cyan,
        Language::PlainText => theme.text_muted,
    }
}

/// Acorta una cadena respetando límites de caracteres UTF-8.
fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = input.chars().take(keep).collect();
    out.push('…');
    out
}
