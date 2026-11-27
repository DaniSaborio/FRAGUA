//! Pipeline GPU instanciado para tarjetas redondeadas, bordes y gradientes (`rects`).
//!
//! Todos los rectángulos de la interfaz (tarjetas Bento, botones, selección, resaltado
//! de línea activa, cursor y modales) se acumulan en un único vector de [`RectInstance`]
//! por frame y se dibujan mediante *instanced rendering* con el shader SDF [`rect.wgsl`].

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::ui::{Rect, Rgba8};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ScreenUniforms {
    screen_size: [f32; 2],
    _pad: [f32; 2],
}

/// Datos por instancia enviados al shader `rect.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct RectInstance {
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    pub border_color: [f32; 4],
    /// `[corner_radius, border_width, grad_vertical, 0.0]`
    pub params: [f32; 4],
}

impl RectInstance {
    const ATTRIBS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x4,
        3 => Float32x4,
        4 => Float32x4,
        5 => Float32x4,
    ];

    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<RectInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }
}

/// Acumulador y renderizador GPU de rectángulos redondeados con borde y gradiente.
pub struct RectRenderer {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    instances: Vec<RectInstance>,
}

impl RectRenderer {
    /// Crea el pipeline WGPU y el buffer inicial de instancias.
    pub fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ui_rect_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("rect.wgsl").into()),
        });

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ui_rect_uniforms"),
            contents: bytemuck::bytes_of(&ScreenUniforms {
                screen_size: [1280.0, 800.0],
                _pad: [0.0, 0.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui_rect_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui_rect_bg"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui_rect_pipeline_layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui_rect_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(RectInstance::layout())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let initial_capacity = 512;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui_rect_instances"),
            size: (initial_capacity * std::mem::size_of::<RectInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            uniform_buffer,
            bind_group,
            instance_buffer,
            instance_capacity: initial_capacity,
            instances: Vec::with_capacity(initial_capacity),
        }
    }

    /// Limpia las instancias acumuladas al inicio de cada frame.
    pub fn clear(&mut self) {
        self.instances.clear();
    }

    /// Número de instancias acumuladas hasta ahora (usado para separar capa base y overlays).
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// Añade un rectángulo sólido con esquinas rectas (sin redondeo).
    pub fn push_rect(&mut self, rect: Rect, fill: Rgba8, _radius: f32) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let col = fill.to_linear();
        self.instances.push(RectInstance {
            pos: [rect.x, rect.y],
            size: [rect.w, rect.h],
            color_start: col,
            color_end: col,
            border_color: [0.0, 0.0, 0.0, 0.0],
            params: [0.0, 0.0, 0.0, 0.0],
        });
    }

    /// Añade una tarjeta o botón con fondo y borde hairline de esquinas rectas.
    pub fn push_card(
        &mut self,
        rect: Rect,
        fill: Rgba8,
        border: Rgba8,
        border_width: f32,
        _radius: f32,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let col = fill.to_linear();
        self.instances.push(RectInstance {
            pos: [rect.x, rect.y],
            size: [rect.w, rect.h],
            color_start: col,
            color_end: col,
            border_color: border.to_linear(),
            params: [0.0, border_width, 0.0, 0.0],
        });
    }

    /// Añade un rectángulo con degradado lineal horizontal o vertical (esquinas rectas).
    pub fn push_gradient_rect(
        &mut self,
        rect: Rect,
        start: Rgba8,
        end: Rgba8,
        vertical: bool,
        _radius: f32,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        self.instances.push(RectInstance {
            pos: [rect.x, rect.y],
            size: [rect.w, rect.h],
            color_start: start.to_linear(),
            color_end: end.to_linear(),
            border_color: [0.0, 0.0, 0.0, 0.0],
            params: [0.0, 0.0, if vertical { 1.0 } else { 0.0 }, 0.0],
        });
    }

    /// Dibuja un botón rectangular reutilizable con estado activo y hover.
    #[allow(clippy::too_many_arguments)]
    pub fn push_pill(
        &mut self,
        rect: Rect,
        active: bool,
        accent: Rgba8,
        hovered: bool,
        theme: &crate::ui::Theme,
        border_width: f32,
        _pill_radius: f32,
    ) {
        if rect.w <= 0.0 {
            return;
        }
        let fill = if hovered {
            theme.bg_panel_hover
        } else if active {
            theme.bg_panel
        } else {
            theme.bg_surface
        };
        let border = if hovered {
            accent.with_alpha(185)
        } else if active {
            accent.with_alpha(115)
        } else {
            theme.border
        };
        self.push_card(rect, fill, border, border_width, 0.0);
    }

    /// Sube los uniforms de pantalla y todas las instancias a la GPU.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, width: f32, height: f32) {
        queue.write_buffer(
            &self.uniform_buffer,
            0,
            bytemuck::bytes_of(&ScreenUniforms {
                screen_size: [width, height],
                _pad: [0.0, 0.0],
            }),
        );

        if self.instances.is_empty() {
            return;
        }

        if self.instances.len() > self.instance_capacity {
            self.instance_capacity = self.instances.len().next_power_of_two();
            self.instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ui_rect_instances"),
                size: (self.instance_capacity * std::mem::size_of::<RectInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }

        queue.write_buffer(
            &self.instance_buffer,
            0,
            bytemuck::cast_slice(&self.instances),
        );
    }

    /// Emite el draw call instanciado para un rango concreto (capa base u overlay).
    pub fn render_range<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, range: Range<u32>) {
        if range.start >= range.end {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
        pass.draw(0..6, range);
    }
}
