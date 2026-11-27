//! Primitivas geométricas y de color compartidas por toda la interfaz.
//!
//! Mantiene la conversión exacta de sRGB (8 bits) a espacio lineal para shaders WGPU,
//! así como el rectángulo [`Rect`] en píxeles físicos usado para hit-testing y renderizado.

use glyphon::Color as GlyphonColor;

/// Color sRGB de 8 bits por canal con conversión exacta a espacio lineal para WGPU
/// y a [`glyphon::Color`] para renderizado de texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    /// Crea un color a partir de componentes RGBA explícitos (`0..=255`).
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Crea un color opaco a partir de un literal hexadecimal `0xRRGGBB`.
    pub const fn hex(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as u8,
            g: ((rgb >> 8) & 0xFF) as u8,
            b: (rgb & 0xFF) as u8,
            a: 255,
        }
    }

    /// Devuelve una copia del color con un canal alfa distinto.
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Convierte sRGB (`0..255`) a float lineal (`0.0..1.0`) para superficies sRGB de WGPU.
    #[inline]
    pub fn to_linear(self) -> [f32; 4] {
        [
            srgb_channel_to_linear(self.r),
            srgb_channel_to_linear(self.g),
            srgb_channel_to_linear(self.b),
            self.a as f32 / 255.0,
        ]
    }

    /// Convierte el color al tipo [`wgpu::Color`] para `LoadOp::Clear`.
    #[inline]
    pub fn to_wgpu_color(self) -> wgpu::Color {
        let [r, g, b, a] = self.to_linear();
        wgpu::Color {
            r: r as f64,
            g: g as f64,
            b: b as f64,
            a: a as f64,
        }
    }

    /// Convierte el color al tipo nativo usado por `glyphon`.
    #[inline]
    pub const fn to_glyphon(self) -> GlyphonColor {
        GlyphonColor::rgba(self.r, self.g, self.b, self.a)
    }
}

/// Curva estándar IEC 61966-2-1 de decodificación sRGB a lineal.
#[inline]
fn srgb_channel_to_linear(c: u8) -> f32 {
    let x = c as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Rectángulo en píxeles físicos (`x`, `y` en esquina superior izquierda).
///
/// Se usa de manera uniforme para:
/// - Calcular la ubicación de cada panel y botón en [`crate::ui::layout`].
/// - Detectar clics y hover del ratón en [`crate::app::mouse`].
/// - Emitir instancias GPU en [`crate::renderer::rects::RectRenderer`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Crea un rectángulo con posición `(x, y)` y dimensiones `(w, h)`.
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Coordenada X del borde derecho (`x + w`).
    #[inline]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    /// Coordenada Y del borde inferior (`y + h`).
    #[inline]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    /// Devuelve `true` si el punto `(px, py)` cae dentro del rectángulo (y su área es positiva).
    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && px >= self.x
            && px <= self.right()
            && py >= self.y
            && py <= self.bottom()
    }
}
