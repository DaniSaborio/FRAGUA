//! Capa de diseño visual y geometría de interfaz (`ui`).
//!
//! Este módulo centraliza todo lo necesario para describir *cómo se ve* y *dónde se ubica*
//! cada elemento en pantalla, sin depender del renderizador WGPU:
//! - [`color`]: Tipos base [`Rgba8`] y [`Rect`] con conversiones a espacio lineal y `glyphon`.
//! - [`theme`]: Paleta de colores oscura, tipografía y constantes de espaciado ([`Theme`]).
//! - [`layout`]: Cálculo geométrico responsivo tanto para el editor ([`EditorLayout`])
//!   como para la pantalla de bienvenida ([`WelcomeLayout`]).

pub mod color;
pub mod layout;
pub mod theme;

pub use color::{Rect, Rgba8};
pub use layout::{EditorLayout, WelcomeLayout};
pub use theme::Theme;
