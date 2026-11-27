// Shader instanciado para rectángulos con esquinas rectas (90°), bordes hairline y degradados lineales.
//
// Cada instancia de `RectInstance` se dibuja con 6 vértices (dos triángulos) sin vertex buffer
// geométrico: el vertex shader genera el quad unitario en pantalla y el fragment shader evalúa
// la caja recta con borde integrado en un solo draw call.

struct Uniforms {
    screen_size: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) rect_size: vec2<f32>,
    @location(2) color_start: vec4<f32>,
    @location(3) color_end: vec4<f32>,
    @location(4) border_color: vec4<f32>,
    @location(5) params: vec4<f32>, // x: corner_radius, y: border_width, z: grad_vertical, w: unused
};

struct InstanceInput {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color_start: vec4<f32>,
    @location(3) color_end: vec4<f32>,
    @location(4) border_color: vec4<f32>,
    @location(5) params: vec4<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) v_idx: u32,
    inst: InstanceInput,
) -> VertexOutput {
    // 6 vértices formando dos triángulos de un quad unitario [0..1]
    var uv = vec2<f32>(0.0, 0.0);
    switch v_idx {
        case 0u: { uv = vec2<f32>(0.0, 0.0); }
        case 1u: { uv = vec2<f32>(1.0, 0.0); }
        case 2u: { uv = vec2<f32>(0.0, 1.0); }
        case 3u: { uv = vec2<f32>(1.0, 0.0); }
        case 4u: { uv = vec2<f32>(1.0, 1.0); }
        default: { uv = vec2<f32>(0.0, 1.0); }
    }

    let pixel_pos = inst.pos + uv * inst.size;
    let ndc_x = (pixel_pos.x / max(uniforms.screen_size.x, 1.0)) * 2.0 - 1.0;
    let ndc_y = 1.0 - (pixel_pos.y / max(uniforms.screen_size.y, 1.0)) * 2.0;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.local_pos = uv * inst.size;
    out.rect_size = inst.size;
    out.color_start = inst.color_start;
    out.color_end = inst.color_end;
    out.border_color = inst.border_color;
    out.params = inst.params;
    return out;
}

fn box_sdf(p: vec2<f32>, half_size: vec2<f32>) -> f32 {
    let q = abs(p) - half_size;
    return max(q.x, q.y);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let half_size = in.rect_size * 0.5;
    let p = in.local_pos - half_size;
    let border_w = in.params.y;
    let grad_vertical = in.params.z;

    let dist = box_sdf(p, half_size);
    if dist > 0.0 {
        discard;
    }

    let t = select(
        clamp(in.local_pos.x / max(in.rect_size.x, 1.0), 0.0, 1.0),
        clamp(in.local_pos.y / max(in.rect_size.y, 1.0), 0.0, 1.0),
        grad_vertical > 0.5
    );
    var col = mix(in.color_start, in.color_end, t);

    // Borde hairline recto (90°) integrado en el mismo draw call instanciado
    if border_w > 0.0 && in.border_color.a > 0.001 {
        let inner_dist = dist + border_w;
        if inner_dist >= 0.0 {
            let blended_rgb = mix(col.rgb, in.border_color.rgb, in.border_color.a);
            let blended_a = max(col.a, in.border_color.a);
            col = vec4<f32>(blended_rgb, blended_a);
        }
    }

    return col;
}
