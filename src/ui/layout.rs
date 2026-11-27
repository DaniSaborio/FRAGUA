//! Motor de layout responsivo para las dos pantallas de la aplicación.
//!
//! - [`EditorLayout`]: Distribución principal del editor:
//!   - **Barra superior**: exclusivamente el buscador de código (`Ctrl+F`) con botones `↑`, `↓` y `×`.
//!   - **Cuerpo central**: explorador de archivos (izquierda), editor de código (centro)
//!     y terminal PTY + comandos rápidos (derecha).
//!   - **Barra inferior**: concentra toda la información de estado y botones de acción
//!     (`[Inicio]`, foco, archivo actual, `[Abrir]`, `[Guardar]`, coordenadas,
//!     `[Archivos]`, `[Terminal]` y `[↺]`).
//! - [`WelcomeLayout`]: Distribución centrada de la pantalla de bienvenida para abrir
//!   proyectos, escribir rutas o explorar carpetas detectadas.

use crate::ui::color::Rect;
use crate::ui::theme::Theme;

/// Altura lógica de la cabecera del explorador de archivos lateral.
pub const SIDEBAR_HEADER_H: f32 = 38.0;
/// Altura lógica de la cabecera del panel de terminal integrada.
pub const TERM_HEADER_H: f32 = 38.0;
/// Altura lógica de la cabecera del modal `Ctrl+P`.
pub const FINDER_HEADER_H: f32 = 50.0;
/// Altura lógica de la cabecera del modal Gestor LSP (`Ctrl+L`).
pub const LSP_MODAL_HEADER_H: f32 = 50.0;
/// Altura lógica de la cabecera de tarjetas en la pantalla de bienvenida.
pub const WELCOME_CARD_HEADER_H: f32 = 44.0;

/// Geometría completa de la vista del editor en píxeles físicos.
#[derive(Debug, Clone, Copy)]
pub struct EditorLayout {
    pub window: Rect,
    pub scale: f32,

    // ── Barra superior: únicamente el buscador de código (Ctrl+F) ───────────
    pub search_bar: Rect,
    pub btn_search_prev: Rect,
    pub btn_search_next: Rect,
    pub btn_search_clear: Rect,

    // ── Panel izquierdo: Explorador en árbol + Resumen ──────────────────────
    pub sidebar_files: Option<Rect>,
    pub sidebar_scrollbar: Rect,
    pub btn_tree_collapse: Rect,
    pub sidebar_stats: Option<Rect>,

    // ── Área central: Editor de código + Banner de consejos de error ────────
    pub editor_card: Rect,
    pub gutter: Rect,
    pub code_area: Rect,
    pub scrollbar: Rect,
    pub error_banner: Option<Rect>,
    pub btn_diag_prev: Rect,
    pub btn_diag_next: Rect,

    // ── Panel derecho: Terminal integrada + Comandos rápidos ────────────────
    pub terminal_card: Option<Rect>,
    pub terminal_area: Rect,
    pub terminal_scrollbar: Rect,
    pub btn_clear_term: Rect,
    pub quick_cmds_card: Option<Rect>,
    pub quick_cmd_buttons: [Rect; 4],

    // ── Barra inferior: Información y controles del editor ──────────────────
    /// Tarjeta izquierda: botón `[Inicio]` + indicador clicable de foco (`Editor` / `Terminal`).
    pub bottom_nav: Rect,
    pub btn_home: Rect,
    pub status_focus: Rect,
    /// Tarjeta central: archivo activo, estado, ruta/aviso y botones `[LSP]` / `[Abrir]` / `[Guardar]`.
    pub bottom_file: Rect,
    pub btn_lsp: Rect,
    pub btn_open: Rect,
    pub btn_save: Rect,
    /// Tarjeta derecha: coordenadas `Ln/Col` + controles `[Archivos]`, `[Terminal]`, `[↺]`.
    pub bottom_controls: Rect,
    pub btn_toggle_sidebar: Rect,
    pub btn_toggle_terminal: Rect,
    pub btn_restart_term: Rect,

    // ── Overlays flotantes ──────────────────────────────────────────────────
    pub finder_modal: Rect,
    pub lsp_modal: Rect,
    pub lsp_modal_btn_rescan: Rect,
    pub lsp_modal_btn_close: Rect,
    pub lsp_modal_list: Rect,
    pub lsp_modal_cmd_input: Rect,
    pub lsp_modal_actions: [Rect; 5],
}

/// Geometría completa de la pantalla de bienvenida en píxeles físicos.
#[derive(Debug, Clone, Copy)]
pub struct WelcomeLayout {
    pub window: Rect,
    pub scale: f32,

    /// Tarjeta superior con título y botón opcional `[Volver al editor]`.
    pub hero_card: Rect,
    pub btn_back_editor: Rect,

    /// Tarjeta de entrada de ruta y acciones rápidas de apertura.
    pub actions_card: Rect,
    pub path_input: Rect,
    pub btn_open_path: Rect,
    pub btn_browse_dir: Rect,
    pub btn_browse_file: Rect,
    pub btn_open_cwd: Rect,
    pub btn_new_file: Rect,

    /// Lista de proyectos y carpetas detectadas automáticamente.
    pub projects_card: Rect,
    pub projects_list: Rect,
    pub projects_scrollbar: Rect,

    /// Panel lateral con atajos principales e información del entorno.
    pub shortcuts_card: Option<Rect>,
}

/// Calcula [`EditorLayout`] a partir del tamaño físico de la ventana y paneles activos.
#[allow(clippy::too_many_arguments)]
pub fn compute_editor_layout(
    theme: &Theme,
    width: f32,
    height: f32,
    scale: f32,
    show_sidebar: bool,
    show_terminal: bool,
    total_lines: usize,
    char_width: f32,
    has_diagnostics: bool,
) -> EditorLayout {
    let pad = (theme.outer_padding * scale).round();
    let gap = (theme.bento_gap * scale).round();
    let top_h = (theme.top_bar_height * scale).round();
    let bot_h = (theme.bottom_bar_height * scale).round();

    let inner_w = (width - pad * 2.0).max(200.0);
    let inner_h = (height - pad * 2.0).max(180.0);

    // Garantizar siempre espacio mínimo legible para el área central de código.
    let min_center_w = (300.0 * scale).min(inner_w * 0.40);
    let desired_term_w = (inner_w * 0.39).clamp(390.0 * scale, 720.0 * scale).round();
    let desired_side_w = (theme.sidebar_width * scale).min(inner_w * 0.20).round();

    let terminal_enabled = show_terminal && inner_w >= (min_center_w + 260.0 * scale + gap);
    let actual_term_w = if terminal_enabled {
        desired_term_w.min((inner_w - min_center_w - gap).max(240.0 * scale))
    } else {
        0.0
    };

    let remaining_after_term = if terminal_enabled {
        inner_w - actual_term_w - gap
    } else {
        inner_w
    };

    let sidebar_enabled =
        show_sidebar && remaining_after_term >= (min_center_w + 170.0 * scale + gap);
    let actual_side_w = if sidebar_enabled {
        desired_side_w.min((remaining_after_term - min_center_w - gap).max(160.0 * scale))
    } else {
        0.0
    };

    // ─── 1. BARRA SUPERIOR: exclusivamente buscador Ctrl+F ──────────────────
    let search_bar = Rect::new(pad, pad, inner_w, top_h);
    let pill_h = (30.0 * scale).round();
    let pill_gap = (6.0 * scale).round();
    let search_pill_y = search_bar.y + ((top_h - pill_h) * 0.5).round();
    let search_btn_w = (34.0 * scale).round();

    let (btn_search_prev, btn_search_next, btn_search_clear) = if search_bar.w >= 260.0 * scale {
        let clr_r = Rect::new(
            search_bar.right() - 10.0 * scale - search_btn_w,
            search_pill_y,
            search_btn_w,
            pill_h,
        );
        let next_r = Rect::new(
            clr_r.x - pill_gap - search_btn_w,
            search_pill_y,
            search_btn_w,
            pill_h,
        );
        let prev_r = Rect::new(
            next_r.x - pill_gap - search_btn_w,
            search_pill_y,
            search_btn_w,
            pill_h,
        );
        (prev_r, next_r, clr_r)
    } else {
        (Rect::default(), Rect::default(), Rect::default())
    };

    // ─── 2. BARRA INFERIOR: toda la información y botones de control ────────
    let bot_y = (pad + inner_h - bot_h).max(search_bar.bottom() + gap + 60.0);
    let bot_pill_y = bot_y + ((bot_h - pill_h) * 0.5).round();

    // Tarjeta izquierda: [Inicio] + indicador clicable de foco
    let nav_w = if sidebar_enabled {
        actual_side_w.max(256.0 * scale).min(inner_w * 0.28)
    } else {
        (264.0 * scale).min(inner_w * 0.27).round()
    };

    // Tarjeta derecha: coordenadas + [Archivos] [Terminal] [↺]
    let controls_w = if terminal_enabled {
        actual_term_w.max(416.0 * scale).min(inner_w * 0.46)
    } else {
        (432.0 * scale).min(inner_w * 0.46).round()
    };

    let file_w = (inner_w - nav_w - controls_w - gap * 2.0).max(160.0 * scale);

    let bottom_nav = Rect::new(pad, bot_y, nav_w, bot_h);
    let bottom_file = Rect::new(bottom_nav.right() + gap, bot_y, file_w, bot_h);
    let bottom_controls = Rect::new(bottom_file.right() + gap, bot_y, controls_w, bot_h);

    // Sub-elementos dentro de `bottom_nav`: botón [Inicio] + área clicable de foco
    let home_w = (72.0 * scale).round();
    let btn_home = if bottom_nav.w >= 170.0 * scale {
        Rect::new(bottom_nav.x + 8.0 * scale, bot_pill_y, home_w, pill_h)
    } else {
        Rect::default()
    };
    let status_focus = if btn_home.w > 0.0 {
        Rect::new(
            btn_home.right() + 6.0 * scale,
            bottom_nav.y,
            (bottom_nav.right() - (btn_home.right() + 6.0 * scale)).max(20.0),
            bot_h,
        )
    } else {
        bottom_nav
    };

    // Botones [LSP] [Abrir] [Guardar] dentro de `bottom_file`
    let save_w = (84.0 * scale).round();
    let open_w = (72.0 * scale).round();
    let lsp_w = (72.0 * scale).round();
    let (btn_lsp, btn_open, btn_save) = if bottom_file.w >= 260.0 * scale {
        let save_r = Rect::new(
            bottom_file.right() - 10.0 * scale - save_w,
            bot_pill_y,
            save_w,
            pill_h,
        );
        let open_r = Rect::new(save_r.x - pill_gap - open_w, bot_pill_y, open_w, pill_h);
        let lsp_r = if bottom_file.w >= 340.0 * scale {
            Rect::new(open_r.x - pill_gap - lsp_w, bot_pill_y, lsp_w, pill_h)
        } else {
            Rect::default()
        };
        (lsp_r, open_r, save_r)
    } else {
        (Rect::default(), Rect::default(), Rect::default())
    };

    // Botones [Archivos] [Terminal] [↺] movidos desde la parte superior hacia `bottom_controls`
    let restart_w = (34.0 * scale).round();
    let term_pill_w = (90.0 * scale).round();
    let side_pill_w = (90.0 * scale).round();

    let btn_restart_term = if bottom_controls.w >= 140.0 * scale {
        Rect::new(
            bottom_controls.right() - 10.0 * scale - restart_w,
            bot_pill_y,
            restart_w,
            pill_h,
        )
    } else {
        Rect::default()
    };
    let btn_toggle_terminal = if btn_restart_term.w > 0.0
        && btn_restart_term.x - pill_gap - term_pill_w >= bottom_controls.x + 12.0 * scale
    {
        Rect::new(
            btn_restart_term.x - pill_gap - term_pill_w,
            bot_pill_y,
            term_pill_w,
            pill_h,
        )
    } else {
        Rect::default()
    };
    let btn_toggle_sidebar = if btn_toggle_terminal.w > 0.0
        && btn_toggle_terminal.x - pill_gap - side_pill_w >= bottom_controls.x + 80.0 * scale
    {
        Rect::new(
            btn_toggle_terminal.x - pill_gap - side_pill_w,
            bot_pill_y,
            side_pill_w,
            pill_h,
        )
    } else {
        Rect::default()
    };

    // ─── 3. CUERPO CENTRAL (Explorador + Editor + Terminal) ─────────────────
    let body_y = search_bar.bottom() + gap;
    let body_h = (bot_y - gap - body_y).max(80.0);

    // Panel izquierdo: Explorador en árbol + Resumen
    let (sidebar_files, sidebar_scrollbar, btn_tree_collapse, sidebar_stats, editor_x) =
        if sidebar_enabled {
            let stats_h = (224.0 * scale).round().min(body_h * 0.44);
            let files_h = (body_h - stats_h - gap).max(40.0);
            let files_rect = Rect::new(pad, body_y, actual_side_w, files_h);
            let stats_rect = Rect::new(pad, files_rect.bottom() + gap, actual_side_w, stats_h);

            let sb_w = (6.0 * scale).round();
            let side_header_h = (SIDEBAR_HEADER_H * scale).round();
            let side_sb = Rect::new(
                files_rect.right() - sb_w - (5.0 * scale).round(),
                files_rect.y + side_header_h + (6.0 * scale).round(),
                sb_w,
                (files_rect.h - side_header_h - 12.0 * scale).max(20.0),
            );
            let toggle_w = (26.0 * scale).round();
            let toggle_h = (22.0 * scale).round();
            let tree_btn = if files_rect.w >= 140.0 * scale {
                Rect::new(
                    files_rect.right() - toggle_w - (8.0 * scale).round(),
                    files_rect.y + ((side_header_h - toggle_h) * 0.5).round(),
                    toggle_w,
                    toggle_h,
                )
            } else {
                Rect::default()
            };

            (
                Some(files_rect),
                side_sb,
                tree_btn,
                Some(stats_rect),
                files_rect.right() + gap,
            )
        } else {
            (None, Rect::default(), Rect::default(), None, pad)
        };

    // Panel derecho: Terminal PTY + Comandos rápidos 2x2
    let (
        terminal_card,
        terminal_area,
        terminal_scrollbar,
        btn_clear_term,
        quick_cmds_card,
        quick_cmd_buttons,
        editor_right,
    ) = if terminal_enabled {
        let term_x = pad + inner_w - actual_term_w;
        let quick_h = (104.0 * scale).round().min(body_h * 0.24);
        let show_quick = body_h >= 240.0 * scale;
        let term_h = if show_quick {
            (body_h - quick_h - gap).max(80.0)
        } else {
            body_h
        };

        let t_card = Rect::new(term_x, body_y, actual_term_w, term_h);
        let t_header_h = (TERM_HEADER_H * scale).round();
        let t_pad_x = (10.0 * scale).round();
        let t_pad_y = (6.0 * scale).round();
        let t_sb_w = (6.0 * scale).round();

        let t_sb = Rect::new(
            t_card.right() - t_sb_w - (6.0 * scale).round(),
            t_card.y + t_header_h + (6.0 * scale).round(),
            t_sb_w,
            (t_card.h - t_header_h - 14.0 * scale).max(20.0),
        );
        let t_area = Rect::new(
            t_card.x + t_pad_x,
            t_card.y + t_header_h + t_pad_y,
            (t_sb.x - (t_card.x + t_pad_x) - 6.0 * scale).max(60.0),
            (t_card.h - t_header_h - t_pad_y * 2.0).max(24.0),
        );
        let clr_w = (76.0 * scale).round();
        let clr_h = (24.0 * scale).round();
        let clr_btn = Rect::new(
            t_card.right() - clr_w - 10.0 * scale,
            t_card.y + ((t_header_h - clr_h) * 0.5).round(),
            clr_w,
            clr_h,
        );

        let (quick_opt, quick_btns) = if show_quick {
            let q_card = Rect::new(term_x, t_card.bottom() + gap, actual_term_w, quick_h);
            let q_pad = (8.0 * scale).round();
            let q_head = (28.0 * scale).round();
            let q_gap = (5.0 * scale).round();
            let grid_y = q_card.y + q_head;
            let grid_h = (q_card.h - q_head - q_pad).max(24.0);
            let cell_w = ((q_card.w - q_pad * 2.0 - q_gap) * 0.5).max(30.0);
            let cell_h = ((grid_h - q_gap) * 0.5).max(20.0);
            let btns = [
                Rect::new(q_card.x + q_pad, grid_y, cell_w, cell_h),
                Rect::new(q_card.x + q_pad + cell_w + q_gap, grid_y, cell_w, cell_h),
                Rect::new(q_card.x + q_pad, grid_y + cell_h + q_gap, cell_w, cell_h),
                Rect::new(
                    q_card.x + q_pad + cell_w + q_gap,
                    grid_y + cell_h + q_gap,
                    cell_w,
                    cell_h,
                ),
            ];
            (Some(q_card), btns)
        } else {
            (None, [Rect::default(); 4])
        };

        (
            Some(t_card),
            t_area,
            t_sb,
            clr_btn,
            quick_opt,
            quick_btns,
            term_x - gap,
        )
    } else {
        (
            None,
            Rect::default(),
            Rect::default(),
            Rect::default(),
            None,
            [Rect::default(); 4],
            pad + inner_w,
        )
    };

    // Centro: Editor de código (+ banner contextual de consejos de error si hay diagnósticos)
    let editor_w = (editor_right - editor_x).max(160.0);
    let editor_card = Rect::new(editor_x, body_y, editor_w, body_h);

    let banner_h = (42.0 * scale).round();
    let (error_banner, btn_diag_prev, btn_diag_next, code_region_h) =
        if has_diagnostics && editor_card.h >= 120.0 * scale {
            let banner = Rect::new(
                editor_card.x + (6.0 * scale).round(),
                editor_card.bottom() - banner_h - (6.0 * scale).round(),
                (editor_card.w - 12.0 * scale).max(60.0),
                banner_h,
            );
            let d_btn_w = (28.0 * scale).round();
            let d_btn_h = (24.0 * scale).round();
            let d_btn_y = banner.y + ((banner.h - d_btn_h) * 0.5).round();
            let d_gap = (5.0 * scale).round();
            let (prev_r, next_r) = if banner.w >= 180.0 * scale {
                let next_r = Rect::new(
                    banner.right() - (8.0 * scale).round() - d_btn_w,
                    d_btn_y,
                    d_btn_w,
                    d_btn_h,
                );
                let prev_r = Rect::new(next_r.x - d_gap - d_btn_w, d_btn_y, d_btn_w, d_btn_h);
                (prev_r, next_r)
            } else {
                (Rect::default(), Rect::default())
            };
            (
                Some(banner),
                prev_r,
                next_r,
                (banner.y - editor_card.y - (4.0 * scale).round()).max(40.0),
            )
        } else {
            (None, Rect::default(), Rect::default(), editor_card.h)
        };

    let digits = total_lines.max(1).to_string().len().max(3);
    let gutter_pad_x = (12.0 * scale).round();
    let gutter_w = ((digits as f32) * char_width + gutter_pad_x * 2.0).round();
    let scrollbar_w = (6.0 * scale).round();
    let code_pad_top = (12.0 * scale).round();
    let code_pad_left = (12.0 * scale).round();

    let gutter = Rect::new(
        editor_card.x + (2.0 * scale).round(),
        editor_card.y + (6.0 * scale).round(),
        gutter_w,
        (code_region_h - 12.0 * scale).max(20.0),
    );
    let scrollbar = Rect::new(
        editor_card.right() - scrollbar_w - (6.0 * scale).round(),
        editor_card.y + (10.0 * scale).round(),
        scrollbar_w,
        (code_region_h - 20.0 * scale).max(20.0),
    );
    let code_area = Rect::new(
        gutter.right() + code_pad_left,
        editor_card.y + code_pad_top,
        (scrollbar.x - gutter.right() - code_pad_left - 8.0 * scale).max(40.0),
        (code_region_h - code_pad_top - 10.0 * scale).max(20.0),
    );

    // Modal flotante Ctrl+P
    let modal_w = (740.0 * scale).min(width - 40.0 * scale).max(320.0);
    let modal_h = (490.0 * scale).min(height - 64.0 * scale).max(220.0);
    let finder_modal = Rect::new(
        ((width - modal_w) * 0.5).round(),
        ((height - modal_h) * 0.34).round().max(pad + top_h),
        modal_w,
        modal_h,
    );

    // Modal flotante Gestor de Servidores LSP (Ctrl+L o botón [LSP])
    let lsp_w = (920.0 * scale).min(width - 32.0 * scale).max(380.0).round();
    let lsp_h = (588.0 * scale).min(height - 40.0 * scale).max(320.0).round();
    let lsp_modal = Rect::new(
        ((width - lsp_w) * 0.5).round(),
        ((height - lsp_h) * 0.46).round().max(pad + 8.0 * scale),
        lsp_w,
        lsp_h,
    );
    let lsp_head_h = (LSP_MODAL_HEADER_H * scale).round();
    let lsp_pad = (14.0 * scale).round();
    let lsp_btn_h = (30.0 * scale).round();
    let lsp_btn_y = lsp_modal.y + ((lsp_head_h - lsp_btn_h) * 0.5).round();
    let lsp_close_w = (34.0 * scale).round();
    let lsp_rescan_w = (112.0 * scale).round();
    let lsp_modal_btn_close = Rect::new(
        lsp_modal.right() - lsp_pad - lsp_close_w,
        lsp_btn_y,
        lsp_close_w,
        lsp_btn_h,
    );
    let lsp_modal_btn_rescan = if lsp_modal.w >= 480.0 * scale {
        Rect::new(
            lsp_modal_btn_close.x - pill_gap - lsp_rescan_w,
            lsp_btn_y,
            lsp_rescan_w,
            lsp_btn_h,
        )
    } else {
        Rect::default()
    };

    // Zona inferior de detalles + campo de comando + 5 acciones dentro de `lsp_modal`
    let footer_h = (26.0 * scale).round();
    let actions_h = (34.0 * scale).round();
    let cmd_h = (36.0 * scale).round();
    let details_block_h = (168.0 * scale).round().min(lsp_modal.h * 0.42);
    let list_top = lsp_modal.y + lsp_head_h + (8.0 * scale).round();
    let list_h = (lsp_modal.bottom() - details_block_h - list_top - (6.0 * scale).round())
        .max(100.0 * scale);
    let lsp_modal_list = Rect::new(
        lsp_modal.x + lsp_pad,
        list_top,
        (lsp_modal.w - lsp_pad * 2.0).max(120.0),
        list_h,
    );

    let actions_y = lsp_modal.bottom() - footer_h - actions_h - (8.0 * scale).round();
    let cmd_y = actions_y - cmd_h - (8.0 * scale).round();
    let lsp_modal_cmd_input = Rect::new(
        lsp_modal.x + lsp_pad,
        cmd_y,
        (lsp_modal.w - lsp_pad * 2.0).max(120.0),
        cmd_h,
    );

    let act_gap = (6.0 * scale).round();
    let act_total_w = (lsp_modal.w - lsp_pad * 2.0 - act_gap * 4.0).max(150.0);
    let act_w = (act_total_w / 5.0).floor();
    let lsp_modal_actions = [
        Rect::new(lsp_modal.x + lsp_pad, actions_y, act_w, actions_h),
        Rect::new(
            lsp_modal.x + lsp_pad + (act_w + act_gap),
            actions_y,
            act_w,
            actions_h,
        ),
        Rect::new(
            lsp_modal.x + lsp_pad + (act_w + act_gap) * 2.0,
            actions_y,
            act_w,
            actions_h,
        ),
        Rect::new(
            lsp_modal.x + lsp_pad + (act_w + act_gap) * 3.0,
            actions_y,
            act_w,
            actions_h,
        ),
        Rect::new(
            lsp_modal.x + lsp_pad + (act_w + act_gap) * 4.0,
            actions_y,
            (lsp_modal.right() - lsp_pad - (lsp_modal.x + lsp_pad + (act_w + act_gap) * 4.0))
                .max(act_w),
            actions_h,
        ),
    ];

    EditorLayout {
        window: Rect::new(0.0, 0.0, width, height),
        scale,
        search_bar,
        btn_search_prev,
        btn_search_next,
        btn_search_clear,
        sidebar_files,
        sidebar_scrollbar,
        btn_tree_collapse,
        sidebar_stats,
        editor_card,
        gutter,
        code_area,
        scrollbar,
        error_banner,
        btn_diag_prev,
        btn_diag_next,
        terminal_card,
        terminal_area,
        terminal_scrollbar,
        btn_clear_term,
        quick_cmds_card,
        quick_cmd_buttons,
        bottom_nav,
        btn_home,
        status_focus,
        bottom_file,
        btn_lsp,
        btn_open,
        btn_save,
        bottom_controls,
        btn_toggle_sidebar,
        btn_toggle_terminal,
        btn_restart_term,
        finder_modal,
        lsp_modal,
        lsp_modal_btn_rescan,
        lsp_modal_btn_close,
        lsp_modal_list,
        lsp_modal_cmd_input,
        lsp_modal_actions,
    }
}

/// Calcula [`WelcomeLayout`] centrado horizontal y verticalmente sobre fondo unificado (modo widget sin borde negro).
pub fn compute_welcome_layout(
    theme: &Theme,
    width: f32,
    height: f32,
    scale: f32,
    can_return_to_editor: bool,
) -> WelcomeLayout {
    let pad = (12.0 * scale).round();
    let gap = (8.0 * scale).round();
    let cont_w = (960.0 * scale).min((width - pad * 2.0).max(320.0)).round();
    let cont_h = (644.0 * scale).min((height - pad * 2.0).max(320.0)).round();
    let cont_x = ((width - cont_w) * 0.5).round().max(0.0);
    let cont_y = ((height - cont_h) * 0.5).round().max(0.0);
    let container = Rect::new(cont_x, cont_y, cont_w, cont_h);

    // 1. Cabecera / Hero
    let hero_h = (94.0 * scale).round();
    let hero_card = Rect::new(container.x, container.y, container.w, hero_h);
    let btn_back_editor = if can_return_to_editor && hero_card.w >= 460.0 * scale {
        let bw = (176.0 * scale).round();
        let bh = (36.0 * scale).round();
        Rect::new(
            hero_card.right() - 16.0 * scale - bw,
            hero_card.y + ((hero_h - bh) * 0.5).round(),
            bw,
            bh,
        )
    } else {
        Rect::default()
    };

    // 2. Tarjeta de ruta manual + botones rápidos de apertura
    let actions_h = (126.0 * scale).round();
    let actions_card = Rect::new(
        container.x,
        hero_card.bottom() + gap,
        container.w,
        actions_h,
    );
    let inner_pad = (14.0 * scale).round();
    let input_h = (42.0 * scale).round();
    let open_path_w = (126.0 * scale).round();
    let path_input = Rect::new(
        actions_card.x + inner_pad,
        actions_card.y + inner_pad,
        (actions_card.w - inner_pad * 2.0 - open_path_w - (8.0 * scale).round()).max(120.0),
        input_h,
    );
    let btn_open_path = Rect::new(
        path_input.right() + (8.0 * scale).round(),
        path_input.y,
        open_path_w,
        input_h,
    );

    // Fila de 4 acciones rápidas debajo del campo de ruta
    let action_y = path_input.bottom() + (12.0 * scale).round();
    let action_h = (38.0 * scale).round();
    let action_gap = (8.0 * scale).round();
    let action_w = ((actions_card.w - inner_pad * 2.0 - action_gap * 3.0) / 4.0).max(60.0);
    let btn_browse_dir = Rect::new(actions_card.x + inner_pad, action_y, action_w, action_h);
    let btn_browse_file = Rect::new(
        btn_browse_dir.right() + action_gap,
        action_y,
        action_w,
        action_h,
    );
    let btn_open_cwd = Rect::new(
        btn_browse_file.right() + action_gap,
        action_y,
        action_w,
        action_h,
    );
    let btn_new_file = Rect::new(
        btn_open_cwd.right() + action_gap,
        action_y,
        action_w,
        action_h,
    );

    // 3. Cuerpo inferior: Proyectos detectados (izquierda) + Atajos (derecha)
    let body_y = actions_card.bottom() + gap;
    let body_h = (container.bottom() - body_y).max(120.0);
    let show_shortcuts = container.w >= 720.0 * scale;

    let (projects_card, shortcuts_card) = if show_shortcuts {
        let right_w = (container.w * 0.34).clamp(280.0 * scale, 390.0 * scale).round();
        let left_w = (container.w - right_w - gap).max(200.0);
        let p_card = Rect::new(container.x, body_y, left_w, body_h);
        let s_card = Rect::new(p_card.right() + gap, body_y, right_w, body_h);
        (p_card, Some(s_card))
    } else {
        (Rect::new(container.x, body_y, container.w, body_h), None)
    };

    let p_head_h = (WELCOME_CARD_HEADER_H * scale).round();
    let sb_w = (6.0 * scale).round();
    let projects_scrollbar = Rect::new(
        projects_card.right() - sb_w - (8.0 * scale).round(),
        projects_card.y + p_head_h + (6.0 * scale).round(),
        sb_w,
        (projects_card.h - p_head_h - 14.0 * scale).max(20.0),
    );
    let projects_list = Rect::new(
        projects_card.x + (10.0 * scale).round(),
        projects_card.y + p_head_h + (4.0 * scale).round(),
        (projects_scrollbar.x - (projects_card.x + 10.0 * scale) - 8.0 * scale).max(80.0),
        (projects_card.h - p_head_h - 10.0 * scale).max(32.0),
    );

    let _ = theme; // Reservado para futuras métricas personalizadas por tema.

    WelcomeLayout {
        window: Rect::new(0.0, 0.0, width, height),
        scale,
        hero_card,
        btn_back_editor,
        actions_card,
        path_input,
        btn_open_path,
        btn_browse_dir,
        btn_browse_file,
        btn_open_cwd,
        btn_new_file,
        projects_card,
        projects_list,
        projects_scrollbar,
        shortcuts_card,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_layout_places_only_search_on_top_and_controls_on_bottom() {
        let theme = Theme::dark(false);
        let layout =
            compute_editor_layout(&theme, 1440.0, 880.0, 1.0, true, true, 120, 8.5, false);

        // La barra superior ocupa el ancho útil completo y solo aloja Ctrl+F.
        assert!(layout.search_bar.y < layout.editor_card.y);
        assert!(layout.btn_search_prev.y >= layout.search_bar.y);
        assert!(layout.btn_search_next.y >= layout.search_bar.y);
        assert!(layout.btn_search_clear.y >= layout.search_bar.y);
        assert!(layout.error_banner.is_none());
        assert!(layout.btn_tree_collapse.w > 0.0);

        // Todos los controles de ventana/archivo están debajo del editor.
        assert!(layout.bottom_nav.y > layout.editor_card.bottom());
        assert!(layout.bottom_file.y > layout.editor_card.bottom());
        assert!(layout.bottom_controls.y > layout.editor_card.bottom());
        assert!(layout.btn_home.y >= layout.bottom_nav.y);
        assert!(layout.btn_lsp.y >= layout.bottom_file.y);
        assert!(layout.btn_lsp.right() < layout.btn_open.x);
        assert!(layout.btn_open.y >= layout.bottom_file.y);
        assert!(layout.btn_save.y >= layout.bottom_file.y);
        assert!(layout.btn_toggle_sidebar.y >= layout.bottom_controls.y);
        assert!(layout.btn_toggle_terminal.y >= layout.bottom_controls.y);
        assert!(layout.btn_restart_term.y >= layout.bottom_controls.y);

        // Geometría válida del modal del Gestor de Servidores LSP.
        assert!(layout.lsp_modal.w >= 340.0);
        assert!(layout.lsp_modal_list.bottom() < layout.lsp_modal_cmd_input.y);
        assert!(layout.lsp_modal_cmd_input.bottom() < layout.lsp_modal_actions[0].y);
        assert!(layout.lsp_modal_actions[4].right() <= layout.lsp_modal.right());

        // Sin solapamiento horizontal entre los 3 bloques inferiores.
        assert!(layout.bottom_nav.right() < layout.bottom_file.x);
        assert!(layout.bottom_file.right() < layout.bottom_controls.x);

        // Con diagnósticos activos, el banner de error advice queda dentro de editor_card sin solapar code_area.
        let with_diags =
            compute_editor_layout(&theme, 1440.0, 880.0, 1.0, true, true, 120, 8.5, true);
        let banner = with_diags.error_banner.expect("Debe existir banner de error");
        assert!(banner.y >= with_diags.code_area.bottom());
        assert!(banner.bottom() <= with_diags.editor_card.bottom());
        assert!(with_diags.btn_diag_prev.w > 0.0);
        assert!(with_diags.btn_diag_next.w > 0.0);
    }

    #[test]
    fn welcome_layout_has_valid_bounds_with_and_without_back_button() {
        let theme = Theme::dark(false);
        let initial = compute_welcome_layout(&theme, 1020.0, 680.0, 1.0, false);
        assert_eq!(initial.btn_back_editor.w, 0.0);
        // Contenedor centrado horizontal y verticalmente dentro de la ventana.
        let left_margin = initial.hero_card.x;
        let right_margin = 1020.0 - initial.hero_card.right();
        assert!((left_margin - right_margin).abs() <= 1.0);
        let top_margin = initial.hero_card.y;
        let bottom_margin = 680.0 - initial.projects_card.bottom();
        assert!((top_margin - bottom_margin).abs() <= 1.0);
        assert!(initial.projects_list.w > 100.0);
        assert!(initial.projects_list.h > 100.0);
        assert!(initial.shortcuts_card.is_some());

        let returning = compute_welcome_layout(&theme, 1480.0, 900.0, 1.0, true);
        assert!(returning.btn_back_editor.w > 0.0);
        assert!(returning.path_input.right() < returning.btn_open_path.x);
    }

    #[test]
    fn zoomed_editor_layout_expands_terminal_without_overlaps() {
        let theme = Theme::dark(false);
        let zoom = crate::renderer::DEFAULT_UI_ZOOM;

        for (w, h) in [(1480.0, 900.0), (1560.0, 940.0), (1920.0, 1040.0)] {
            let layout = compute_editor_layout(&theme, w, h, zoom, true, true, 240, 10.5, false);
            let side = layout
                .sidebar_files
                .expect("El explorador debe permanecer visible");
            let term = layout
                .terminal_card
                .expect("La terminal debe permanecer visible");
            let quick = layout
                .quick_cmds_card
                .expect("Comandos rápidos deben permanecer visibles");

            // La terminal ocupa una proporción generosa (~39%) y conserva buena altura útil.
            assert!(
                term.w >= w * 0.36,
                "Terminal demasiado estrecha en {w}x{h}: {}",
                term.w
            );
            assert!(
                layout.terminal_area.h > quick.h * 3.0,
                "Área de terminal debe dominar sobre comandos rápidos en {w}x{h}"
            );

            // Sin solapamiento entre columnas ni en la barra inferior.
            assert!(side.right() < layout.editor_card.x);
            assert!(layout.editor_card.right() < term.x);
            assert!(layout.bottom_nav.right() < layout.bottom_file.x);
            assert!(layout.bottom_file.right() < layout.bottom_controls.x);
            assert!(layout.btn_lsp.w > 0.0);
            assert!(layout.btn_open.w > 0.0);
            assert!(layout.btn_save.w > 0.0);
            assert!(layout.btn_toggle_sidebar.w > 0.0);
            assert!(layout.btn_toggle_terminal.w > 0.0);
        }
    }
}
