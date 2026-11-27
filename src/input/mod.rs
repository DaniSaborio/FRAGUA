//! Enrutamiento de entrada de teclado (`input`).
//!
//! Separa limpiamente la lógica de atajos y escritura por pantalla:
//! - [`welcome`]: Teclado en la pantalla de bienvenida (navegación de proyectos y barra de ruta).
//! - [`editor`]: Teclado en la vista del editor (modal `Ctrl+P`, atajos globales,
//!   terminal integrada, barra superior `Ctrl+F` y edición de código).

pub mod editor;
pub mod welcome;

use std::path::PathBuf;

pub use editor::handle_editor_key_event;
pub use welcome::{WelcomeOutcome, handle_welcome_key_event};

/// Panel activo que recibe el teclado dentro de la vista del editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    /// Editor principal de código (o su barra superior `Ctrl+F`).
    Editor,
    /// Terminal PTY integrada a la derecha.
    Terminal,
}

/// Resultado de procesar una tecla en la vista del editor que requiere acción de `App`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputOutcome {
    /// La tecla no produjo cambios.
    Ignored,
    /// Cambió el estado visual y se debe redibujar.
    Redraw,
    /// Cambió la visibilidad de paneles y se debe sincronizar el tamaño de la terminal.
    LayoutChanged,
    /// Abrir el buscador fuzzy de archivos (`Ctrl+P`).
    OpenFinder,
    /// Cerrar el buscador fuzzy (`Esc`).
    CloseFinder,
    /// Abrir un archivo concreto seleccionado desde `Ctrl+P`.
    OpenFile(PathBuf),
    /// El documento actual se guardó en disco (`Ctrl+S`).
    Saved,
    /// Solicitar autocompletado LSP (`Ctrl+Space`).
    LspTriggerCompletion,
    /// Aceptar la sugerencia seleccionada del popup de autocompletado (`Enter` / `Tab`).
    LspAcceptCompletion,
    /// Mostrar documentación flotante LSP (`Ctrl+K`).
    LspHover,
    /// Ir a la definición del símbolo bajo el cursor (`F12`).
    LspGotoDefinition,
    /// Regresar a la ubicación anterior tras un salto de definición (`Alt+Backspace`).
    LspJumpBack,
    /// Saltar al siguiente diagnóstico LSP (`F8`).
    LspNextDiagnostic,
    /// Saltar al diagnóstico LSP anterior (`Shift+F8`).
    LspPrevDiagnostic,
    /// Reiniciar el servidor LSP del lenguaje actual (`Ctrl+Shift+L`).
    LspRestart,
    /// Abrir o cerrar el Gestor de Servidores LSP (`Ctrl+L`).
    OpenLspManager,
    /// Cerrar el Gestor de Servidores LSP (`Esc`).
    CloseLspManager,
    /// Iniciar o reiniciar el servidor seleccionado en el Gestor LSP.
    LspManagerStartSelected,
    /// Detener el servidor seleccionado en el Gestor LSP.
    LspManagerStopSelected,
    /// Habilitar o deshabilitar el servidor seleccionado en el Gestor LSP.
    LspManagerToggleSelected,
    /// Alternar entre binarios candidatos detectados para el servidor seleccionado.
    LspManagerCycleCandidate,
    /// Entrar en edición del comando personalizado del servidor seleccionado.
    LspManagerEditCommand,
    /// Aplicar el comando personalizado escrito en el Gestor LSP.
    LspManagerApplyCommand,
    /// Lanzar el comando de instalación del servidor seleccionado en la terminal integrada.
    LspManagerInstallSelected,
    /// Re-escanear ejecutables LSP instalados en el sistema (`F5`).
    LspManagerRescan,
    /// Acercar el zoom global de la GUI (`Ctrl++` / `Ctrl+=`).
    ZoomIn,
    /// Alejar el zoom global de la GUI (`Ctrl+-`).
    ZoomOut,
    /// Restaurar el zoom predeterminado de la GUI (`Ctrl+0`).
    ZoomReset,
    /// Volver a la pantalla de bienvenida (`Ctrl+Shift+O`).
    OpenWelcome,
    /// Cerrar la aplicación (`Ctrl+Q`).
    Quit,
}
