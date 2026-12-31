//! # Fragua — Editor de código nativo acelerado por GPU
//!
//! Punto de entrada de la aplicación. Parsea argumentos CLI (`--transparent` y una ruta
//! opcional de archivo o carpeta) y arranca el event loop reactivo de `winit`.
//!
//! ## Mapa de la Arquitectura (dónde está cada cosa)
//!
//! - [`app`]: Estado principal ([`app::App`]), pantalla de bienvenida ([`app::welcome`])
//!   y manejo de ratón/hit-testing ([`app::mouse`]).
//! - [`ui`]: Primitivas geométricas y color ([`ui::color`]), paleta oscura ([`ui::theme`])
//!   y motor de layout responsivo para Editor y Bienvenida ([`ui::layout`]).
//! - [`editor`]: Buffer `Rope`, apertura/guardado, cursor, selección, portapapeles,
//!   historial Undo/Redo ([`editor::history`]) y búsqueda `Ctrl+F` ([`editor::search`]).
//! - [`input`]: Enrutamiento de teclado separado por pantalla ([`input::welcome`], [`input::editor`]).
//! - [`workspace`]: Explorador lateral asíncrono ([`workspace::explorer`]) y buscador fuzzy
//!   `Ctrl+P` ([`workspace::finder`]).
//! - [`syntax`]: Resaltado sintáctico al vuelo con `tree-sitter-highlight`.
//! - [`diagnostics`]: Consejos de error en vivo (`tree-sitter` + enriquecimiento LSP).
//! - [`lsp`]: Cliente LSP nativo JSON-RPC 2.0 sobre stdio (`lsp::client`, `lsp::protocol`)
//!   y modal interactivo Gestor de Servidores (`lsp::manager_ui`).
//! - [`terminal`]: Terminal PTY nativa Linux ([`terminal::pty`]), emulador VT100/ANSI
//!   ([`terminal::ansi`]) y logotipo de arranque ForgeSH ([`terminal::banner`]).
//! - [`renderer`]: Inicialización WGPU (Vulkan + WGSL), shader de rectángulos
//!   ([`renderer::rects`]), construcción de escenas ([`renderer::scene`],
//!   [`renderer::welcome_scene`]) y capa tipográfica `glyphon` ([`renderer::text`]).

mod app;
mod diagnostics;
mod editor;
mod input;
mod lsp;
mod renderer;
mod syntax;
mod terminal;
mod ui;
mod workspace;

use std::env;
use std::path::PathBuf;

use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::App;
use crate::workspace::AppEvent;

fn main() {
    let mut transparent = false;
    let mut shell_override: Option<String> = None;
    let mut path_arg: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--transparent" {
            transparent = true;
        } else if arg == "--shell" {
            if let Some(sh) = args.next() {
                shell_override = Some(sh);
            }
        } else if let Some(sh) = arg.strip_prefix("--shell=") {
            if !sh.trim().is_empty() {
                shell_override = Some(sh.to_string());
            }
        } else if path_arg.is_none() {
            path_arg = Some(PathBuf::from(arg));
        }
    }

    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("No se pudo inicializar el event loop de winit");
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let mut app = App::new(proxy, path_arg, cwd, transparent, shell_override);
    event_loop
        .run_app(&mut app)
        .expect("Error en el event loop principal");
}
