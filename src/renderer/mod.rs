//! Orquestador de renderizado GPU basado en `wgpu` + `glyphon` (`renderer`).
//!
//! Estructura interna del módulo:
//! - [`Renderer`] (este archivo): inicialización del dispositivo WGPU, gestión segura
//!   del `SurfaceTexture` y ejecución del render pass único.
//! - [`rects`]: pipeline instanciado de tarjetas redondeadas, bordes y gradientes (`rect.wgsl`).
//! - [`scene`]: construcción de geometría GPU para la vista del editor.
//! - [`welcome_scene`]: construcción de geometría GPU para la pantalla de bienvenida.
//! - [`text`]: preparación y renderizado de glifos con `glyphon`.

pub mod rects;
pub mod scene;
pub mod text;
pub mod welcome_scene;

use std::sync::Arc;

use wgpu::{
    CommandEncoderDescriptor, CompositeAlphaMode, DeviceDescriptor, Instance, InstanceDescriptor,
    LoadOp, Operations, PresentMode, RenderPassColorAttachment, RenderPassDescriptor,
    RequestAdapterOptions, SurfaceColorSpace, SurfaceConfiguration, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};
use winit::dpi::PhysicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::app::welcome::WelcomeState;
use crate::editor::EditorState;
use crate::input::FocusTarget;
use crate::lsp::{LspManager, LspServerModal};
use crate::renderer::rects::RectRenderer;
use crate::renderer::scene::build_editor_scene;
use crate::renderer::text::TextLayer;
use crate::renderer::welcome_scene::build_welcome_scene;
use crate::syntax::{Language, SyntaxEngine};
use crate::terminal::TerminalState;
use crate::ui::layout::{compute_editor_layout, compute_welcome_layout};
use crate::ui::{EditorLayout, Theme, WelcomeLayout};
use crate::workspace::{FuzzyFinder, GlobalSearch, WorkspaceExplorer};

/// Factor de zoom predeterminado de la GUI (aplicado sobre el DPI nativo del monitor).
pub const DEFAULT_UI_ZOOM: f32 = 1.25;
/// Zoom mínimo permitido con `Ctrl+-`.
pub const MIN_UI_ZOOM: f32 = 0.75;
/// Zoom máximo permitido con `Ctrl++`.
pub const MAX_UI_ZOOM: f32 = 2.25;
/// Incremento por paso al acercar o alejar la GUI.
pub const UI_ZOOM_STEP: f32 = 0.10;

/// Renderizador principal que encapsula la ventana nativa, la superficie WGPU y las capas UI.
pub struct Renderer {
    instance: Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: SurfaceConfiguration,
    suboptimal_reconfigured: bool,
    window_scale_factor: f32,
    pub ui_zoom: f32,
    pub scale_factor: f32,

    rects: RectRenderer,
    pub text: TextLayer,
    syntax: SyntaxEngine,

    // `window` al final del struct para que se libere después de `surface` (requisito de wgpu).
    pub window: Arc<Window>,
}

impl Renderer {
    /// Inicializa WGPU, configura la superficie sRGB y prepara los pipelines de rectángulos y texto.
    pub async fn new(
        window: Arc<Window>,
        event_loop: &ActiveEventLoop,
        theme: &Theme,
        initial_lang: Language,
        transparent: bool,
    ) -> Self {
        let physical_size = window.inner_size();
        let window_scale_factor = window.scale_factor() as f32;
        let ui_zoom = DEFAULT_UI_ZOOM;
        let scale_factor = window_scale_factor * ui_zoom;

        let instance = Instance::new(InstanceDescriptor::new_with_display_handle(Box::new(
            event_loop.owned_display_handle(),
        )));

        let surface = instance
            .create_surface(window.clone())
            .expect("No se pudo crear la superficie WGPU");

        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await
            .expect("No se encontró un adaptador GPU compatible");

        let (device, queue) = adapter
            .request_device(&DeviceDescriptor {
                label: Some("editor_gpu_device"),
                ..Default::default()
            })
            .await
            .expect("No se pudo inicializar el dispositivo WGPU");

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(TextureFormat::is_srgb)
            .unwrap_or(caps.formats[0]);

        let alpha_mode = if transparent {
            if caps
                .alpha_modes
                .contains(&CompositeAlphaMode::PreMultiplied)
            {
                CompositeAlphaMode::PreMultiplied
            } else if caps
                .alpha_modes
                .contains(&CompositeAlphaMode::PostMultiplied)
            {
                CompositeAlphaMode::PostMultiplied
            } else {
                caps.alpha_modes[0]
            }
        } else if caps.alpha_modes.contains(&CompositeAlphaMode::Opaque) {
            CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes[0]
        };

        let surface_config = SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width: physical_size.width.max(1),
            height: physical_size.height.max(1),
            present_mode: PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &surface_config);

        let rects = RectRenderer::new(&device, surface_format);
        let text = TextLayer::new(&device, &queue, surface_format, theme, scale_factor);
        let syntax = SyntaxEngine::new(initial_lang);

        Self {
            instance,
            device,
            queue,
            surface,
            surface_config,
            suboptimal_reconfigured: false,
            window_scale_factor,
            ui_zoom,
            scale_factor,
            rects,
            text,
            syntax,
            window,
        }
    }

    /// Actualiza la configuración de la superficie tras un redimensionamiento de ventana.
    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.surface_config.width = size.width;
        self.surface_config.height = size.height;
        self.suboptimal_reconfigured = false;
        self.surface.configure(&self.device, &self.surface_config);
    }

    /// Actualiza el factor de escala DPI nativo y re-mide las fuentes preservando `ui_zoom`.
    pub fn set_scale_factor(&mut self, scale: f64, theme: &Theme) {
        self.window_scale_factor = scale as f32;
        self.scale_factor = self.window_scale_factor * self.ui_zoom;
        self.text.update_scale(theme, self.scale_factor);
    }

    /// Ajusta el zoom de la interfaz en `delta` (ej. `+0.10` / `-0.10`) y devuelve el zoom resultante.
    pub fn adjust_ui_zoom(&mut self, delta: f32, theme: &Theme) -> f32 {
        let next = ((self.ui_zoom + delta) * 100.0).round() / 100.0;
        self.ui_zoom = next.clamp(MIN_UI_ZOOM, MAX_UI_ZOOM);
        self.scale_factor = self.window_scale_factor * self.ui_zoom;
        self.text.update_scale(theme, self.scale_factor);
        self.ui_zoom
    }

    /// Restaura el zoom de la interfaz al valor predeterminado (`DEFAULT_UI_ZOOM`).
    pub fn reset_ui_zoom(&mut self, theme: &Theme) -> f32 {
        self.ui_zoom = DEFAULT_UI_ZOOM;
        self.scale_factor = self.window_scale_factor * self.ui_zoom;
        self.text.update_scale(theme, self.scale_factor);
        self.ui_zoom
    }

    /// Calcula el layout de la vista del editor para el tamaño físico actual.
    pub fn editor_layout(&self, theme: &Theme, editor: &EditorState) -> EditorLayout {
        compute_editor_layout(
            theme,
            self.surface_config.width as f32,
            self.surface_config.height as f32,
            self.scale_factor,
            editor.show_sidebar,
            editor.show_terminal,
            editor.total_lines(),
            self.text.char_width,
            !editor.diagnostics.is_empty(),
        )
    }

    /// Calcula el layout de la pantalla de bienvenida para el tamaño físico actual.
    pub fn welcome_layout(&self, theme: &Theme, can_return_to_editor: bool) -> WelcomeLayout {
        compute_welcome_layout(
            theme,
            self.surface_config.width as f32,
            self.surface_config.height as f32,
            self.scale_factor,
            can_return_to_editor,
        )
    }

    pub fn visible_code_lines(&self, theme: &Theme, editor: &EditorState) -> usize {
        let layout = self.editor_layout(theme, editor);
        self.text.visible_code_lines(&layout)
    }

    pub fn visible_code_cols(&self, theme: &Theme, editor: &EditorState) -> usize {
        let layout = self.editor_layout(theme, editor);
        self.text.visible_code_cols(&layout)
    }

    pub fn terminal_grid_size(&self, theme: &Theme, editor: &EditorState) -> (usize, usize) {
        let layout = self.editor_layout(theme, editor);
        self.text.terminal_grid_size(&layout)
    }

    /// Renderiza un frame completo de la vista del editor.
    #[allow(clippy::too_many_arguments)]
    pub fn render_editor(
        &mut self,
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
    ) {
        let width = self.surface_config.width as f32;
        let height = self.surface_config.height as f32;
        if width < 2.0 || height < 2.0 {
            return;
        }

        let layout = self.editor_layout(theme, editor);
        let (base_end, overlay_end) = build_editor_scene(
            &mut self.rects,
            &self.text,
            &layout,
            theme,
            focus,
            hover_pos,
            ctrl_held,
            editor,
            terminal,
            explorer,
            finder,
            global_search,
            lsp,
            lsp_modal,
        );

        self.rects.upload(&self.device, &self.queue, width, height);
        self.text.prepare_editor(
            &self.device,
            &self.queue,
            &layout,
            theme,
            focus,
            editor,
            terminal,
            explorer,
            finder,
            global_search,
            lsp,
            lsp_modal,
            &mut self.syntax,
        );

        self.submit_frame(theme, base_end, overlay_end);
    }

    /// Renderiza un frame completo de la pantalla de bienvenida.
    pub fn render_welcome(
        &mut self,
        theme: &Theme,
        hover_pos: (f32, f32),
        welcome: &WelcomeState,
        can_return_to_editor: bool,
    ) {
        let width = self.surface_config.width as f32;
        let height = self.surface_config.height as f32;
        if width < 2.0 || height < 2.0 {
            return;
        }

        let layout = self.welcome_layout(theme, can_return_to_editor);
        let (base_end, overlay_end) =
            build_welcome_scene(&mut self.rects, &layout, theme, hover_pos, welcome);

        self.rects.upload(&self.device, &self.queue, width, height);
        self.text
            .prepare_welcome(&self.device, &self.queue, &layout, theme, welcome);

        self.submit_frame(theme, base_end, overlay_end);
    }

    /// Adquiere el `SurfaceTexture`, ejecuta el render pass y presenta el frame en pantalla.
    fn submit_frame(&mut self, theme: &Theme, base_rect_end: u32, overlay_rect_end: u32) {
        enum FrameAction {
            Render(wgpu::SurfaceTexture, bool),
            Reconfigure,
            Recreate,
            Skip,
        }

        let action = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => FrameAction::Render(frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                if frame.texture.width() != self.surface_config.width
                    || frame.texture.height() != self.surface_config.height
                {
                    drop(frame);
                    FrameAction::Reconfigure
                } else {
                    FrameAction::Render(frame, true)
                }
            }
            wgpu::CurrentSurfaceTexture::Outdated => FrameAction::Reconfigure,
            wgpu::CurrentSurfaceTexture::Lost => FrameAction::Recreate,
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => FrameAction::Skip,
        };

        let (frame, was_suboptimal) = match action {
            FrameAction::Render(frame, suboptimal) => (frame, suboptimal),
            FrameAction::Reconfigure => {
                self.sync_surface_size();
                self.surface.configure(&self.device, &self.surface_config);
                self.suboptimal_reconfigured = false;
                self.window.request_redraw();
                return;
            }
            FrameAction::Recreate => {
                self.surface = self
                    .instance
                    .create_surface(self.window.clone())
                    .expect("Error recreando superficie");
                self.sync_surface_size();
                self.surface.configure(&self.device, &self.surface_config);
                self.suboptimal_reconfigured = false;
                self.window.request_redraw();
                return;
            }
            FrameAction::Skip => return,
        };

        let view = frame.texture.create_view(&TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("main_render_encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("main_render_pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(theme.bg_canvas.to_wgpu_color()),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            self.rects.render_range(&mut pass, 0..base_rect_end);
            self.text.render_base(&mut pass);
            if overlay_rect_end > base_rect_end {
                self.rects
                    .render_range(&mut pass, base_rect_end..overlay_rect_end);
                self.text.render_overlay(&mut pass);
            }
        }

        // Soltar `view` antes de `present(frame)` y cualquier reconfiguración.
        drop(view);
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);

        if was_suboptimal && !self.suboptimal_reconfigured {
            self.sync_surface_size();
            self.surface.configure(&self.device, &self.surface_config);
            self.suboptimal_reconfigured = true;
        }

        self.text.trim_atlas();
    }

    fn sync_surface_size(&mut self) {
        let size = self.window.inner_size();
        if size.width > 0 && size.height > 0 {
            self.surface_config.width = size.width;
            self.surface_config.height = size.height;
        }
    }
}
