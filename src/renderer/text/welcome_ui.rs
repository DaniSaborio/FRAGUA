//! Preparación de buffers de texto y [`TextArea`]s para la pantalla de bienvenida.
//!
//! Muestra:
//! - Cabecera limpia con título y subtítulo (más `[Volver al editor]` cuando aplica).
//! - Entrada interactiva de ruta con expansión de `~` y feedback de error/estado.
//! - 4 botones de acción rápida (`Abrir carpeta...`, `Abrir archivo...`, `Carpeta actual`, `Archivo nuevo`).
//! - Lista interactiva de proyectos detectados con badge de lenguaje y ruta.
//! - Guía lateral de atajos de teclado.

use glyphon::{Attrs, Buffer, Family, Resolution, Shaping, TextArea, Weight, Wrap};

use crate::app::welcome::{ProjectKind, WelcomeFocus, WelcomeState, shorten_home};
use crate::renderer::text::helpers::{centered_pill_area, rect_bounds, shape_pill_buf};
use crate::renderer::text::{TextLayer, scaled_metrics};
use crate::renderer::welcome_scene::{
    project_row_height, welcome_hero_logo_rect, welcome_visible_project_rows,
};
use crate::ui::layout::WELCOME_CARD_HEADER_H;
use crate::ui::{Rect, Theme, WelcomeLayout};

impl TextLayer {
    /// Prepara todos los textos visibles en la pantalla de bienvenida.
    pub fn prepare_welcome(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &WelcomeLayout,
        theme: &Theme,
        welcome: &WelcomeState,
    ) {
        self.viewport.update(
            queue,
            Resolution {
                width: layout.window.w as u32,
                height: layout.window.h as u32,
            },
        );

        let scale = layout.scale;
        let family = match &self.mono_family {
            Some(name) => Family::Name(name.as_str()),
            None => Family::Monospace,
        };
        let base_attrs = Attrs::new().family(family).weight(self.mono_weight);
        let bold_attrs = match &self.mono_bold_family {
            Some(name) => Attrs::new()
                .family(Family::Name(name.as_str()))
                .weight(self.mono_bold_weight),
            None => base_attrs.clone().weight(Weight::BOLD),
        };

        let ui_h = (theme.ui_line_height * scale).round();
        let sm_h = (theme.small_line_height * scale).round();

        // ─── 1. Cabecera / Hero ──────────────────────────────────────────────
        let logo_box = welcome_hero_logo_rect(layout);
        let hero_text_left_min = logo_box.right() + 14.0 * scale;
        let hero_text_right_max = if layout.btn_back_editor.w > 0.0 {
            layout.btn_back_editor.x - 14.0 * scale
        } else {
            layout.hero_card.right() - 18.0 * scale
        };
        let hero_text_w = (hero_text_right_max - hero_text_left_min).max(120.0);
        self.welcome_title_buf
            .set_size(Some(hero_text_w), Some(42.0 * scale));
        self.welcome_title_buf.set_rich_text(
            [
                ("Fragua", bold_attrs.clone().color(theme.text_primary.to_glyphon())),
                (
                    "  ·  Inicio",
                    base_attrs.clone().color(theme.accent_cyan.to_glyphon()),
                ),
            ],
            &base_attrs,
            Shaping::Advanced,
            None,
        );
        self.welcome_title_buf
            .shape_until_scroll(&mut self.font_system, false);

        self.welcome_subtitle_buf
            .set_size(Some(hero_text_w), Some(24.0 * scale));
        let subtitle_msg = welcome
            .status_message
            .as_deref()
            .unwrap_or("Abre una carpeta de proyecto, elige uno detectado o crea un archivo nuevo.");
        let subtitle_col = if welcome.status_message.is_some() {
            theme.accent_yellow
        } else {
            theme.text_secondary
        };
        self.welcome_subtitle_buf.set_text(
            subtitle_msg,
            &base_attrs.clone().color(subtitle_col.to_glyphon()),
            Shaping::Advanced,
            None,
        );
        self.welcome_subtitle_buf
            .shape_until_scroll(&mut self.font_system, false);

        shape_pill_buf(
            &mut self.font_system,
            &mut self.welcome_back_buf,
            layout.btn_back_editor,
            "Volver al editor",
            &bold_attrs,
            theme.accent_cyan,
        );

        // ─── 2. Entrada de Ruta + Acciones Rápidas ───────────────────────────
        let input_focused = welcome.focus == WelcomeFocus::PathInput;
        let path_display = if welcome.path_input.is_empty() {
            "Escribe o pega una ruta (ej. ~/Projects/mi-app) y pulsa Enter..."
        } else {
            welcome.path_input.as_str()
        };
        let path_col = if welcome.path_input.is_empty() {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let caret = if input_focused { "│" } else { "" };

        self.welcome_path_buf.set_size(
            Some((layout.path_input.w - 22.0 * scale).max(60.0)),
            Some(layout.path_input.h),
        );
        self.welcome_path_buf.set_rich_text(
            [
                (
                    "Ruta › ",
                    bold_attrs.clone().color(
                        if input_focused {
                            theme.accent_cyan
                        } else {
                            theme.accent_primary
                        }
                        .to_glyphon(),
                    ),
                ),
                (path_display, base_attrs.clone().color(path_col.to_glyphon())),
                (
                    caret,
                    base_attrs.clone().color(theme.accent_yellow.to_glyphon()),
                ),
            ],
            &base_attrs,
            Shaping::Advanced,
            None,
        );
        self.welcome_path_buf
            .shape_until_scroll(&mut self.font_system, false);

        shape_pill_buf(
            &mut self.font_system,
            &mut self.welcome_open_path_buf,
            layout.btn_open_path,
            "Abrir ruta",
            &bold_attrs,
            if welcome.path_input.trim().is_empty() {
                theme.text_secondary
            } else {
                theme.text_primary
            },
        );

        let actions = [
            (layout.btn_browse_dir, "Abrir carpeta...", theme.accent_primary),
            (layout.btn_browse_file, "Abrir archivo...", theme.accent_cyan),
            (layout.btn_open_cwd, "Carpeta actual", theme.accent_green),
            (layout.btn_new_file, "Archivo nuevo", theme.accent_yellow),
        ];
        for (i, (rect, label, col)) in actions.iter().enumerate() {
            shape_pill_buf(
                &mut self.font_system,
                &mut self.welcome_action_bufs[i],
                *rect,
                label,
                &bold_attrs,
                *col,
            );
        }

        // ─── 3. Lista de Proyectos Detectados ────────────────────────────────
        self.welcome_projects_header_buf.set_size(
            Some((layout.projects_card.w - 24.0 * scale).max(80.0)),
            Some(28.0 * scale),
        );
        let p_count = if welcome.scanning {
            "  (buscando...)".to_string()
        } else {
            format!("  ({})  ·  ↑↓ / Clic para abrir", welcome.projects.len())
        };
        self.welcome_projects_header_buf.set_rich_text(
            [
                (
                    "PROYECTOS DETECTADOS",
                    bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                ),
                (
                    p_count.as_str(),
                    base_attrs.clone().color(theme.text_muted.to_glyphon()),
                ),
            ],
            &base_attrs,
            Shaping::Advanced,
            None,
        );
        self.welcome_projects_header_buf
            .shape_until_scroll(&mut self.font_system, false);

        let max_rows = welcome_visible_project_rows(layout);
        let (_, _, _, ui_m, _) = scaled_metrics(theme, scale);
        while self.welcome_project_row_bufs.len() < max_rows {
            let mut b = Buffer::new(&mut self.font_system, ui_m);
            b.set_wrap(Wrap::None);
            self.welcome_project_row_bufs.push(b);
        }

        let visible_projects: Vec<_> = welcome
            .projects
            .iter()
            .skip(welcome.scroll)
            .take(max_rows)
            .collect();

        if visible_projects.is_empty() {
            self.welcome_projects_empty_buf.set_size(
                Some(layout.projects_list.w),
                Some(layout.projects_list.h),
            );
            let msg = if welcome.scanning {
                "Buscando proyectos locales..."
            } else {
                "No se detectaron proyectos. Usa la barra de ruta o 'Abrir carpeta...'."
            };
            self.welcome_projects_empty_buf.set_text(
                msg,
                &base_attrs.clone().color(theme.text_muted.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.welcome_projects_empty_buf
                .shape_until_scroll(&mut self.font_system, false);
        } else {
            let row_text_w = (layout.projects_list.w - 22.0 * scale).max(60.0);
            let row_h = project_row_height(scale);
            for (i, entry) in visible_projects.iter().enumerate() {
                let abs_idx = welcome.scroll + i;
                let is_sel =
                    welcome.focus == WelcomeFocus::ProjectList && abs_idx == welcome.selected;
                let kind_col = match entry.kind {
                    ProjectKind::Rust => theme.accent_orange,
                    ProjectKind::Node => theme.accent_green,
                    ProjectKind::Php => theme.accent_magenta,
                    ProjectKind::Python => theme.accent_yellow,
                    ProjectKind::Go => theme.accent_cyan,
                    ProjectKind::Cpp => theme.accent_purple,
                    ProjectKind::Git => theme.accent_primary,
                    ProjectKind::Folder => theme.text_muted,
                };
                let prefix = if is_sel { "▸ " } else { "  " };
                let cwd_tag = if entry.is_cwd { " (actual)" } else { "" };
                let badge = format!("  [{}]", entry.kind.label());
                let path_tail = format!("  {}", entry.display_path);

                let buf = &mut self.welcome_project_row_bufs[i];
                buf.set_size(Some(row_text_w), Some(row_h));
                buf.set_rich_text(
                    [
                        (
                            prefix,
                            bold_attrs.clone().color(theme.accent_primary.to_glyphon()),
                        ),
                        (
                            entry.name.as_str(),
                            bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                        ),
                        (
                            cwd_tag,
                            base_attrs.clone().color(theme.accent_green.to_glyphon()),
                        ),
                        (badge.as_str(), base_attrs.clone().color(kind_col.to_glyphon())),
                        (
                            path_tail.as_str(),
                            base_attrs.clone().color(theme.text_muted.to_glyphon()),
                        ),
                    ],
                    &base_attrs,
                    Shaping::Advanced,
                    None,
                );
                buf.shape_until_scroll(&mut self.font_system, false);
            }
        }

        // ─── 4. Panel Lateral de Atajos ──────────────────────────────────────
        if let Some(s_card) = layout.shortcuts_card {
            self.welcome_shortcuts_header_buf
                .set_size(Some(s_card.w - 24.0 * scale), Some(28.0 * scale));
            self.welcome_shortcuts_header_buf.set_text(
                "ATAJOS PRINCIPALES",
                &bold_attrs.clone().color(theme.text_primary.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.welcome_shortcuts_header_buf
                .shape_until_scroll(&mut self.font_system, false);

            let shortcut_lines = [
                ("Ctrl+P        ", theme.accent_cyan),
                ("Abrir archivo\n", theme.text_secondary),
                ("Ctrl+F        ", theme.accent_cyan),
                ("Buscar código\n", theme.text_secondary),
                ("Ctrl+S        ", theme.accent_cyan),
                ("Guardar cambios\n", theme.text_secondary),
                ("Ctrl+`        ", theme.accent_cyan),
                ("Editor / Terminal\n", theme.text_secondary),
                ("Ctrl+B        ", theme.accent_cyan),
                ("Panel archivos\n", theme.text_secondary),
                ("Ctrl+Shift+T  ", theme.accent_cyan),
                ("Panel terminal\n", theme.text_secondary),
                ("Ctrl+L        ", theme.accent_green),
                ("Gestor servidores LSP\n", theme.text_secondary),
                ("Ctrl+Shift+O  ", theme.accent_cyan),
                ("Volver a inicio\n", theme.text_secondary),
                ("Tab           ", theme.accent_yellow),
                ("Cambiar a ruta\n", theme.text_secondary),
                ("Ctrl+Q        ", theme.accent_orange),
                ("Salir\n", theme.text_secondary),
            ];
            self.welcome_shortcuts_buf.set_size(
                Some((s_card.w - 24.0 * scale).max(60.0)),
                Some((s_card.h - 80.0 * scale).max(40.0)),
            );
            let rich: Vec<(&str, Attrs<'_>)> = shortcut_lines
                .iter()
                .map(|(t, c)| (*t, base_attrs.clone().color(c.to_glyphon())))
                .collect();
            self.welcome_shortcuts_buf
                .set_rich_text(rich, &base_attrs, Shaping::Advanced, None);
            self.welcome_shortcuts_buf
                .shape_until_scroll(&mut self.font_system, false);

            let footer_txt = format!("CWD: {}\nWGPU · 0 B caché en disco", shorten_home(&welcome.cwd));
            self.welcome_footer_buf.set_size(
                Some((s_card.w - 24.0 * scale).max(60.0)),
                Some(46.0 * scale),
            );
            self.welcome_footer_buf.set_text(
                &footer_txt,
                &base_attrs.clone().color(theme.text_muted.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.welcome_footer_buf
                .shape_until_scroll(&mut self.font_system, false);
        }

        // ─── 5. Ensamblar TextAreas ──────────────────────────────────────────
        let mut base_areas: Vec<TextArea<'_>> = Vec::with_capacity(28);

        // Centrar horizontalmente el título y subtítulo dentro de la cabecera Hero sin solapar el logo
        let title_w = self
            .welcome_title_buf
            .layout_runs()
            .next()
            .map(|r| r.line_w)
            .unwrap_or(0.0);
        let subtitle_w = self
            .welcome_subtitle_buf
            .layout_runs()
            .next()
            .map(|r| r.line_w)
            .unwrap_or(0.0);
        let title_left = (layout.hero_card.x + (layout.hero_card.w - title_w) * 0.5)
            .clamp(hero_text_left_min, (hero_text_right_max - title_w).max(hero_text_left_min));
        let subtitle_left = (layout.hero_card.x + (layout.hero_card.w - subtitle_w) * 0.5)
            .clamp(
                hero_text_left_min,
                (hero_text_right_max - subtitle_w).max(hero_text_left_min),
            );

        base_areas.push(TextArea {
            buffer: &self.welcome_title_buf,
            left: title_left,
            top: layout.hero_card.y + 15.0 * scale,
            scale: 1.0,
            bounds: rect_bounds(Rect::new(
                hero_text_left_min,
                layout.hero_card.y,
                hero_text_w,
                layout.hero_card.h,
            )),
            default_color: theme.text_primary.to_glyphon(),
            custom_glyphs: &[],
        });
        base_areas.push(TextArea {
            buffer: &self.welcome_subtitle_buf,
            left: subtitle_left,
            top: layout.hero_card.y + 55.0 * scale,
            scale: 1.0,
            bounds: rect_bounds(Rect::new(
                hero_text_left_min,
                layout.hero_card.y,
                hero_text_w,
                layout.hero_card.h,
            )),
            default_color: theme.text_secondary.to_glyphon(),
            custom_glyphs: &[],
        });

        if let Some(area) = centered_pill_area(
            &self.welcome_back_buf,
            layout.btn_back_editor,
            sm_h,
            scale,
            theme.accent_cyan,
        ) {
            base_areas.push(area);
        }

        // Ruta y botones
        let path_y = layout.path_input.y + ((layout.path_input.h - ui_h) * 0.5).max(0.0);
        base_areas.push(TextArea {
            buffer: &self.welcome_path_buf,
            left: layout.path_input.x + 12.0 * scale,
            top: path_y,
            scale: 1.0,
            bounds: rect_bounds(layout.path_input),
            default_color: theme.text_primary.to_glyphon(),
            custom_glyphs: &[],
        });
        if let Some(area) = centered_pill_area(
            &self.welcome_open_path_buf,
            layout.btn_open_path,
            sm_h,
            scale,
            theme.text_primary,
        ) {
            base_areas.push(area);
        }

        for (i, (rect, _, col)) in actions.iter().enumerate() {
            if let Some(area) =
                centered_pill_area(&self.welcome_action_bufs[i], *rect, sm_h, scale, *col)
            {
                base_areas.push(area);
            }
        }

        // Proyectos detectados
        let card_head_h = (WELCOME_CARD_HEADER_H * scale).round();
        let card_head_y = ((card_head_h - sm_h) * 0.5).max(4.0 * scale);
        base_areas.push(TextArea {
            buffer: &self.welcome_projects_header_buf,
            left: layout.projects_card.x + 14.0 * scale,
            top: layout.projects_card.y + card_head_y,
            scale: 1.0,
            bounds: rect_bounds(layout.projects_card),
            default_color: theme.text_primary.to_glyphon(),
            custom_glyphs: &[],
        });

        if visible_projects.is_empty() {
            base_areas.push(TextArea {
                buffer: &self.welcome_projects_empty_buf,
                left: layout.projects_list.x + 6.0 * scale,
                top: layout.projects_list.y + 10.0 * scale,
                scale: 1.0,
                bounds: rect_bounds(layout.projects_list),
                default_color: theme.text_muted.to_glyphon(),
                custom_glyphs: &[],
            });
        } else {
            let row_h = project_row_height(scale);
            for i in 0..visible_projects.len() {
                let ry = layout.projects_list.y + i as f32 * row_h;
                let row_rect = Rect::new(layout.projects_list.x, ry, layout.projects_list.w, row_h);
                let text_y = ry + ((row_h - ui_h) * 0.5).max(0.0);
                base_areas.push(TextArea {
                    buffer: &self.welcome_project_row_bufs[i],
                    left: layout.projects_list.x + 10.0 * scale,
                    top: text_y,
                    scale: 1.0,
                    bounds: rect_bounds(row_rect),
                    default_color: theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        }

        // Panel de atajos
        if let Some(s_card) = layout.shortcuts_card {
            base_areas.push(TextArea {
                buffer: &self.welcome_shortcuts_header_buf,
                left: s_card.x + 14.0 * scale,
                top: s_card.y + card_head_y,
                scale: 1.0,
                bounds: rect_bounds(s_card),
                default_color: theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });
            let s_body_top = s_card.y + card_head_h + 10.0 * scale;
            base_areas.push(TextArea {
                buffer: &self.welcome_shortcuts_buf,
                left: s_card.x + 14.0 * scale,
                top: s_body_top,
                scale: 1.0,
                bounds: rect_bounds(Rect::new(
                    s_card.x + 10.0 * scale,
                    s_body_top - 4.0 * scale,
                    s_card.w - 20.0 * scale,
                    (s_card.bottom() - s_body_top - 52.0 * scale).max(20.0),
                )),
                default_color: theme.text_secondary.to_glyphon(),
                custom_glyphs: &[],
            });
            base_areas.push(TextArea {
                buffer: &self.welcome_footer_buf,
                left: s_card.x + 14.0 * scale,
                top: s_card.bottom() - 48.0 * scale,
                scale: 1.0,
                bounds: rect_bounds(s_card),
                default_color: theme.text_muted.to_glyphon(),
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

        // Limpiar capa de overlay en bienvenida.
        let _ = self.overlay_renderer.prepare(
            device,
            queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            Vec::new(),
            &mut self.swash_cache,
        );
    }
}
