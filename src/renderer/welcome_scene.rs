//! Construcción de la escena GPU (rectángulos y tarjetas) para la pantalla de bienvenida.
//!
//! Dibuja las 4 tarjetas Bento centradas:
//! 1. Cabecera con título y botón opcional `[Volver al editor]`.
//! 2. Campo de ruta manual y fila de 4 acciones rápidas (`Abrir carpeta`, `Abrir archivo`,
//!    `Carpeta actual`, `Archivo nuevo`).
//! 3. Lista interactiva de proyectos detectados con selección, hover y scrollbar.
//! 4. Panel lateral de atajos de teclado.

use crate::app::welcome::{ProjectKind, WelcomeFocus, WelcomeState};
use crate::renderer::rects::RectRenderer;
use crate::terminal::banner::{ANVIL_PIXELS, anvil_pixel_rgba};
use crate::ui::layout::WELCOME_CARD_HEADER_H;
use crate::ui::{Rect, Theme, WelcomeLayout};

/// Rectángulo del marco que aloja el logotipo pixel art en la cabecera de bienvenida.
pub fn welcome_hero_logo_rect(layout: &WelcomeLayout) -> Rect {
    let scale = layout.scale;
    let box_size = (68.0 * scale).round().min((layout.hero_card.h - 14.0 * scale).max(36.0));
    Rect::new(
        layout.hero_card.x + (18.0 * scale).round(),
        layout.hero_card.y + ((layout.hero_card.h - box_size) * 0.5).round(),
        box_size,
        box_size,
    )
}

/// Altura física de cada fila de proyecto en la lista de bienvenida.
pub fn project_row_height(scale: f32) -> f32 {
    (44.0 * scale).round().max(30.0)
}

/// Número máximo de filas de proyectos visibles dentro de `layout.projects_list`.
pub fn welcome_visible_project_rows(layout: &WelcomeLayout) -> usize {
    let row_h = project_row_height(layout.scale);
    ((layout.projects_list.h / row_h).floor() as usize).max(1)
}

/// Rellena `rects` con todos los elementos visuales de la pantalla de bienvenida.
pub fn build_welcome_scene(
    rects: &mut RectRenderer,
    layout: &WelcomeLayout,
    theme: &Theme,
    hover_pos: (f32, f32),
    welcome: &WelcomeState,
) -> (u32, u32) {
    rects.clear();
    let scale = layout.scale;
    let bw = (1.0 * scale).max(1.0);
    let (hx, hy) = hover_pos;

    // Fondo unificado edge-to-edge (elimina el espacio negro exterior alrededor del inicio centrado)
    rects.push_rect(layout.window, theme.bg_surface, 0.0);

    // ─── 1. Cabecera / Hero ──────────────────────────────────────────────────
    rects.push_card(layout.hero_card, theme.bg_elevated, theme.border, bw, 0.0);
    rects.push_gradient_rect(
        Rect::new(
            layout.hero_card.x + bw,
            layout.hero_card.y + bw,
            (layout.hero_card.w - bw * 2.0).max(20.0),
            (2.4 * scale).max(2.0),
        ),
        theme.accent_orange,
        theme.accent_cyan,
        false,
        0.0,
    );

    // Emblema pixel art 12×12 de ForgeSH / Fragua renderizado directamente en GPU
    let logo_box = welcome_hero_logo_rect(layout);
    rects.push_card(
        logo_box,
        theme.bg_editor,
        theme.accent_orange.with_alpha(115),
        bw,
        0.0,
    );
    let px = ((logo_box.w - 8.0 * scale) / 12.0).floor().max(2.0);
    let art_w = px * 12.0;
    let art_x = logo_box.x + ((logo_box.w - art_w) * 0.5).round();
    let art_y = logo_box.y + ((logo_box.h - art_w) * 0.5).round();
    for (row_idx, row_str) in ANVIL_PIXELS.iter().enumerate() {
        for (col_idx, &ch) in row_str.as_bytes().iter().enumerate() {
            if let Some(color) = anvil_pixel_rgba(ch) {
                rects.push_rect(
                    Rect::new(
                        art_x + col_idx as f32 * px,
                        art_y + row_idx as f32 * px,
                        px,
                        px,
                    ),
                    color,
                    0.0,
                );
            }
        }
    }

    if layout.btn_back_editor.w > 0.0 {
        rects.push_pill(
            layout.btn_back_editor,
            true,
            theme.accent_cyan,
            layout.btn_back_editor.contains(hx, hy),
            theme,
            bw,
            0.0,
        );
    }

    // ─── 2. Tarjeta de Ruta Manual y Acciones Rápidas ────────────────────────
    rects.push_card(layout.actions_card, theme.bg_elevated, theme.border, bw, 0.0);

    let input_focused = welcome.focus == WelcomeFocus::PathInput;
    let input_hover = layout.path_input.contains(hx, hy);
    rects.push_card(
        layout.path_input,
        if input_focused {
            theme.bg_panel
        } else if input_hover {
            theme.bg_panel_hover
        } else {
            theme.bg_editor
        },
        if input_focused {
            theme.border_focus_editor
        } else if input_hover {
            theme.accent_primary.with_alpha(120)
        } else {
            theme.border
        },
        if input_focused {
            (1.4 * scale).max(1.2)
        } else {
            bw
        },
        0.0,
    );

    rects.push_pill(
        layout.btn_open_path,
        !welcome.path_input.trim().is_empty(),
        theme.accent_primary,
        layout.btn_open_path.contains(hx, hy),
        theme,
        bw,
        0.0,
    );

    for (rect, accent) in [
        (layout.btn_browse_dir, theme.accent_primary),
        (layout.btn_browse_file, theme.accent_cyan),
        (layout.btn_open_cwd, theme.accent_green),
        (layout.btn_new_file, theme.accent_yellow),
    ] {
        rects.push_pill(
            rect,
            false,
            accent,
            rect.contains(hx, hy),
            theme,
            bw,
            0.0,
        );
    }

    // ─── 3. Tarjeta de Proyectos Detectados ──────────────────────────────────
    rects.push_card(layout.projects_card, theme.bg_elevated, theme.border, bw, 0.0);
    let p_div_y = layout.projects_card.y + (WELCOME_CARD_HEADER_H * scale).round();
    rects.push_rect(
        Rect::new(
            layout.projects_card.x + 12.0 * scale,
            p_div_y,
            (layout.projects_card.w - 24.0 * scale).max(1.0),
            bw,
        ),
        theme.border_subtle,
        0.0,
    );

    let row_h = project_row_height(scale);
    let max_rows = welcome_visible_project_rows(layout);
    for (i, entry) in welcome
        .projects
        .iter()
        .skip(welcome.scroll)
        .take(max_rows)
        .enumerate()
    {
        let abs_idx = welcome.scroll + i;
        let ry = layout.projects_list.y + i as f32 * row_h;
        let row_rect = Rect::new(
            layout.projects_list.x,
            ry + 2.0 * scale,
            layout.projects_list.w,
            (row_h - 4.0 * scale).max(16.0),
        );
        let is_selected =
            welcome.focus == WelcomeFocus::ProjectList && abs_idx == welcome.selected;
        let is_hovered = row_rect.contains(hx, hy);

        let kind_accent = match entry.kind {
            ProjectKind::Rust => theme.accent_orange,
            ProjectKind::Node => theme.accent_green,
            ProjectKind::Php => theme.accent_magenta,
            ProjectKind::Python => theme.accent_yellow,
            ProjectKind::Go => theme.accent_cyan,
            ProjectKind::Cpp => theme.accent_purple,
            ProjectKind::Git => theme.accent_primary,
            ProjectKind::Folder => theme.text_muted,
        };

        if is_selected {
            rects.push_card(
                row_rect,
                theme.bg_panel,
                theme.accent_primary.with_alpha(130),
                bw,
                0.0,
            );
            rects.push_rect(
                Rect::new(
                    row_rect.x + 2.0 * scale,
                    row_rect.y + 5.0 * scale,
                    (3.0 * scale).max(2.0),
                    (row_rect.h - 10.0 * scale).max(6.0),
                ),
                kind_accent,
                0.0,
            );
        } else if is_hovered {
            rects.push_card(
                row_rect,
                theme.bg_panel_hover.with_alpha(180),
                theme.border,
                bw,
                0.0,
            );
        } else {
            rects.push_rect(
                Rect::new(
                    row_rect.x + 2.0 * scale,
                    row_rect.y + 8.0 * scale,
                    (2.0 * scale).max(1.5),
                    (row_rect.h - 16.0 * scale).max(4.0),
                ),
                kind_accent.with_alpha(130),
                0.0,
            );
        }
    }

    // Scrollbar de la lista de proyectos
    rects.push_rect(layout.projects_scrollbar, theme.border_subtle, 0.0);
    if welcome.projects.len() > max_rows {
        let total = welcome.projects.len() as f32;
        let thumb_ratio = (max_rows as f32 / total).clamp(0.10, 1.0);
        let thumb_h = (layout.projects_scrollbar.h * thumb_ratio).max(22.0 * scale);
        let max_scroll = welcome.projects.len().saturating_sub(max_rows).max(1) as f32;
        let scroll_ratio = (welcome.scroll as f32 / max_scroll).clamp(0.0, 1.0);
        let thumb_y = layout.projects_scrollbar.y
            + (layout.projects_scrollbar.h - thumb_h) * scroll_ratio;
        rects.push_gradient_rect(
            Rect::new(
                layout.projects_scrollbar.x,
                thumb_y,
                layout.projects_scrollbar.w,
                thumb_h,
            ),
            theme.accent_primary.with_alpha(200),
            theme.accent_cyan.with_alpha(200),
            true,
            0.0,
        );
    }

    // ─── 4. Panel Lateral de Atajos ──────────────────────────────────────────
    if let Some(s_card) = layout.shortcuts_card {
        rects.push_card(s_card, theme.bg_elevated, theme.border, bw, 0.0);
        let s_div_y = s_card.y + (WELCOME_CARD_HEADER_H * scale).round();
        rects.push_rect(
            Rect::new(
                s_card.x + 12.0 * scale,
                s_div_y,
                (s_card.w - 24.0 * scale).max(1.0),
                bw,
            ),
            theme.border_subtle,
            0.0,
        );
    }

    let end = rects.len() as u32;
    (end, end)
}
