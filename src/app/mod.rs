//! Estado principal de la aplicación y ciclo de vida `winit` (`app`).
//!
//! Coordina las dos pantallas de la aplicación ([`AppScreen::Welcome`] y [`AppScreen::Editor`]),
//! la transición entre proyectos, el despacho de eventos del sistema y la comunicación
//! con los hilos secundarios mediante [`AppEvent`].
//!
//! Submódulos:
//! - [`mouse`]: hit-testing, hover, clics y scroll del ratón.
//! - [`welcome`]: estado, escaneo de proyectos locales y diálogos nativos de la pantalla de inicio.

pub mod mouse;
pub mod welcome;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use crate::app::mouse::HoverTarget;
use crate::app::welcome::WelcomeState;
use crate::diagnostics::{SyntaxDiagnostics, adjacent_diagnostic, merge_diagnostics};
use crate::editor::{EditorState, apply_lsp_text_edits_to_string};
use crate::input::{
    FocusTarget, InputOutcome, WelcomeOutcome, handle_editor_key_event, handle_welcome_key_event,
};
use crate::lsp::client::LspServerKind;
use crate::lsp::protocol::{LspLocation, LspWorkspaceEdit};
use crate::lsp::{LspAction, LspManager, LspServerModal, LspStatusState, RenamePrompt};
use crate::renderer::{Renderer, UI_ZOOM_STEP};
use crate::renderer::welcome_scene::welcome_visible_project_rows;
use crate::terminal::TerminalState;
use crate::ui::Theme;
use crate::workspace::{AppEvent, FuzzyFinder, GlobalSearch, WorkspaceExplorer};

/// Pantalla actualmente visible en la ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppScreen {
    /// Pantalla de bienvenida para abrir proyectos, escribir rutas o crear un archivo.
    Welcome,
    /// Espacio de trabajo principal con buscador superior `Ctrl+F`, código, terminal y barra inferior.
    Editor,
}

/// Estado raíz de la aplicación que conecta interfaz, editor, terminal y renderizador GPU.
pub struct App {
    pub(crate) proxy: EventLoopProxy<AppEvent>,
    pub(crate) theme: Theme,
    pub(crate) screen: AppScreen,
    pub(crate) has_editor_session: bool,
    pub(crate) window_expanded_for_editor: bool,
    pub(crate) focus: FocusTarget,
    pub(crate) welcome: WelcomeState,
    pub(crate) editor: EditorState,
    pub(crate) terminal: TerminalState,
    pub(crate) explorer: WorkspaceExplorer,
    pub(crate) finder: Option<FuzzyFinder>,
    pub(crate) global_search: Option<GlobalSearch>,
    pub(crate) lsp: LspManager,
    pub(crate) lsp_modal: Option<LspServerModal>,
    pub(crate) syntax_diagnostics: SyntaxDiagnostics,
    pub(crate) jump_stack: Vec<(PathBuf, usize)>,
    pub(crate) renderer: Option<Renderer>,
    pub(crate) modifiers: ModifiersState,
    pub(crate) mouse_pos: PhysicalPosition<f64>,
    pub(crate) last_hover: HoverTarget,
    pub(crate) dragging_code: bool,
    pub(crate) dragging_terminal: bool,
    pub(crate) transparent: bool,
}

impl App {
    /// Construye la aplicación.
    ///
    /// - Si `cli_path` es `None`, arranca en la pantalla de bienvenida ([`AppScreen::Welcome`]).
    /// - Si `cli_path` apunta a un archivo o directorio, entra directo al editor ([`AppScreen::Editor`]).
    pub fn new(
        proxy: EventLoopProxy<AppEvent>,
        cli_path: Option<PathBuf>,
        cwd: PathBuf,
        transparent: bool,
        shell_override: Option<String>,
    ) -> Self {
        let theme = Theme::dark(transparent);
        let (screen, has_editor_session, initial_file, workspace_root) = match cli_path {
            Some(p) if p.is_dir() => {
                let root = fs::canonicalize(&p).unwrap_or(p);
                (AppScreen::Editor, true, None, root)
            }
            Some(p) => {
                let root = p
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(|parent| fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()))
                    .unwrap_or_else(|| cwd.clone());
                (AppScreen::Editor, true, Some(p), root)
            }
            None => (AppScreen::Welcome, false, None, cwd.clone()),
        };

        let wake_welcome = proxy.clone();
        let welcome = WelcomeState::new(cwd, move || {
            let _ = wake_welcome.send_event(AppEvent::WelcomeProjectsUpdated);
        });

        let mut editor = EditorState::new(initial_file);
        if screen == AppScreen::Editor && editor.file_path.is_none() {
            editor.status_notice =
                Some("Proyecto abierto · Usa el panel lateral o Ctrl+P para abrir un archivo".into());
        }

        let wake_explorer = proxy.clone();
        let mut explorer = WorkspaceExplorer::new(workspace_root.clone(), move || {
            let _ = wake_explorer.send_event(AppEvent::WorkspaceUpdated);
        });
        if let Some(open_path) = editor.file_path.as_deref() {
            explorer.reveal_path(open_path);
        }

        let wake_term = proxy.clone();
        let auto_spawn_term = screen == AppScreen::Editor;
        let terminal = TerminalState::new(
            workspace_root.clone(),
            56,
            26,
            auto_spawn_term,
            shell_override.as_deref(),
            move || {
                let _ = wake_term.send_event(AppEvent::TerminalOutput);
            },
        );

        let wake_lsp = proxy.clone();
        let mut lsp = LspManager::new(workspace_root, move || {
            let _ = wake_lsp.send_event(AppEvent::LspUpdated);
        });
        if screen == AppScreen::Editor && editor.file_path.is_some() {
            lsp.sync_open_document(
                editor.file_path.as_deref(),
                editor.language,
                editor.full_text(),
            );
        }

        let mut app = Self {
            proxy,
            theme,
            screen,
            has_editor_session,
            window_expanded_for_editor: screen == AppScreen::Editor,
            focus: FocusTarget::Editor,
            welcome,
            editor,
            terminal,
            explorer,
            finder: None,
            global_search: None,
            lsp,
            lsp_modal: None,
            syntax_diagnostics: SyntaxDiagnostics::new(),
            jump_stack: Vec::new(),
            renderer: None,
            modifiers: ModifiersState::empty(),
            mouse_pos: PhysicalPosition::new(0.0, 0.0),
            last_hover: HoverTarget::None,
            dragging_code: false,
            dragging_terminal: false,
            transparent,
        };
        if app.screen == AppScreen::Editor {
            app.refresh_diagnostics();
        }
        app
    }

    /// Actualiza el título nativo de la ventana según la pantalla y el archivo abierto.
    pub fn update_title(&self) {
        if let Some(renderer) = &self.renderer {
            let title = match self.screen {
                AppScreen::Welcome => "Fragua — Inicio".to_string(),
                AppScreen::Editor => {
                    let dirty = if self.editor.modified { " ●" } else { "" };
                    format!("Fragua — {}{dirty}", self.editor.display_filename())
                }
            };
            renderer.window.set_title(&title);
        }
    }

    pub fn request_redraw(&self) {
        if let Some(renderer) = &self.renderer {
            renderer.window.request_redraw();
        }
    }

    /// Ajusta las columnas y filas del PTY al espacio real de la tarjeta de terminal.
    pub fn sync_terminal_size(&mut self) {
        if let Some(renderer) = &self.renderer {
            let (cols, rows) = renderer.terminal_grid_size(&self.theme, &self.editor);
            self.terminal.resize(cols, rows);
        }
    }

    /// Abre un proyecto (directorio) o un archivo desde la pantalla de bienvenida.
    pub fn open_target(&mut self, target: PathBuf) {
        let canonical = fs::canonicalize(&target).unwrap_or(target);
        if canonical.is_dir() {
            let root = canonical;
            self.switch_workspace(root);
            self.editor.reset_empty_buffer(Some(
                "Proyecto abierto · Elige un archivo en el panel o pulsa Ctrl+P".into(),
            ));
        } else {
            let root = canonical
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| self.welcome.cwd.clone());
            if root != self.explorer.root || !self.has_editor_session {
                self.switch_workspace(root);
            } else {
                self.terminal.ensure_started();
            }
            self.editor.open_file(canonical.clone());
            self.explorer.reveal_path(&canonical);
        }

        self.sync_lsp_open();
        self.refresh_diagnostics();
        self.screen = AppScreen::Editor;
        self.has_editor_session = true;
        self.expand_window_for_editor_if_needed();
        self.focus = FocusTarget::Editor;
        self.dragging_code = false;
        self.last_hover = HoverTarget::None;
        self.welcome.status_message = None;
        self.sync_terminal_size();
        self.update_title();
    }

    /// Abre un buffer en blanco dentro del editor usando la carpeta actual como workspace.
    pub fn open_new_file(&mut self) {
        if !self.has_editor_session {
            let root = self.welcome.cwd.clone();
            self.switch_workspace(root);
        } else {
            self.terminal.ensure_started();
        }
        self.editor
            .reset_empty_buffer(Some("Archivo nuevo".into()));
        self.lsp.close_document();
        self.lsp.dismiss_popups();
        self.refresh_diagnostics();
        self.screen = AppScreen::Editor;
        self.has_editor_session = true;
        self.expand_window_for_editor_if_needed();
        self.focus = FocusTarget::Editor;
        self.dragging_code = false;
        self.last_hover = HoverTarget::None;
        self.sync_terminal_size();
        self.update_title();
    }

    /// Ajusta (`Some(delta)`) o restaura (`None`) el zoom global de la GUI y sincroniza la terminal.
    pub fn apply_ui_zoom(&mut self, delta: Option<f32>) {
        let zoom = {
            let Some(renderer) = &mut self.renderer else {
                return;
            };
            match delta {
                Some(step) => renderer.adjust_ui_zoom(step, &self.theme),
                None => renderer.reset_ui_zoom(&self.theme),
            }
        };
        let pct = (zoom * 100.0).round() as i32;
        if self.screen == AppScreen::Editor {
            self.sync_terminal_size();
            self.ensure_editor_cursor_visible();
            self.editor.status_notice = Some(format!("Zoom GUI: {pct}%"));
        } else {
            self.welcome.status_message = Some(format!("Zoom GUI: {pct}%"));
        }
    }

    /// Si la ventana arrancó en modo widget compacto de bienvenida, la expande para editar cómodamente.
    fn expand_window_for_editor_if_needed(&mut self) {
        if self.window_expanded_for_editor {
            return;
        }
        self.window_expanded_for_editor = true;
        if let Some(renderer) = &self.renderer {
            let _ = renderer
                .window
                .request_inner_size(LogicalSize::new(1560.0, 940.0));
        }
    }

    /// Regresa a la sesión de editor ya abierta sin perder el archivo actual.
    pub fn return_to_editor(&mut self) {
        if !self.has_editor_session {
            return;
        }
        self.screen = AppScreen::Editor;
        self.dragging_code = false;
        self.last_hover = HoverTarget::None;
        self.sync_terminal_size();
        self.update_title();
    }

    /// Muestra la pantalla de bienvenida para abrir otro proyecto o archivo.
    pub fn show_welcome(&mut self) {
        self.close_finder();
        self.close_global_search();
        self.close_lsp_manager();
        self.lsp.dismiss_popups();
        self.editor.search.close();
        self.screen = AppScreen::Welcome;
        self.dragging_code = false;
        self.dragging_terminal = false;
        self.last_hover = HoverTarget::None;
        self.welcome.status_message = None;
        self.update_title();
    }

    /// Actualiza el explorador lateral, reinicia la terminal integrada y cambia el workspace LSP.
    fn switch_workspace(&mut self, root: PathBuf) {
        self.close_finder();
        self.close_global_search();
        self.close_lsp_manager();
        self.jump_stack.clear();
        let wake_explorer = self.proxy.clone();
        self.explorer = WorkspaceExplorer::new(root.clone(), move || {
            let _ = wake_explorer.send_event(AppEvent::WorkspaceUpdated);
        });
        self.lsp.switch_workspace(root.clone());
        self.terminal.open_workspace(root);
    }

    /// Lanza un diálogo nativo (`zenity` / `kdialog`) en segundo plano para elegir carpeta o archivo.
    pub fn trigger_native_dialog(&mut self, pick_directory: bool) {
        let proxy = self.proxy.clone();
        self.welcome.spawn_native_dialog(pick_directory, move |res| {
            let _ = proxy.send_event(AppEvent::DialogResult(res));
        });
    }

    pub fn open_finder(&mut self) {
        self.close_global_search();
        self.close_lsp_manager();
        let wake_proxy = self.proxy.clone();
        let root = self.explorer.root.clone();
        self.finder = Some(FuzzyFinder::open(root, move || {
            let _ = wake_proxy.send_event(AppEvent::FinderUpdated);
        }));
    }

    pub fn close_finder(&mut self) {
        // Libera de inmediato el vector de rutas y el matcher de nucleo.
        self.finder = None;
    }

    /// Abre el buscador global de texto en todo el proyecto (`Ctrl+Shift+F`).
    pub fn open_global_search(&mut self) {
        self.close_finder();
        self.close_lsp_manager();
        self.lsp.dismiss_popups();
        self.editor.search.close();
        let initial = self
            .editor
            .selected_text()
            .filter(|s| !s.is_empty() && !s.contains('\n'));
        let wake_proxy = self.proxy.clone();
        let root = self.explorer.root.clone();
        self.global_search = Some(GlobalSearch::open(root, initial, move || {
            let _ = wake_proxy.send_event(AppEvent::GlobalSearchUpdated);
        }));
    }

    pub fn close_global_search(&mut self) {
        self.global_search = None;
    }

    /// Abre `path` (si no es el archivo ya activo) y mueve el cursor a `(line, col)` 0-based.
    pub fn open_file_at(&mut self, path: PathBuf, line: usize, col: usize) {
        let target = fs::canonicalize(&path).unwrap_or(path);
        let same_file = self
            .editor
            .file_path
            .as_deref()
            .is_some_and(|p| p == target.as_path());
        if !same_file {
            self.editor.open_file(target.clone());
            self.explorer.reveal_path(&target);
            self.sync_lsp_open();
            self.refresh_diagnostics();
        }
        self.editor.set_cursor_at_line_col(line, col, false);
        self.focus = FocusTarget::Editor;
        self.ensure_editor_cursor_visible();
        self.update_title();
    }

    /// Copia al portapapeles el texto seleccionado con ratón en la terminal ForgeSH (`Ctrl+Shift+C`).
    pub fn copy_terminal_selection(&mut self) {
        if let Some(txt) = self.terminal.selected_text() {
            if self.editor.set_clipboard_text(txt) {
                self.terminal.clear_selection();
                self.editor.status_notice = Some("Copiado desde terminal".into());
            }
        } else {
            self.editor.status_notice = Some("Sin texto seleccionado en terminal".into());
        }
    }

    // ─── Gestor Interactivo de Servidores LSP (Ctrl+L) ───────────────────────

    pub fn open_lsp_manager(&mut self) {
        self.close_finder();
        self.close_global_search();
        self.editor.search.close();
        self.lsp.dismiss_popups();
        self.lsp.ensure_detected_catalog();
        let active_kind = LspServerKind::for_language(self.editor.language);
        self.lsp_modal = Some(LspServerModal::open_for(active_kind));
    }

    pub fn close_lsp_manager(&mut self) {
        self.lsp_modal = None;
    }

    pub fn toggle_lsp_manager(&mut self) {
        if self.lsp_modal.is_some() {
            self.close_lsp_manager();
        } else {
            self.open_lsp_manager();
        }
    }

    pub fn lsp_manager_start_selected(&mut self) {
        let Some(kind) = self.lsp_modal.as_ref().map(LspServerModal::selected_kind) else {
            return;
        };
        let open_doc = self
            .editor
            .file_path
            .clone()
            .map(|p| (p, self.editor.language, self.editor.full_text()));
        let msg = match &open_doc {
            Some((p, lang, text)) => {
                self.lsp
                    .start_or_restart_server(kind, Some((p.as_path(), *lang, text.clone())))
            }
            None => self.lsp.start_or_restart_server(kind, None),
        };
        self.refresh_diagnostics();
        self.editor.status_notice = Some(msg.clone());
        if let Some(modal) = &mut self.lsp_modal {
            modal.status_message = Some(msg);
        }
    }

    pub fn lsp_manager_stop_selected(&mut self) {
        let Some(kind) = self.lsp_modal.as_ref().map(LspServerModal::selected_kind) else {
            return;
        };
        let msg = self.lsp.stop_server(kind);
        self.refresh_diagnostics();
        self.editor.status_notice = Some(msg.clone());
        if let Some(modal) = &mut self.lsp_modal {
            modal.status_message = Some(msg);
        }
    }

    pub fn lsp_manager_toggle_selected(&mut self) {
        let Some(kind) = self.lsp_modal.as_ref().map(LspServerModal::selected_kind) else {
            return;
        };
        let open_doc = self
            .editor
            .file_path
            .clone()
            .map(|p| (p, self.editor.language, self.editor.full_text()));
        let msg = match &open_doc {
            Some((p, lang, text)) => {
                self.lsp
                    .toggle_server_enabled(kind, Some((p.as_path(), *lang, text.clone())))
            }
            None => self.lsp.toggle_server_enabled(kind, None),
        };
        self.refresh_diagnostics();
        self.editor.status_notice = Some(msg.clone());
        if let Some(modal) = &mut self.lsp_modal {
            modal.status_message = Some(msg);
        }
    }

    pub fn lsp_manager_cycle_candidate(&mut self) {
        let Some(kind) = self.lsp_modal.as_ref().map(LspServerModal::selected_kind) else {
            return;
        };
        let open_doc = self
            .editor
            .file_path
            .clone()
            .map(|p| (p, self.editor.language, self.editor.full_text()));
        let msg = match &open_doc {
            Some((p, lang, text)) => {
                self.lsp
                    .cycle_server_candidate(kind, Some((p.as_path(), *lang, text.clone())))
            }
            None => self.lsp.cycle_server_candidate(kind, None),
        };
        self.refresh_diagnostics();
        if let Some(modal) = &mut self.lsp_modal {
            modal.status_message = Some(msg);
        }
    }

    pub fn lsp_manager_edit_command(&mut self) {
        let Some(kind) = self.lsp_modal.as_ref().map(LspServerModal::selected_kind) else {
            return;
        };
        let initial = self.lsp.command_for_editing(kind);
        if let Some(modal) = &mut self.lsp_modal {
            modal.begin_edit_command(initial);
        }
    }

    pub fn lsp_manager_apply_command(&mut self) {
        let Some((kind, raw)) = self
            .lsp_modal
            .as_ref()
            .map(|m| (m.selected_kind(), m.command_input.clone()))
        else {
            return;
        };
        let open_doc = self
            .editor
            .file_path
            .clone()
            .map(|p| (p, self.editor.language, self.editor.full_text()));
        let msg = match &open_doc {
            Some((p, lang, text)) => {
                self.lsp
                    .set_custom_command(kind, raw, Some((p.as_path(), *lang, text.clone())))
            }
            None => self.lsp.set_custom_command(kind, raw, None),
        };
        self.refresh_diagnostics();
        if let Some(modal) = &mut self.lsp_modal {
            modal.editing_command = false;
            modal.command_input.clear();
            modal.status_message = Some(msg);
        }
    }

    pub fn lsp_manager_install_selected(&mut self) {
        let Some(kind) = self.lsp_modal.as_ref().map(LspServerModal::selected_kind) else {
            return;
        };
        let cmd = kind.install_command().to_string();
        if !self.editor.show_terminal {
            self.editor.show_terminal = true;
            self.sync_terminal_size();
        }
        self.terminal.ensure_started();
        self.terminal.run_command(&cmd);
        self.focus = FocusTarget::Terminal;
        self.close_lsp_manager();
        self.editor.status_notice = Some(format!(
            "Instalando LSP {} en terminal · Pulsa Ctrl+L → F5 al terminar",
            kind.label()
        ));
    }

    pub fn lsp_manager_rescan(&mut self) {
        let detected = self.lsp.rescan_servers();
        let msg = format!(
            "Escaneo completado: {detected}/{} servidores detectados",
            LspServerKind::ALL.len()
        );
        self.editor.status_notice = Some(msg.clone());
        if let Some(modal) = &mut self.lsp_modal {
            modal.status_message = Some(msg);
        }
    }

    // ─── Integración LSP y Diagnósticos en Vivo ──────────────────────────────

    /// Recalcula los diagnósticos unificados (sintaxis `tree-sitter` en vivo + LSP) del buffer activo.
    pub fn refresh_diagnostics(&mut self) {
        let had_diags = !self.editor.diagnostics.is_empty();
        let rev = self.editor.revision;
        let lang = self.editor.language;
        self.syntax_diagnostics
            .check_if_needed(rev, lang, || self.editor.full_text());
        let lsp_diags = self.lsp.diagnostics_for_path(self.editor.file_path.as_deref());
        self.editor.diagnostics =
            merge_diagnostics(lsp_diags, self.syntax_diagnostics.diagnostics());
        if !had_diags && !self.editor.diagnostics.is_empty() {
            self.ensure_editor_cursor_visible();
        }
    }

    /// Sincroniza el documento actualmente abierto con el servidor LSP correspondiente.
    pub fn sync_lsp_open(&mut self) {
        self.lsp.sync_open_document(
            self.editor.file_path.as_deref(),
            self.editor.language,
            self.editor.full_text(),
        );
    }

    /// Envía `didChange` al servidor LSP, refresca consejos de error y actualiza autocompletado.
    pub fn notify_lsp_change(&mut self) {
        let inserted = self.editor.last_inserted.take();
        self.refresh_diagnostics();
        self.lsp.notify_change(
            self.editor.file_path.as_deref(),
            self.editor.language,
            self.editor.full_text(),
        );

        let (line, col, utf16_col) = self.editor.cursor_utf16_position();
        let (_, prefix) = self.editor.word_prefix_at_cursor();

        if let Some(txt) = &inserted {
            if txt.contains(')') {
                self.lsp.signature_help = None;
            } else if self.lsp.should_auto_trigger_signature_help(txt) {
                self.lsp.request_signature_help(line, col, utf16_col);
            }
        }

        if self.lsp.completion.is_some() {
            if let Some(txt) = &inserted
                && self.lsp.should_auto_trigger_completion(txt)
            {
                self.lsp.request_completion(line, col, utf16_col, prefix);
                return;
            }
            self.lsp.update_completion_filter(line, col, prefix);
        } else if let Some(txt) = &inserted
            && self.lsp.should_auto_trigger_completion(txt)
        {
            self.lsp.request_completion(line, col, utf16_col, prefix);
        }
    }

    /// Guarda el documento actual, ejecutando formateo LSP previo si `format_on_save` está activo.
    pub fn save_document(&mut self) {
        if self.editor.format_on_save
            && self.editor.file_path.is_some()
            && self.lsp.is_open_doc_ready()
            && self.lsp.request_formatting(self.theme.tab_width, true)
        {
            self.editor.status_notice = Some("Formateando y guardando…".into());
            return;
        }
        self.editor.save();
        self.notify_lsp_save();
        self.update_title();
    }

    /// Solicita acciones rápidas LSP (`Ctrl+.`).
    pub fn trigger_lsp_code_action(&mut self) {
        let (sl, sc, su, el, eu) = self.editor.selection_or_cursor_utf16_range();
        if !self.lsp.request_code_action(sl, sc, su, el, eu) {
            self.set_lsp_unavailable_notice();
        }
    }

    /// Aplica la acción rápida seleccionada en el popup LSP.
    pub fn accept_lsp_code_action(&mut self) {
        let selected = self
            .lsp
            .code_actions
            .as_ref()
            .and_then(|p| p.selected_action().cloned());
        self.lsp.code_actions = None;
        if let Some(action) = selected {
            if let Some(edit) = action.edit {
                self.apply_workspace_edit(edit, format!("Aplicado: {}", action.title));
            } else {
                self.editor.status_notice = Some(format!("Acción sin edición directa: {}", action.title));
            }
        }
    }

    /// Abre el diálogo compacto de renombrado de símbolo (`F2`).
    pub fn start_lsp_rename(&mut self) {
        if !self.lsp.is_open_doc_ready() {
            self.set_lsp_unavailable_notice();
            return;
        }
        let symbol = self.editor.word_at_cursor();
        if symbol.is_empty() {
            self.editor.status_notice = Some("Coloca el cursor sobre un símbolo para renombrar".into());
            return;
        }
        let (line, _, utf16_col) = self.editor.cursor_utf16_position();
        self.lsp.dismiss_popups();
        self.lsp.rename_prompt = Some(RenamePrompt {
            original: symbol.clone(),
            input: symbol,
            line,
            utf16_col,
        });
    }

    /// Envía la petición `textDocument/rename` con el nuevo nombre escrito en el diálogo `F2`.
    pub fn submit_lsp_rename(&mut self) {
        let Some(prompt) = self.lsp.rename_prompt.take() else {
            return;
        };
        let new_name = prompt.input.trim().to_string();
        if new_name.is_empty() || new_name == prompt.original {
            self.editor.status_notice = Some("Renombrado cancelado".into());
            return;
        }
        if !self.lsp.request_rename(prompt.line, prompt.utf16_col, new_name) {
            self.set_lsp_unavailable_notice();
        }
    }

    /// Solicita formateo del documento activo vía LSP (`Alt+Shift+F`).
    pub fn trigger_lsp_formatting(&mut self, save_after: bool) {
        if !self.lsp.request_formatting(self.theme.tab_width, save_after) {
            if save_after {
                self.editor.save();
                self.notify_lsp_save();
                self.update_title();
            } else {
                self.set_lsp_unavailable_notice();
            }
        }
    }

    /// Solicita ayuda de firma (`Ctrl+Shift+Space`).
    pub fn trigger_lsp_signature_help(&mut self) {
        let (line, col, utf16_col) = self.editor.cursor_utf16_position();
        if !self.lsp.request_signature_help(line, col, utf16_col) {
            self.set_lsp_unavailable_notice();
        }
    }

    /// Aplica un [`LspWorkspaceEdit`] sobre el buffer activo y sobre otros archivos del proyecto.
    pub fn apply_workspace_edit(&mut self, edit: LspWorkspaceEdit, label: String) {
        let active_canon = self
            .editor
            .file_path
            .as_deref()
            .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));

        let mut total_edits = 0usize;
        let mut files_touched = 0usize;
        let mut modified_current = false;

        for (path, edits) in edit.changes {
            if edits.is_empty() {
                continue;
            }
            let target_canon = fs::canonicalize(&path).unwrap_or(path);
            if active_canon.as_deref() == Some(target_canon.as_path()) {
                let n = self.editor.apply_lsp_text_edits(&edits);
                if n > 0 {
                    total_edits += n;
                    files_touched += 1;
                    modified_current = true;
                }
            } else if let Ok(content) = fs::read_to_string(&target_canon) {
                let updated = apply_lsp_text_edits_to_string(&content, &edits);
                if updated != content && fs::write(&target_canon, updated).is_ok() {
                    total_edits += edits.len();
                    files_touched += 1;
                }
            }
        }

        if modified_current {
            self.notify_lsp_change();
            self.ensure_editor_cursor_visible();
        }
        self.editor.status_notice = Some(if files_touched > 1 {
            format!("{label} ({total_edits} cambios en {files_touched} archivos)")
        } else if total_edits > 0 {
            format!("{label} ({total_edits} cambios)")
        } else {
            format!("{label} (sin cambios)")
        });
        self.update_title();
    }

    /// Notifica `didSave` al servidor LSP tras guardar en disco.
    pub fn notify_lsp_save(&mut self) {
        if self.editor.file_path.is_some() && !self.editor.modified {
            let text = self.editor.full_text();
            self.lsp
                .notify_save(self.editor.file_path.as_deref(), &text);
        }
    }

    /// Solicita autocompletado explícitamente (`Ctrl+Space`).
    pub fn trigger_lsp_completion(&mut self) {
        let (line, col, utf16_col) = self.editor.cursor_utf16_position();
        let (_, prefix) = self.editor.word_prefix_at_cursor();
        if !self.lsp.request_completion(line, col, utf16_col, prefix) {
            self.set_lsp_unavailable_notice();
        }
    }

    /// Acepta la sugerencia seleccionada del popup de autocompletado LSP.
    pub fn accept_lsp_completion(&mut self) {
        let selected = self
            .lsp
            .completion
            .as_ref()
            .and_then(|p| p.selected_item().cloned());
        if let Some(item) = selected {
            let (prefix_len, _) = self.editor.word_prefix_at_cursor();
            self.editor.apply_lsp_completion(&item, prefix_len);
            self.lsp.dismiss_popups();
            self.notify_lsp_change();
            self.ensure_editor_cursor_visible();
        }
    }

    /// Solicita documentación flotante `hover` bajo el cursor (`Ctrl+K`).
    pub fn trigger_lsp_hover(&mut self) {
        let (line, col, utf16_col) = self.editor.cursor_utf16_position();
        if !self.lsp.request_hover(line, col, utf16_col) {
            self.set_lsp_unavailable_notice();
        }
    }

    /// Solicita ir a la definición del símbolo bajo el cursor (`F12` o `Ctrl+Clic`).
    pub fn trigger_lsp_definition(&mut self) {
        let (line, _, utf16_col) = self.editor.cursor_utf16_position();
        if !self.lsp.request_definition(line, utf16_col) {
            self.set_lsp_unavailable_notice();
        }
    }

    /// Salta a una ubicación devuelta por LSP (abriendo otro archivo si es necesario).
    pub fn jump_to_lsp_location(&mut self, loc: LspLocation) {
        if let Some(cur_path) = self.editor.file_path.clone() {
            if self.jump_stack.len() >= 64 {
                self.jump_stack.remove(0);
            }
            self.jump_stack.push((cur_path, self.editor.cursor));
        }

        let target = fs::canonicalize(&loc.path).unwrap_or(loc.path);
        let same_file = self
            .editor
            .file_path
            .as_deref()
            .is_some_and(|p| p == target.as_path());
        if !same_file {
            self.editor.open_file(target.clone());
            self.explorer.reveal_path(&target);
            self.sync_lsp_open();
            self.refresh_diagnostics();
        }
        self.editor
            .set_cursor_at_lsp_pos(loc.range.start.line, loc.range.start.character);
        self.focus = FocusTarget::Editor;
        self.ensure_editor_cursor_visible();
        self.update_title();
    }

    /// Vuelve a la ubicación previa al último salto `Go to Definition` (`Alt+Backspace`).
    pub fn jump_back_from_definition(&mut self) {
        let Some((prev_path, prev_cursor)) = self.jump_stack.pop() else {
            return;
        };
        let same_file = self
            .editor
            .file_path
            .as_deref()
            .is_some_and(|p| p == prev_path.as_path());
        if !same_file {
            self.editor.open_file(prev_path.clone());
            self.explorer.reveal_path(&prev_path);
            self.sync_lsp_open();
            self.refresh_diagnostics();
        }
        self.editor.cursor = prev_cursor.min(self.editor.total_chars());
        self.editor.clear_selection();
        self.ensure_editor_cursor_visible();
        self.update_title();
    }

    /// Salta al siguiente o anterior diagnóstico (sintaxis o LSP) del archivo actual (`F8` / `Shift+F8`).
    pub fn jump_to_adjacent_diagnostic(&mut self, forward: bool) {
        let (line, _, utf16_col) = self.editor.cursor_utf16_position();
        let target = adjacent_diagnostic(
            &self.editor.diagnostics,
            line,
            utf16_col as usize,
            forward,
        )
        .cloned();
        if let Some(diag) = target {
            self.lsp.dismiss_popups();
            self.editor
                .set_cursor_at_lsp_pos(diag.range.start.line, diag.range.start.character);
            let notice = if let Some(advice) = &diag.advice {
                format!("{}: {} · {}", diag.severity.prefix(), diag.message, advice)
            } else {
                format!("{}: {}", diag.severity.prefix(), diag.message)
            };
            self.editor.status_notice = Some(notice);
            self.ensure_editor_cursor_visible();
        } else {
            self.editor.status_notice = Some("Sin errores ni avisos en este archivo".into());
        }
    }

    /// Procesa respuestas y notificaciones pendientes de los servidores LSP.
    pub fn process_lsp_events(&mut self) -> bool {
        let actions = self.lsp.poll();
        let mut needs_redraw = false;
        for action in actions {
            match action {
                LspAction::Redraw => {
                    self.refresh_diagnostics();
                    needs_redraw = true;
                }
                LspAction::JumpTo(loc) => {
                    self.jump_to_lsp_location(loc);
                    needs_redraw = true;
                }
                LspAction::ApplyWorkspaceEdit { edit, label } => {
                    self.apply_workspace_edit(edit, label);
                    needs_redraw = true;
                }
                LspAction::ApplyFormatting { edits, save_after } => {
                    let applied = self.editor.apply_lsp_text_edits(&edits);
                    if applied > 0 {
                        self.notify_lsp_change();
                        self.ensure_editor_cursor_visible();
                    }
                    if save_after {
                        self.editor.save();
                        self.notify_lsp_save();
                        self.editor.status_notice = Some(if applied > 0 {
                            "Formateado y guardado".into()
                        } else {
                            "Guardado".into()
                        });
                    } else {
                        self.editor.status_notice = Some(if applied > 0 {
                            format!("Documento formateado ({applied} cambios)")
                        } else {
                            "El documento ya estaba formateado".into()
                        });
                    }
                    self.update_title();
                    needs_redraw = true;
                }
                LspAction::Notice(msg) => {
                    self.editor.status_notice = Some(msg);
                    needs_redraw = true;
                }
            }
        }
        needs_redraw
    }

    fn ensure_editor_cursor_visible(&mut self) {
        let (vis_lines, vis_cols) = self
            .renderer
            .as_ref()
            .map(|r| {
                (
                    r.visible_code_lines(&self.theme, &self.editor),
                    r.visible_code_cols(&self.theme, &self.editor),
                )
            })
            .unwrap_or((30, 80));
        self.editor.ensure_cursor_visible(vis_lines, vis_cols);
    }

    fn set_lsp_unavailable_notice(&mut self) {
        let msg = match self.lsp.status_for_language(self.editor.language) {
            LspStatusState::Unsupported => {
                "Sin servidor LSP para texto plano · Abre el Gestor LSP (Ctrl+L)".into()
            }
            LspStatusState::Disabled => {
                "Servidor LSP deshabilitado · Pulsa Ctrl+L para habilitarlo".into()
            }
            LspStatusState::Starting(name) => format!("LSP {name} iniciando…"),
            LspStatusState::Unavailable(bin) => {
                format!("`{bin}` no instalado · Pulsa Ctrl+L para gestionarlo o instalarlo")
            }
            LspStatusState::Failed(err) => format!("LSP detenido ({err}) · Ctrl+L / Ctrl+Shift+L"),
            LspStatusState::Ready(_) => "Guarda o abre un archivo en disco para usar LSP".into(),
        };
        self.editor.status_notice = Some(msg);
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.renderer.is_some() {
            return;
        }

        let mut initial_size: LogicalSize<f64> = match self.screen {
            AppScreen::Welcome => LogicalSize::new(1220.0, 820.0),
            AppScreen::Editor => LogicalSize::new(1560.0, 940.0),
        };
        let monitor = event_loop
            .primary_monitor()
            .or_else(|| event_loop.available_monitors().next());
        if let Some(monitor) = &monitor {
            let m_size = monitor.size();
            let m_scale = monitor.scale_factor().max(0.5);
            let max_w = ((m_size.width as f64 / m_scale) * 0.94).max(720.0);
            let max_h = ((m_size.height as f64 / m_scale) * 0.92).max(480.0);
            initial_size.width = initial_size.width.min(max_w);
            initial_size.height = initial_size.height.min(max_h);
        }
        let mut attrs = Window::default_attributes()
            .with_title("Fragua")
            .with_inner_size(initial_size)
            .with_min_inner_size(LogicalSize::new(720.0, 480.0))
            .with_transparent(self.transparent);

        // Centrar la ventana en el monitor principal cuando el compositor lo permite.
        if let Some(monitor) = monitor {
            let m_pos = monitor.position();
            let m_size = monitor.size();
            let scale = monitor.scale_factor();
            let win_w = (initial_size.width * scale) as i32;
            let win_h = (initial_size.height * scale) as i32;
            let cx = m_pos.x + ((m_size.width as i32 - win_w) / 2).max(0);
            let cy = m_pos.y + ((m_size.height as i32 - win_h) / 2).max(0);
            attrs = attrs.with_position(PhysicalPosition::new(cx, cy));
        }

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("No se pudo crear la ventana nativa"),
        );

        let renderer = pollster::block_on(Renderer::new(
            window,
            event_loop,
            &self.theme,
            self.editor.language,
            self.transparent,
        ));
        self.renderer = Some(renderer);
        if self.screen == AppScreen::Editor {
            self.sync_terminal_size();
        }
        self.update_title();
        self.request_redraw();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::FinderUpdated => {
                if let Some(f) = &mut self.finder
                    && f.poll()
                {
                    self.request_redraw();
                }
            }
            AppEvent::GlobalSearchUpdated => {
                if let Some(gs) = &mut self.global_search
                    && gs.poll()
                {
                    self.request_redraw();
                }
            }
            AppEvent::WorkspaceUpdated => {
                if self.explorer.poll() {
                    self.request_redraw();
                }
            }
            AppEvent::TerminalOutput => {
                if self.terminal.poll() && self.screen == AppScreen::Editor {
                    self.request_redraw();
                }
            }
            AppEvent::WelcomeProjectsUpdated => {
                if self.welcome.poll() && self.screen == AppScreen::Welcome {
                    self.request_redraw();
                }
            }
            AppEvent::DialogResult(choice) => {
                self.welcome.dialog_pending = false;
                if let Some(path) = choice {
                    self.open_target(path);
                } else {
                    self.welcome.status_message = Some(
                        "Selección cancelada o sin diálogo gráfico: escribe la ruta arriba.".into(),
                    );
                }
                self.request_redraw();
            }
            AppEvent::LspUpdated => {
                if self.process_lsp_events() && self.screen == AppScreen::Editor {
                    self.request_redraw();
                }
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size);
                }
                if self.screen == AppScreen::Editor {
                    self.sync_terminal_size();
                }
                self.request_redraw();
            }

            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_scale_factor(scale_factor, &self.theme);
                }
                if self.screen == AppScreen::Editor {
                    self.sync_terminal_size();
                }
                self.request_redraw();
            }

            WindowEvent::ModifiersChanged(mods) => {
                let prev_ctrl = self.modifiers.control_key();
                self.modifiers = mods.state();
                if self.screen == AppScreen::Editor && prev_ctrl != self.modifiers.control_key() {
                    self.request_redraw();
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = position;
                let px = position.x as f32;
                let py = position.y as f32;
                if self.dragging_code && self.screen == AppScreen::Editor {
                    self.place_cursor_from_pixel(px, py, true);
                    self.request_redraw();
                } else if self.dragging_terminal && self.screen == AppScreen::Editor {
                    self.update_terminal_selection_from_pixel(px, py);
                    self.request_redraw();
                } else {
                    let next_hover = self.compute_hover_target(px, py);
                    let ctrl_in_term = self.screen == AppScreen::Editor
                        && self.modifiers.control_key()
                        && self.renderer.as_ref().is_some_and(|r| {
                            r.editor_layout(&self.theme, &self.editor)
                                .terminal_area
                                .contains(px, py)
                        });
                    if next_hover != self.last_hover || ctrl_in_term {
                        self.last_hover = next_hover;
                        self.request_redraw();
                    }
                }
            }

            WindowEvent::CursorLeft { .. } => {
                if self.last_hover != HoverTarget::None {
                    self.last_hover = HoverTarget::None;
                    self.mouse_pos = PhysicalPosition::new(-1.0, -1.0);
                    self.request_redraw();
                }
            }

            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if state == ElementState::Pressed {
                    let px = self.mouse_pos.x as f32;
                    let py = self.mouse_pos.y as f32;
                    if self.handle_mouse_press(px, py) {
                        self.request_redraw();
                    }
                } else {
                    self.dragging_code = false;
                    self.dragging_terminal = false;
                }
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let lines: isize = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (-y * 3.0).round() as isize,
                    MouseScrollDelta::PixelDelta(p) => (-p.y / 18.0).round() as isize,
                };
                if lines != 0 {
                    self.handle_mouse_wheel(lines);
                    self.request_redraw();
                }
            }

            WindowEvent::KeyboardInput { event, .. } => match self.screen {
                AppScreen::Welcome => {
                    let visible_rows = self
                        .renderer
                        .as_ref()
                        .map(|r| {
                            let layout = r.welcome_layout(&self.theme, self.has_editor_session);
                            welcome_visible_project_rows(&layout)
                        })
                        .unwrap_or(8);

                    let outcome = handle_welcome_key_event(
                        &event,
                        self.modifiers,
                        &mut self.welcome,
                        self.has_editor_session,
                        visible_rows,
                        || self.editor.clipboard_text(),
                    );

                    match outcome {
                        WelcomeOutcome::Ignored => {}
                        WelcomeOutcome::Redraw => self.request_redraw(),
                        WelcomeOutcome::OpenTarget(path) => {
                            self.open_target(path);
                            self.request_redraw();
                        }
                        WelcomeOutcome::BrowseDirectory => {
                            self.trigger_native_dialog(true);
                            self.request_redraw();
                        }
                        WelcomeOutcome::BrowseFile => {
                            self.trigger_native_dialog(false);
                            self.request_redraw();
                        }
                        WelcomeOutcome::NewFile => {
                            self.open_new_file();
                            self.request_redraw();
                        }
                        WelcomeOutcome::ReturnToEditor => {
                            self.return_to_editor();
                            self.request_redraw();
                        }
                        WelcomeOutcome::ZoomIn => {
                            self.apply_ui_zoom(Some(UI_ZOOM_STEP));
                            self.request_redraw();
                        }
                        WelcomeOutcome::ZoomOut => {
                            self.apply_ui_zoom(Some(-UI_ZOOM_STEP));
                            self.request_redraw();
                        }
                        WelcomeOutcome::ZoomReset => {
                            self.apply_ui_zoom(None);
                            self.request_redraw();
                        }
                        WelcomeOutcome::Quit => event_loop.exit(),
                    }
                }
                AppScreen::Editor => {
                    let (vis_lines, vis_cols) = self
                        .renderer
                        .as_ref()
                        .map(|r| {
                            (
                                r.visible_code_lines(&self.theme, &self.editor),
                                r.visible_code_cols(&self.theme, &self.editor),
                            )
                        })
                        .unwrap_or((30, 80));

                    let prev_revision = self.editor.revision;
                    let outcome = handle_editor_key_event(
                        &event,
                        self.modifiers,
                        &mut self.focus,
                        &mut self.editor,
                        &mut self.terminal,
                        &mut self.finder,
                        &mut self.global_search,
                        &mut self.lsp,
                        &mut self.lsp_modal,
                        vis_lines,
                        vis_cols,
                        &self.theme,
                    );

                    match outcome {
                        InputOutcome::Ignored => {}
                        InputOutcome::Redraw => {
                            if self.editor.revision != prev_revision {
                                self.notify_lsp_change();
                            }
                            self.update_title();
                            self.request_redraw();
                        }
                        InputOutcome::SaveRequested => {
                            self.save_document();
                            self.request_redraw();
                        }
                        InputOutcome::TerminalCopySelection => {
                            self.copy_terminal_selection();
                            self.request_redraw();
                        }
                        InputOutcome::LayoutChanged => {
                            self.sync_terminal_size();
                            self.update_title();
                            self.request_redraw();
                        }
                        InputOutcome::OpenFinder => {
                            self.open_finder();
                            self.request_redraw();
                        }
                        InputOutcome::CloseFinder => {
                            self.close_finder();
                            self.request_redraw();
                        }
                        InputOutcome::OpenFile(path) => {
                            self.close_finder();
                            self.open_file_at(path, 0, 0);
                            self.request_redraw();
                        }
                        InputOutcome::OpenGlobalSearch => {
                            self.open_global_search();
                            self.request_redraw();
                        }
                        InputOutcome::CloseGlobalSearch => {
                            self.close_global_search();
                            self.request_redraw();
                        }
                        InputOutcome::OpenGlobalSearchMatch { path, line, col } => {
                            self.close_global_search();
                            self.open_file_at(path, line, col);
                            self.request_redraw();
                        }
                        InputOutcome::LspTriggerCompletion => {
                            self.trigger_lsp_completion();
                            self.request_redraw();
                        }
                        InputOutcome::LspAcceptCompletion => {
                            self.accept_lsp_completion();
                            self.update_title();
                            self.request_redraw();
                        }
                        InputOutcome::LspHover => {
                            self.trigger_lsp_hover();
                            self.request_redraw();
                        }
                        InputOutcome::LspGotoDefinition => {
                            self.trigger_lsp_definition();
                            self.request_redraw();
                        }
                        InputOutcome::LspJumpBack => {
                            self.jump_back_from_definition();
                            self.request_redraw();
                        }
                        InputOutcome::LspCodeAction => {
                            self.trigger_lsp_code_action();
                            self.request_redraw();
                        }
                        InputOutcome::LspAcceptCodeAction => {
                            self.accept_lsp_code_action();
                            self.request_redraw();
                        }
                        InputOutcome::LspStartRename => {
                            self.start_lsp_rename();
                            self.request_redraw();
                        }
                        InputOutcome::LspSubmitRename => {
                            self.submit_lsp_rename();
                            self.request_redraw();
                        }
                        InputOutcome::LspFormatDocument => {
                            self.trigger_lsp_formatting(false);
                            self.request_redraw();
                        }
                        InputOutcome::LspSignatureHelp => {
                            self.trigger_lsp_signature_help();
                            self.request_redraw();
                        }
                        InputOutcome::LspNextDiagnostic => {
                            self.jump_to_adjacent_diagnostic(true);
                            self.request_redraw();
                        }
                        InputOutcome::LspPrevDiagnostic => {
                            self.jump_to_adjacent_diagnostic(false);
                            self.request_redraw();
                        }
                        InputOutcome::LspRestart => {
                            if let Some(msg) = self.lsp.restart_for_document(
                                self.editor.file_path.as_deref(),
                                self.editor.language,
                                self.editor.full_text(),
                            ) {
                                self.editor.status_notice = Some(msg);
                            } else {
                                self.set_lsp_unavailable_notice();
                            }
                            self.refresh_diagnostics();
                            self.request_redraw();
                        }
                        InputOutcome::OpenLspManager => {
                            self.toggle_lsp_manager();
                            self.request_redraw();
                        }
                        InputOutcome::CloseLspManager => {
                            self.close_lsp_manager();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerStartSelected => {
                            self.lsp_manager_start_selected();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerStopSelected => {
                            self.lsp_manager_stop_selected();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerToggleSelected => {
                            self.lsp_manager_toggle_selected();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerCycleCandidate => {
                            self.lsp_manager_cycle_candidate();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerEditCommand => {
                            self.lsp_manager_edit_command();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerApplyCommand => {
                            self.lsp_manager_apply_command();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerInstallSelected => {
                            self.lsp_manager_install_selected();
                            self.request_redraw();
                        }
                        InputOutcome::LspManagerRescan => {
                            self.lsp_manager_rescan();
                            self.request_redraw();
                        }
                        InputOutcome::ZoomIn => {
                            self.apply_ui_zoom(Some(UI_ZOOM_STEP));
                            self.request_redraw();
                        }
                        InputOutcome::ZoomOut => {
                            self.apply_ui_zoom(Some(-UI_ZOOM_STEP));
                            self.request_redraw();
                        }
                        InputOutcome::ZoomReset => {
                            self.apply_ui_zoom(None);
                            self.request_redraw();
                        }
                        InputOutcome::OpenWelcome => {
                            self.show_welcome();
                            self.request_redraw();
                        }
                        InputOutcome::Quit => event_loop.exit(),
                    }
                }
            },

            WindowEvent::RedrawRequested => {
                self.welcome.poll();
                if let Some(f) = &mut self.finder {
                    f.poll();
                }
                if let Some(gs) = &mut self.global_search {
                    gs.poll();
                }
                self.explorer.poll();
                self.terminal.poll();
                self.process_lsp_events();

                if let Some(renderer) = &mut self.renderer {
                    let hover = (self.mouse_pos.x as f32, self.mouse_pos.y as f32);
                    match self.screen {
                        AppScreen::Welcome => {
                            renderer.render_welcome(
                                &self.theme,
                                hover,
                                &self.welcome,
                                self.has_editor_session,
                            );
                        }
                        AppScreen::Editor => {
                            renderer.render_editor(
                                &self.theme,
                                self.focus,
                                hover,
                                self.modifiers.control_key(),
                                &self.editor,
                                &self.terminal,
                                &self.explorer,
                                self.finder.as_ref(),
                                self.global_search.as_ref(),
                                &self.lsp,
                                self.lsp_modal.as_ref(),
                            );
                        }
                    }
                }
            }

            _ => {}
        }
    }
}
