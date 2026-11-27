//! Paleta de colores y métricas visuales del editor.
//!
//! Define el tema oscuro de alto contraste ([`Theme`]) usando nombres semánticos claros
//! (fondos, bordes, texto, acentos y métricas tipográficas en píxeles lógicos).

use crate::ui::color::Rgba8;

/// Configuración visual global del editor y de la pantalla de bienvenida.
///
/// Todas las medidas numéricas (`*_font_size`, `*_height`, `bento_gap`, etc.) están expresadas
/// en **píxeles lógicos** y se multiplican por `scale_factor` durante el cálculo de layout.
pub struct Theme {
    // ── Superficies y fondos ────────────────────────────────────────────────
    /// Fondo base de la ventana visible en los huecos entre paneles.
    pub bg_canvas: Rgba8,
    /// Fondo del área principal de edición de código.
    pub bg_editor: Rgba8,
    /// Fondo del panel de terminal integrada.
    pub bg_terminal: Rgba8,
    /// Fondo de paneles laterales y tarjetas secundarias.
    pub bg_surface: Rgba8,
    /// Fondo ligeramente elevado para cabeceras, barras y tarjetas destacadas.
    pub bg_elevated: Rgba8,
    /// Fondo de elementos activos, botones pulsables y filas seleccionadas.
    pub bg_panel: Rgba8,
    /// Fondo al pasar el cursor (hover) sobre botones y filas interactivas.
    pub bg_panel_hover: Rgba8,

    // ── Bordes (hairlines de 1px) ───────────────────────────────────────────
    /// Borde estándar de tarjetas y botones.
    pub border: Rgba8,
    /// Separador sutil interno (líneas divisoras y gutter).
    pub border_subtle: Rgba8,
    /// Borde destacado cuando el editor o el buscador tienen el foco.
    pub border_focus_editor: Rgba8,
    /// Borde destacado cuando la terminal tiene el foco.
    pub border_focus_terminal: Rgba8,

    // ── Texto y tipografía ──────────────────────────────────────────────────
    /// Blanco puro para títulos, nombres de archivo y texto resaltado.
    pub text_primary: Rgba8,
    /// Color principal de alto contraste para el código fuente.
    pub text_code: Rgba8,
    /// Gris medio para metadatos, rutas y etiquetas secundarias.
    pub text_secondary: Rgba8,
    /// Gris atenuado para comentarios, placeholders y números de línea inactivos.
    pub text_muted: Rgba8,
    /// Gris plateado para operadores y puntuación en sintaxis.
    pub text_operator: Rgba8,

    // ── Acentos semánticos (UI y sintaxis) ──────────────────────────────────
    /// Índigo principal (selección, acentos primarios).
    pub accent_primary: Rgba8,
    /// Violeta suave para detalles decorativos.
    pub accent_purple: Rgba8,
    /// Magenta para palabras clave (`keyword`) en sintaxis.
    pub accent_magenta: Rgba8,
    /// Cian brillante para funciones, métodos y foco de terminal.
    pub accent_cyan: Rgba8,
    /// Verde menta para strings y estado guardado/listo.
    pub accent_green: Rgba8,
    /// Ámbar/naranja para cursor, indicador de modificado y números.
    pub accent_orange: Rgba8,
    /// Amarillo dorado para tipos, línea activa y coincidencias.
    pub accent_yellow: Rgba8,
    /// Rojo coral para errores y alertas.
    pub accent_red: Rgba8,

    // ── Capas translúcidas del editor ───────────────────────────────────────
    /// Fondo de la línea donde está el cursor.
    pub active_line_bg: Rgba8,
    /// Fondo de selección de texto.
    pub selection_bg: Rgba8,
    /// Fondo de coincidencias secundarias de `Ctrl+F`.
    pub search_match_bg: Rgba8,
    /// Fondo de la coincidencia actual de `Ctrl+F`.
    pub search_current_bg: Rgba8,
    /// Velo oscuro detrás de modales flotantes (`Ctrl+P`).
    pub modal_scrim: Rgba8,

    // ── Métricas tipográficas y de layout (en píxeles lógicos) ──────────────
    pub title_font_size: f32,
    pub title_line_height: f32,
    pub code_font_size: f32,
    pub code_line_height: f32,
    pub term_font_size: f32,
    pub term_line_height: f32,
    pub ui_font_size: f32,
    pub ui_line_height: f32,
    pub small_font_size: f32,
    pub small_line_height: f32,

    pub bento_gap: f32,
    pub outer_padding: f32,
    pub top_bar_height: f32,
    pub bottom_bar_height: f32,
    pub sidebar_width: f32,
    pub tab_width: usize,
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark(false)
    }
}

impl Theme {
    /// Crea la paleta oscura predeterminada.
    ///
    /// Si `transparent` es `true`, reduce ligeramente la opacidad de los fondos para
    /// integrarse con compositores Wayland/X11 con desenfoque o transparencia.
    pub fn dark(transparent: bool) -> Self {
        let orange = Rgba8::hex(0xFF7B1C);
        let yellow = Rgba8::hex(0xFFD13B);
        let primary = Rgba8::hex(0x6366F1);
        let cyan = Rgba8::hex(0x00D2FF);
        let bg_alpha = if transparent { 210 } else { 255 };
        let card_alpha = if transparent { 232 } else { 255 };

        Self {
            bg_canvas: Rgba8::hex(0x04050A).with_alpha(bg_alpha),
            bg_editor: Rgba8::hex(0x0A0B12).with_alpha(card_alpha),
            bg_terminal: Rgba8::hex(0x080A11).with_alpha(card_alpha),
            bg_surface: Rgba8::hex(0x0E1019).with_alpha(card_alpha),
            bg_elevated: Rgba8::hex(0x131521).with_alpha(card_alpha),
            bg_panel: Rgba8::hex(0x1B1D2D),
            bg_panel_hover: Rgba8::hex(0x25283D),

            border: Rgba8::new(255, 255, 255, 26),
            border_subtle: Rgba8::new(255, 255, 255, 14),
            border_focus_editor: primary.with_alpha(190),
            border_focus_terminal: cyan.with_alpha(170),

            text_primary: Rgba8::hex(0xFFFFFF),
            text_code: Rgba8::hex(0xECEEF2),
            text_secondary: Rgba8::hex(0xA1A1AA),
            text_muted: Rgba8::hex(0x71717A),
            text_operator: Rgba8::hex(0x9EA4B0),

            accent_primary: primary,
            accent_purple: Rgba8::hex(0x7B2CBF),
            accent_magenta: Rgba8::hex(0xC81DF5),
            accent_cyan: cyan,
            accent_green: Rgba8::hex(0x14F1C9),
            accent_orange: orange,
            accent_yellow: yellow,
            accent_red: Rgba8::hex(0xFF4D6D),

            active_line_bg: Rgba8::new(99, 102, 241, 22),
            selection_bg: primary.with_alpha(86),
            search_match_bg: yellow.with_alpha(55),
            search_current_bg: orange.with_alpha(135),
            modal_scrim: Rgba8::new(4, 5, 10, 195),

            title_font_size: 26.0,
            title_line_height: 34.0,
            code_font_size: 18.0,
            code_line_height: 26.0,
            term_font_size: 16.0,
            term_line_height: 22.0,
            ui_font_size: 16.0,
            ui_line_height: 23.0,
            small_font_size: 14.0,
            small_line_height: 20.0,

            bento_gap: 6.0,
            outer_padding: 6.0,
            top_bar_height: 50.0,
            bottom_bar_height: 52.0,
            sidebar_width: 280.0,
            tab_width: 4,
        }
    }
}
