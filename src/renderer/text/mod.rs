//! Capa tipográfica acelerada por GPU basada en `glyphon` (`renderer::text`).
//!
//! Divide sus responsabilidades en submódulos pequeños:
//! - [`TextLayer`] (este archivo): sistema de fuentes, atlas, métricas DPI y renderizado.
//! - [`editor_ui`]: preparación de textos para la vista del editor.
//! - [`welcome_ui`]: preparación de textos para la pantalla de bienvenida.
//! - [`helpers`]: expansión de tabs, cálculo de columnas y utilidades de botones.

mod editor_ui;
pub mod helpers;
mod welcome_ui;

use glyphon::{
    Attrs, Buffer, Cache, Family, FontSystem, Metrics, Shaping, SwashCache, TextAtlas,
    TextRenderer, Viewport, Weight, Wrap,
};

use crate::renderer::text::helpers::{
    detect_preferred_mono, detect_preferred_mono_bold, load_embedded_fonts,
};
use crate::ui::{EditorLayout, Theme};

/// Gestiona fuentes, atlas de glifos y buffers reutilizables de texto para toda la app.
pub struct TextLayer {
    pub font_system: FontSystem,
    pub(super) swash_cache: SwashCache,
    pub(super) viewport: Viewport,
    pub(super) atlas: TextAtlas,
    pub(super) base_renderer: TextRenderer,
    pub(super) overlay_renderer: TextRenderer,

    pub(super) mono_family: Option<String>,
    pub(super) mono_weight: Weight,
    pub(super) mono_bold_family: Option<String>,
    pub(super) mono_bold_weight: Weight,
    pub char_width: f32,
    pub code_line_height: f32,
    pub term_char_width: f32,
    pub term_line_height: f32,
    last_scale: f32,

    // ── Buffers de la vista del Editor ──────────────────────────────────────
    // Barra superior (solo buscador Ctrl+F)
    pub(super) search_buf: Buffer,
    pub(super) btn_search_prev_buf: Buffer,
    pub(super) btn_search_next_buf: Buffer,
    pub(super) btn_search_clear_buf: Buffer,

    // Panel izquierdo (Explorador en árbol + Resumen)
    pub(super) sidebar_files_header_buf: Buffer,
    pub(super) sidebar_tree_toggle_buf: Buffer,
    pub(super) sidebar_files_buf: Buffer,
    pub(super) sidebar_stats_buf: Buffer,

    // Editor central (números de línea + código fuente + banner de consejos de error)
    pub(super) gutter_buf: Buffer,
    pub(super) code_buf: Buffer,
    pub(super) error_banner_buf: Buffer,
    pub(super) btn_diag_prev_buf: Buffer,
    pub(super) btn_diag_next_buf: Buffer,

    // Panel derecho (Terminal + Comandos rápidos)
    pub(super) term_header_buf: Buffer,
    pub(super) term_clear_buf: Buffer,
    pub(super) term_buf: Buffer,
    pub(super) quick_header_buf: Buffer,
    pub(super) quick_btn_bufs: [Buffer; 4],

    // Barra inferior (Inicio, Foco, Archivo, LSP/Abrir/Guardar, Coords, Controles)
    pub(super) btn_home_buf: Buffer,
    pub(super) status_focus_buf: Buffer,
    pub(super) bottom_file_buf: Buffer,
    pub(super) btn_lsp_buf: Buffer,
    pub(super) btn_open_buf: Buffer,
    pub(super) btn_save_buf: Buffer,
    pub(super) status_coords_buf: Buffer,
    pub(super) btn_side_buf: Buffer,
    pub(super) btn_term_buf: Buffer,
    pub(super) btn_restart_buf: Buffer,

    // Modal flotante Ctrl+P, Gestor LSP (Ctrl+L) y popups LSP (autocompletado / hover)
    pub(super) finder_header_buf: Buffer,
    pub(super) finder_list_buf: Buffer,
    pub(super) lsp_popup_buf: Buffer,
    pub(super) lsp_modal_header_buf: Buffer,
    pub(super) lsp_modal_rescan_buf: Buffer,
    pub(super) lsp_modal_close_buf: Buffer,
    pub(super) lsp_modal_row_bufs: Vec<Buffer>,
    pub(super) lsp_modal_detail_buf: Buffer,
    pub(super) lsp_modal_cmd_buf: Buffer,
    pub(super) lsp_modal_action_bufs: [Buffer; 5],
    pub(super) lsp_modal_footer_buf: Buffer,

    // ── Buffers de la Pantalla de Bienvenida ────────────────────────────────
    pub(super) welcome_title_buf: Buffer,
    pub(super) welcome_subtitle_buf: Buffer,
    pub(super) welcome_back_buf: Buffer,
    pub(super) welcome_path_buf: Buffer,
    pub(super) welcome_open_path_buf: Buffer,
    pub(super) welcome_action_bufs: [Buffer; 4],
    pub(super) welcome_projects_header_buf: Buffer,
    pub(super) welcome_projects_empty_buf: Buffer,
    pub(super) welcome_project_row_bufs: Vec<Buffer>,
    pub(super) welcome_shortcuts_header_buf: Buffer,
    pub(super) welcome_shortcuts_buf: Buffer,
    pub(super) welcome_footer_buf: Buffer,
}

impl TextLayer {
    /// Inicializa el sistema de fuentes, el atlas de glifos y todos los buffers de texto.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        theme: &Theme,
        scale: f32,
    ) -> Self {
        let mut font_system = FontSystem::new();
        load_embedded_fonts(&mut font_system);
        let swash_cache = SwashCache::new();
        let cache = Cache::new(device);
        let viewport = Viewport::new(device, &cache);
        let mut atlas = TextAtlas::new(device, queue, &cache, surface_format);
        let base_renderer =
            TextRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None);
        let overlay_renderer =
            TextRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None);

        let (mono_family, mono_weight) = match detect_preferred_mono(&font_system) {
            Some((fam, weight)) => (Some(fam), weight),
            None => (None, Weight::NORMAL),
        };
        let (mono_bold_family, mono_bold_weight) =
            match detect_preferred_mono_bold(&font_system, mono_family.as_deref()) {
                Some((fam, weight)) => (Some(fam), weight),
                None => (None, Weight::BOLD),
            };
        let (title_m, code_m, term_m, ui_m, small_m) = scaled_metrics(theme, scale);

        let mut make_buf = |metrics: Metrics| {
            let mut b = Buffer::new(&mut font_system, metrics);
            b.set_wrap(Wrap::None);
            b
        };

        let mut layer = Self {
            swash_cache,
            viewport,
            atlas,
            base_renderer,
            overlay_renderer,
            mono_family,
            mono_weight,
            mono_bold_family,
            mono_bold_weight,
            char_width: 8.5 * scale,
            code_line_height: (theme.code_line_height * scale).round(),
            term_char_width: 7.8 * scale,
            term_line_height: (theme.term_line_height * scale).round(),
            last_scale: scale,

            search_buf: make_buf(ui_m),
            btn_search_prev_buf: make_buf(small_m),
            btn_search_next_buf: make_buf(small_m),
            btn_search_clear_buf: make_buf(small_m),

            sidebar_files_header_buf: make_buf(small_m),
            sidebar_tree_toggle_buf: make_buf(small_m),
            sidebar_files_buf: make_buf(ui_m),
            sidebar_stats_buf: make_buf(small_m),

            gutter_buf: make_buf(code_m),
            code_buf: make_buf(code_m),
            error_banner_buf: make_buf(small_m),
            btn_diag_prev_buf: make_buf(small_m),
            btn_diag_next_buf: make_buf(small_m),

            term_header_buf: make_buf(small_m),
            term_clear_buf: make_buf(small_m),
            term_buf: make_buf(term_m),
            quick_header_buf: make_buf(small_m),
            quick_btn_bufs: [
                make_buf(small_m),
                make_buf(small_m),
                make_buf(small_m),
                make_buf(small_m),
            ],

            btn_home_buf: make_buf(small_m),
            status_focus_buf: make_buf(small_m),
            bottom_file_buf: make_buf(ui_m),
            btn_lsp_buf: make_buf(small_m),
            btn_open_buf: make_buf(small_m),
            btn_save_buf: make_buf(small_m),
            status_coords_buf: make_buf(small_m),
            btn_side_buf: make_buf(small_m),
            btn_term_buf: make_buf(small_m),
            btn_restart_buf: make_buf(small_m),

            finder_header_buf: make_buf(ui_m),
            finder_list_buf: make_buf(ui_m),
            lsp_popup_buf: make_buf(small_m),
            lsp_modal_header_buf: make_buf(ui_m),
            lsp_modal_rescan_buf: make_buf(small_m),
            lsp_modal_close_buf: make_buf(small_m),
            lsp_modal_row_bufs: Vec::new(),
            lsp_modal_detail_buf: make_buf(small_m),
            lsp_modal_cmd_buf: make_buf(small_m),
            lsp_modal_action_bufs: [
                make_buf(small_m),
                make_buf(small_m),
                make_buf(small_m),
                make_buf(small_m),
                make_buf(small_m),
            ],
            lsp_modal_footer_buf: make_buf(small_m),

            welcome_title_buf: make_buf(title_m),
            welcome_subtitle_buf: make_buf(ui_m),
            welcome_back_buf: make_buf(small_m),
            welcome_path_buf: make_buf(ui_m),
            welcome_open_path_buf: make_buf(small_m),
            welcome_action_bufs: [
                make_buf(small_m),
                make_buf(small_m),
                make_buf(small_m),
                make_buf(small_m),
            ],
            welcome_projects_header_buf: make_buf(small_m),
            welcome_projects_empty_buf: make_buf(ui_m),
            welcome_project_row_bufs: Vec::new(),
            welcome_shortcuts_header_buf: make_buf(small_m),
            welcome_shortcuts_buf: make_buf(ui_m),
            welcome_footer_buf: make_buf(small_m),

            font_system,
        };
        layer.measure_font_metrics(theme, scale);
        layer
    }

    pub(super) fn family(&self) -> Family<'_> {
        match &self.mono_family {
            Some(name) => Family::Name(name.as_str()),
            None => Family::Monospace,
        }
    }

    /// Recalcula métricas tipográficas cuando cambia el factor DPI de la pantalla.
    pub fn update_scale(&mut self, theme: &Theme, scale: f32) {
        if (self.last_scale - scale).abs() < 0.001 {
            return;
        }
        self.last_scale = scale;
        let (title_m, code_m, term_m, ui_m, small_m) = scaled_metrics(theme, scale);

        self.search_buf.set_metrics(ui_m);
        self.btn_search_prev_buf.set_metrics(small_m);
        self.btn_search_next_buf.set_metrics(small_m);
        self.btn_search_clear_buf.set_metrics(small_m);

        self.sidebar_files_header_buf.set_metrics(small_m);
        self.sidebar_tree_toggle_buf.set_metrics(small_m);
        self.sidebar_files_buf.set_metrics(ui_m);
        self.sidebar_stats_buf.set_metrics(small_m);

        self.gutter_buf.set_metrics(code_m);
        self.code_buf.set_metrics(code_m);
        self.error_banner_buf.set_metrics(small_m);
        self.btn_diag_prev_buf.set_metrics(small_m);
        self.btn_diag_next_buf.set_metrics(small_m);

        self.term_header_buf.set_metrics(small_m);
        self.term_clear_buf.set_metrics(small_m);
        self.term_buf.set_metrics(term_m);
        self.quick_header_buf.set_metrics(small_m);
        for b in &mut self.quick_btn_bufs {
            b.set_metrics(small_m);
        }

        self.btn_home_buf.set_metrics(small_m);
        self.status_focus_buf.set_metrics(small_m);
        self.bottom_file_buf.set_metrics(ui_m);
        self.btn_lsp_buf.set_metrics(small_m);
        self.btn_open_buf.set_metrics(small_m);
        self.btn_save_buf.set_metrics(small_m);
        self.status_coords_buf.set_metrics(small_m);
        self.btn_side_buf.set_metrics(small_m);
        self.btn_term_buf.set_metrics(small_m);
        self.btn_restart_buf.set_metrics(small_m);

        self.finder_header_buf.set_metrics(ui_m);
        self.finder_list_buf.set_metrics(ui_m);
        self.lsp_popup_buf.set_metrics(small_m);
        self.lsp_modal_header_buf.set_metrics(ui_m);
        self.lsp_modal_rescan_buf.set_metrics(small_m);
        self.lsp_modal_close_buf.set_metrics(small_m);
        for b in &mut self.lsp_modal_row_bufs {
            b.set_metrics(small_m);
        }
        self.lsp_modal_detail_buf.set_metrics(small_m);
        self.lsp_modal_cmd_buf.set_metrics(small_m);
        for b in &mut self.lsp_modal_action_bufs {
            b.set_metrics(small_m);
        }
        self.lsp_modal_footer_buf.set_metrics(small_m);

        self.welcome_title_buf.set_metrics(title_m);
        self.welcome_subtitle_buf.set_metrics(ui_m);
        self.welcome_back_buf.set_metrics(small_m);
        self.welcome_path_buf.set_metrics(ui_m);
        self.welcome_open_path_buf.set_metrics(small_m);
        for b in &mut self.welcome_action_bufs {
            b.set_metrics(small_m);
        }
        self.welcome_projects_header_buf.set_metrics(small_m);
        self.welcome_projects_empty_buf.set_metrics(ui_m);
        for b in &mut self.welcome_project_row_bufs {
            b.set_metrics(ui_m);
        }
        self.welcome_shortcuts_header_buf.set_metrics(small_m);
        self.welcome_shortcuts_buf.set_metrics(ui_m);
        self.welcome_footer_buf.set_metrics(small_m);

        self.measure_font_metrics(theme, scale);
    }

    fn measure_font_metrics(&mut self, theme: &Theme, scale: f32) {
        let code_lh = (theme.code_line_height * scale).round();
        let term_lh = (theme.term_line_height * scale).round();
        self.char_width = self.measure_cell_width(theme.code_font_size * scale, code_lh);
        self.code_line_height = code_lh;
        self.term_char_width = self.measure_cell_width(theme.term_font_size * scale, term_lh);
        self.term_line_height = term_lh;
    }

    fn measure_cell_width(&mut self, font_size: f32, line_height: f32) -> f32 {
        let metrics = Metrics::new(font_size, line_height);
        let mut probe = Buffer::new(&mut self.font_system, metrics);
        probe.set_wrap(Wrap::None);
        probe.set_size(Some(2000.0), Some(line_height * 2.0));
        let family = self.family();
        let attrs = Attrs::new().family(family).weight(self.mono_weight);
        probe.set_text("MMMMMMMMMM", &attrs, Shaping::Advanced, None);
        probe.shape_until_scroll(&mut self.font_system, false);

        probe
            .layout_runs()
            .next()
            .map(|r| r.line_w / 10.0)
            .filter(|w| *w > 2.0)
            .unwrap_or(font_size * 0.6)
    }

    /// Número de líneas de código visibles en el área central del editor.
    pub fn visible_code_lines(&self, layout: &EditorLayout) -> usize {
        ((layout.code_area.h / self.code_line_height.max(1.0)).floor() as usize).max(1)
    }

    /// Número de columnas de código visibles horizontalmente.
    pub fn visible_code_cols(&self, layout: &EditorLayout) -> usize {
        ((layout.code_area.w / self.char_width.max(1.0)).floor() as usize).max(8)
    }

    /// Dimensiones `(cols, rows)` en celdas para la terminal integrada.
    pub fn terminal_grid_size(&self, layout: &EditorLayout) -> (usize, usize) {
        if layout.terminal_card.is_none() {
            return (64, 24);
        }
        let cols =
            ((layout.terminal_area.w / self.term_char_width.max(1.0)).floor() as usize).max(16);
        let rows =
            ((layout.terminal_area.h / self.term_line_height.max(1.0)).floor() as usize).max(4);
        (cols, rows)
    }

    /// Número de filas visibles en el explorador lateral de archivos.
    pub fn sidebar_visible_rows(&self, layout: &EditorLayout, theme: &Theme) -> usize {
        let Some(files_rect) = layout.sidebar_files else {
            return 0;
        };
        let header_h = ((crate::ui::layout::SIDEBAR_HEADER_H + 4.0) * layout.scale).round();
        let row_h = (theme.ui_line_height * layout.scale).round().max(1.0);
        (((files_rect.h - header_h - 6.0 * layout.scale).max(0.0)) / row_h).floor() as usize
    }

    /// Renderiza los textos de la capa base en el render pass actual.
    pub fn render_base<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let _ = self
            .base_renderer
            .render(&self.atlas, &self.viewport, pass);
    }

    /// Renderiza los textos de overlays/modales (`Ctrl+P`) encima de la capa base.
    pub fn render_overlay<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let _ = self
            .overlay_renderer
            .render(&self.atlas, &self.viewport, pass);
    }

    /// Libera glifos no usados del atlas al final de cada frame.
    pub fn trim_atlas(&mut self) {
        self.atlas.trim();
    }
}

pub(super) fn scaled_metrics(
    theme: &Theme,
    scale: f32,
) -> (Metrics, Metrics, Metrics, Metrics, Metrics) {
    let title = Metrics::new(
        theme.title_font_size * scale,
        (theme.title_line_height * scale).round(),
    );
    let code = Metrics::new(
        theme.code_font_size * scale,
        (theme.code_line_height * scale).round(),
    );
    let term = Metrics::new(
        theme.term_font_size * scale,
        (theme.term_line_height * scale).round(),
    );
    let ui = Metrics::new(
        theme.ui_font_size * scale,
        (theme.ui_line_height * scale).round(),
    );
    let small = Metrics::new(
        theme.small_font_size * scale,
        (theme.small_line_height * scale).round(),
    );
    (title, code, term, ui, small)
}
