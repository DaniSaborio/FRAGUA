//! Gestión de archivos del workspace y eventos asíncronos de fondo (`workspace`).
//!
//! - [`AppEvent`]: Eventos internos que los hilos secundarios envían al `EventLoop` de `winit`
//!   para despertar el repintado sin polling ni bloqueo.
//! - [`FileEntry`]: Representación ligera de un archivo descubierto en el proyecto.
//! - [`explorer`]: Escáner del panel lateral de archivos ([`WorkspaceExplorer`]).
//! - [`finder`]: Buscador fuzzy efímero (`Ctrl+P`) basado en `ignore` + `nucleo-matcher` ([`FuzzyFinder`]).

pub mod explorer;
pub mod finder;
pub mod grep;

use std::path::PathBuf;

pub use explorer::WorkspaceExplorer;
pub use finder::FuzzyFinder;
pub use grep::GlobalSearch;

/// Entrada descubierta en el workspace (ruta relativa para mostrar + absoluta para abrir).
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub display: String,
    pub path: PathBuf,
}

/// Evento enviado al event loop de `winit` desde hilos de fondo cuando hay datos listos.
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// El buscador `Ctrl+P` recibió un nuevo lote de archivos o terminó el escaneo.
    FinderUpdated,
    /// El buscador global `Ctrl+Shift+F` recibió un lote de coincidencias o terminó.
    GlobalSearchUpdated,
    /// El explorador lateral terminó de listar los archivos del proyecto actual.
    WorkspaceUpdated,
    /// El lector del PTY recibió nueva salida de la terminal integrada.
    TerminalOutput,
    /// El escáner de la pantalla de bienvenida terminó de detectar proyectos locales.
    WelcomeProjectsUpdated,
    /// Un selector gráfico del sistema (`zenity` / `kdialog`) devolvió una ruta o fue cancelado.
    DialogResult(Option<PathBuf>),
    /// Un servidor LSP recibió diagnósticos, autocompletado, hover o definición.
    LspUpdated,
}
