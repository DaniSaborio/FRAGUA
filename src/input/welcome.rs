//! Manejo de teclado en la pantalla de bienvenida (`input::welcome`).
//!
//! Soporta dos focos principales:
//! - [`WelcomeFocus::ProjectList`]: navegación con `↑`/`↓` y `Enter` para abrir proyectos.
//! - [`WelcomeFocus::PathInput`]: escritura manual de ruta, `Ctrl+V` para pegar y `Enter` para abrir.

use std::path::PathBuf;

use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::app::welcome::{WelcomeFocus, WelcomeState};

/// Acción de alto nivel producida por una tecla en la pantalla de bienvenida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WelcomeOutcome {
    Ignored,
    Redraw,
    /// Abrir un proyecto (carpeta) o archivo en el editor.
    OpenTarget(PathBuf),
    /// Abrir el selector nativo de carpetas.
    BrowseDirectory,
    /// Abrir el selector nativo de archivos.
    BrowseFile,
    /// Abrir un archivo nuevo en blanco dentro del editor.
    NewFile,
    /// Volver a la sesión de editor ya abierta (si existe).
    ReturnToEditor,
    /// Acercar el zoom global de la GUI (`Ctrl++` / `Ctrl+=`).
    ZoomIn,
    /// Alejar el zoom global de la GUI (`Ctrl+-`).
    ZoomOut,
    /// Restaurar el zoom predeterminado de la GUI (`Ctrl+0`).
    ZoomReset,
    /// Cerrar la aplicación.
    Quit,
}

/// Procesa un evento de teclado mientras la pantalla de bienvenida está activa.
pub fn handle_welcome_key_event(
    event: &KeyEvent,
    modifiers: ModifiersState,
    welcome: &mut WelcomeState,
    can_return_to_editor: bool,
    visible_rows: usize,
    clipboard_text: impl FnOnce() -> Option<String>,
) -> WelcomeOutcome {
    if event.state != ElementState::Pressed {
        return WelcomeOutcome::Ignored;
    }

    let ctrl = modifiers.control_key();
    let alt = modifiers.alt_key();

    // Atajos globales de la pantalla de bienvenida.
    if ctrl && !alt {
        if let Key::Character(c) = &event.logical_key {
            match c.to_ascii_lowercase().as_str() {
                "+" | "=" => return WelcomeOutcome::ZoomIn,
                "-" | "_" => return WelcomeOutcome::ZoomOut,
                "0" => return WelcomeOutcome::ZoomReset,
                "q" => return WelcomeOutcome::Quit,
                "o" => {
                    return if modifiers.shift_key() {
                        WelcomeOutcome::BrowseFile
                    } else {
                        WelcomeOutcome::BrowseDirectory
                    };
                }
                "n" => return WelcomeOutcome::NewFile,
                "l" => {
                    welcome.focus = WelcomeFocus::PathInput;
                    welcome.status_message = None;
                    return WelcomeOutcome::Redraw;
                }
                "v" if welcome.focus == WelcomeFocus::PathInput => {
                    if let Some(txt) = clipboard_text() {
                        let clean = txt.lines().next().unwrap_or("").trim();
                        if !clean.is_empty() {
                            welcome.path_input.push_str(clean);
                            welcome.status_message = None;
                            return WelcomeOutcome::Redraw;
                        }
                    }
                    return WelcomeOutcome::Ignored;
                }
                _ => {}
            }
        }
    }

    match &event.logical_key {
        Key::Named(NamedKey::Tab) => {
            welcome.focus = match welcome.focus {
                WelcomeFocus::ProjectList => WelcomeFocus::PathInput,
                WelcomeFocus::PathInput => WelcomeFocus::ProjectList,
            };
            welcome.status_message = None;
            return WelcomeOutcome::Redraw;
        }
        Key::Named(NamedKey::Escape) => {
            if welcome.focus == WelcomeFocus::PathInput {
                welcome.focus = WelcomeFocus::ProjectList;
                welcome.status_message = None;
                return WelcomeOutcome::Redraw;
            }
            if can_return_to_editor {
                return WelcomeOutcome::ReturnToEditor;
            }
            return WelcomeOutcome::Ignored;
        }
        _ => {}
    }

    match welcome.focus {
        WelcomeFocus::PathInput => match &event.logical_key {
            Key::Named(NamedKey::Enter) => match welcome.resolve_typed_path() {
                Ok(path) => WelcomeOutcome::OpenTarget(path),
                Err(msg) => {
                    welcome.status_message = Some(msg);
                    WelcomeOutcome::Redraw
                }
            },
            Key::Named(NamedKey::Backspace) => {
                welcome.path_input.pop();
                welcome.status_message = None;
                WelcomeOutcome::Redraw
            }
            _ => {
                if !ctrl && !alt {
                    if let Some(txt) = &event.text {
                        let mut added = false;
                        for ch in txt.chars() {
                            if !ch.is_control() {
                                welcome.path_input.push(ch);
                                added = true;
                            }
                        }
                        if added {
                            welcome.status_message = None;
                            return WelcomeOutcome::Redraw;
                        }
                    }
                }
                WelcomeOutcome::Ignored
            }
        },
        WelcomeFocus::ProjectList => match &event.logical_key {
            Key::Named(NamedKey::ArrowUp) => {
                welcome.move_up();
                WelcomeOutcome::Redraw
            }
            Key::Named(NamedKey::ArrowDown) => {
                welcome.move_down(visible_rows);
                WelcomeOutcome::Redraw
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(path) = welcome.selected_project_path() {
                    WelcomeOutcome::OpenTarget(path)
                } else {
                    WelcomeOutcome::Ignored
                }
            }
            Key::Character(c) if !ctrl && !alt && (c == "/" || c == "~") => {
                welcome.focus = WelcomeFocus::PathInput;
                welcome.path_input.push_str(c.as_str());
                welcome.status_message = None;
                WelcomeOutcome::Redraw
            }
            _ => WelcomeOutcome::Ignored,
        },
    }
}
