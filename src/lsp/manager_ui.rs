//! Estado del modal interactivo del Gestor de Servidores LSP (`lsp::manager_ui`).
//!
//! Permite inspeccionar todos los servidores LSP soportados por Fragua, ver cuáles
//! están instalados o en ejecución, iniciarlos/reiniciarlos/detenerlos, deshabilitarlos
//! por sesión, cambiar entre binarios candidatos, definir un comando personalizado o
//! lanzar su instalación en la terminal integrada.

use std::path::PathBuf;

use crate::lsp::client::LspServerKind;

/// Estado operativo de una familia de servidor LSP dentro del gestor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspServerRowState {
    /// El proceso está corriendo y respondió `initialize`.
    Running,
    /// El proceso arrancó y está completando el handshake `initialize`.
    Starting,
    /// Hay al menos un ejecutable instalado en el sistema, listo para iniciar bajo demanda.
    Available,
    /// El usuario deshabilitó manualmente este servidor durante la sesión actual.
    Disabled,
    /// El servidor falló al arrancar o terminó inesperadamente.
    Failed(String),
    /// No se detectó ningún binario compatible en proyecto local, `$PATH` ni rutas de usuario.
    Missing,
}

impl LspServerRowState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Running => "Activo",
            Self::Starting => "Iniciando",
            Self::Available => "Disponible",
            Self::Disabled => "Deshabilitado",
            Self::Failed(_) => "Error",
            Self::Missing => "No instalado",
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Running | Self::Starting)
    }
}

/// Instantánea inmutable de una fila en el Gestor de Servidores LSP.
#[derive(Debug, Clone)]
pub struct LspServerRow {
    pub kind: LspServerKind,
    pub state: LspServerRowState,
    /// `true` si este servidor corresponde al lenguaje del archivo abierto actualmente.
    pub is_current_language: bool,
    /// Nombre del servidor activo o del binario detectado principal.
    pub server_name: String,
    /// Línea de comando efectiva (binario + argumentos).
    pub command_line: String,
    /// Ruta completa al ejecutable detectado/activo si existe.
    pub resolved_path: Option<PathBuf>,
    /// PID del proceso hijo si el servidor está en ejecución.
    pub pid: Option<u32>,
    /// Cantidad de binarios candidatos distintos detectados en el sistema.
    pub detected_count: usize,
    /// Índice del candidato seleccionado actualmente (0-based).
    pub selected_candidate: usize,
    /// Comando personalizado configurado desde el gestor (si aplica).
    pub custom_command: Option<String>,
    /// Cantidad de diagnósticos publicados actualmente para esta familia (si aplica).
    pub diagnostic_count: usize,
}

/// Estado interactivo del modal flotante "Gestor de Servidores LSP" (`Ctrl+L` o botón `[LSP]`).
#[derive(Debug, Clone)]
pub struct LspServerModal {
    /// Índice seleccionado dentro de `LspServerKind::ALL`.
    pub selected: usize,
    /// Si `true`, el teclado escribe en el campo de comando personalizado del servidor seleccionado.
    pub editing_command: bool,
    /// Texto actual del campo de comando personalizado.
    pub command_input: String,
    /// Mensaje de feedback temporal dentro del pie del modal.
    pub status_message: Option<String>,
}

impl LspServerModal {
    /// Abre el gestor enfocando la familia de servidor del archivo activo (si existe).
    pub fn open_for(active_kind: Option<LspServerKind>) -> Self {
        let selected = active_kind
            .and_then(|k| LspServerKind::ALL.iter().position(|&item| item == k))
            .unwrap_or(0);
        Self {
            selected,
            editing_command: false,
            command_input: String::new(),
            status_message: None,
        }
    }

    pub fn selected_kind(&self) -> LspServerKind {
        LspServerKind::ALL
            .get(self.selected)
            .copied()
            .unwrap_or(LspServerKind::Rust)
    }

    pub fn select(&mut self, index: usize) {
        if index < LspServerKind::ALL.len() {
            if self.selected != index {
                self.selected = index;
                self.editing_command = false;
                self.command_input.clear();
            }
        }
    }

    pub fn move_up(&mut self) {
        let len = LspServerKind::ALL.len();
        if len == 0 {
            return;
        }
        self.selected = if self.selected == 0 {
            len - 1
        } else {
            self.selected - 1
        };
        self.editing_command = false;
        self.command_input.clear();
    }

    pub fn move_down(&mut self) {
        let len = LspServerKind::ALL.len();
        if len == 0 {
            return;
        }
        self.selected = (self.selected + 1) % len;
        self.editing_command = false;
        self.command_input.clear();
    }

    pub fn begin_edit_command(&mut self, initial: String) {
        self.editing_command = true;
        self.command_input = initial;
        self.status_message = Some(
            "Escribe comando + args (vacío para automático) · Enter aplicar · Esc cancelar".into(),
        );
    }

    pub fn cancel_edit_command(&mut self) {
        self.editing_command = false;
        self.command_input.clear();
        self.status_message = None;
    }

    pub fn push_command_str(&mut self, s: &str) {
        for ch in s.chars() {
            if !ch.is_control() {
                self.command_input.push(ch);
            }
        }
    }

    pub fn pop_command_char(&mut self) {
        self.command_input.pop();
    }
}
