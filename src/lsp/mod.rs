//! Gestor de clientes LSP multi-lenguaje (`lsp`).
//!
//! Soporta de forma nativa los 5 ecosistemas solicitados sin caché en disco:
//! - **Rust**: `rust-analyzer` (`FRAGUA_LSP_RUST`)
//! - **Bash / Shell**: `bash-language-server` (`FRAGUA_LSP_BASH`)
//! - **TypeScript / TSX / JavaScript / JSX**: `typescript-language-server` o `vtsls` (`FRAGUA_LSP_TS`)
//! - **PHP**: `intelephense`, `phpactor` o `php-language-server` (`FRAGUA_LSP_PHP`)
//!
//! Funcionalidades integradas en la interfaz GPU:
//! - Diagnósticos en tiempo real (subrayados, marcadores en gutter y salto `F8` / `Shift+F8`).
//! - Autocompletado (`Ctrl+Space` o automático tras caracteres disparadores).
//! - Documentación flotante / *hover* (`Ctrl+K`).
//! - Ir a definición (`F12` o `Ctrl+Clic`).

pub mod client;
pub mod manager_ui;
pub mod protocol;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::lsp::client::{
    LspClient, LspIncoming, LspServerKind, LspServerSpec, detect_all_candidates,
    resolve_custom_command,
};
pub use crate::lsp::manager_ui::{LspServerModal, LspServerRow, LspServerRowState};
use crate::lsp::protocol::{
    LspCodeAction, LspCompletionItem, LspDiagnostic, LspLocation, LspPosition, LspRange,
    LspSeverity, LspSignatureHelp, LspTextEdit, LspWorkspaceEdit, file_uri_to_path,
    path_to_file_uri,
};
use crate::syntax::Language;

/// Estado visual compacto del servidor LSP para el lenguaje actual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspStatusState {
    /// El archivo actual no tiene lenguaje LSP configurado (ej. texto plano).
    Unsupported,
    /// El usuario deshabilitó manualmente este servidor desde el gestor LSP.
    Disabled,
    /// El binario del servidor está arrancando e inicializando el workspace.
    Starting(String),
    /// El servidor LSP respondió `initialize` y está sincronizando el archivo.
    Ready(String),
    /// No se encontró el binario del servidor instalado en el sistema.
    Unavailable(String),
    /// El proceso LSP falló o terminó inesperadamente.
    Failed(String),
}

/// Estado del popup flotante de autocompletado LSP.
#[derive(Debug, Clone)]
pub struct CompletionPopup {
    pub items: Vec<LspCompletionItem>,
    pub filtered: Vec<usize>,
    pub selected: usize,
    pub scroll: usize,
    pub anchor_line: usize,
    pub anchor_col: usize,
    pub prefix: String,
}

impl CompletionPopup {
    pub fn new(
        items: Vec<LspCompletionItem>,
        anchor_line: usize,
        anchor_col: usize,
        prefix: String,
    ) -> Self {
        let mut popup = Self {
            items,
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
            anchor_line,
            anchor_col,
            prefix: String::new(),
        };
        popup.set_prefix(prefix);
        popup
    }

    /// Filtra los elementos disponibles según el prefijo escrito tras el cursor.
    pub fn set_prefix(&mut self, prefix: String) {
        self.prefix = prefix;
        let q = self.prefix.to_ascii_lowercase();
        if q.is_empty() {
            self.filtered = (0..self.items.len()).collect();
        } else {
            let mut starts: Vec<usize> = Vec::new();
            let mut contains: Vec<usize> = Vec::new();
            for (idx, item) in self.items.iter().enumerate() {
                let candidate = item.filter_text.to_ascii_lowercase();
                if candidate.starts_with(&q) {
                    starts.push(idx);
                } else if candidate.contains(&q) {
                    contains.push(idx);
                }
            }
            starts.extend(contains);
            self.filtered = starts;
        }
        self.selected = 0;
        self.scroll = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.filtered.is_empty()
    }

    pub fn len(&self) -> usize {
        self.filtered.len()
    }

    pub fn move_up(&mut self) {
        if self.filtered.is_empty() {
            return;
        }
        if self.selected == 0 {
            self.selected = self.filtered.len() - 1;
        } else {
            self.selected -= 1;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
    }

    pub fn move_down(&mut self, max_visible: usize) {
        if self.filtered.is_empty() {
            return;
        }
        let visible = max_visible.max(1);
        if self.selected + 1 >= self.filtered.len() {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected += 1;
            if self.selected >= self.scroll + visible {
                self.scroll = self.selected + 1 - visible;
            }
        }
    }

    pub fn visible_items(&self, max_visible: usize) -> Vec<(usize, &LspCompletionItem)> {
        let visible = max_visible.max(1);
        let start = self.scroll.min(self.filtered.len().saturating_sub(1));
        self.filtered
            .iter()
            .skip(start)
            .take(visible)
            .enumerate()
            .filter_map(|(row, &item_idx)| self.items.get(item_idx).map(|it| (start + row, it)))
            .collect()
    }

    pub fn selected_item(&self) -> Option<&LspCompletionItem> {
        let &idx = self.filtered.get(self.selected)?;
        self.items.get(idx)
    }

    pub fn item_at_visible_row(&self, row: usize) -> Option<&LspCompletionItem> {
        let filtered_idx = self.scroll + row;
        let &item_idx = self.filtered.get(filtered_idx)?;
        self.items.get(item_idx)
    }
}

/// Estado del popup flotante de documentación (`textDocument/hover`).
#[derive(Debug, Clone)]
pub struct HoverPopup {
    pub lines: Vec<String>,
    pub anchor_line: usize,
    pub anchor_col: usize,
}

/// Estado del popup flotante de acciones rápidas (`Ctrl+.` / `textDocument/codeAction`).
#[derive(Debug, Clone)]
pub struct CodeActionPopup {
    pub actions: Vec<LspCodeAction>,
    pub selected: usize,
    pub anchor_line: usize,
    pub anchor_col: usize,
}

impl CodeActionPopup {
    pub fn move_up(&mut self) {
        if self.actions.is_empty() {
            return;
        }
        self.selected = if self.selected == 0 {
            self.actions.len() - 1
        } else {
            self.selected - 1
        };
    }

    pub fn move_down(&mut self) {
        if self.actions.is_empty() {
            return;
        }
        self.selected = (self.selected + 1) % self.actions.len();
    }

    pub fn selected_action(&self) -> Option<&LspCodeAction> {
        self.actions.get(self.selected)
    }
}

/// Estado del popup flotante de ayuda de firma (`textDocument/signatureHelp`).
#[derive(Debug, Clone)]
pub struct SignatureHelpPopup {
    pub help: LspSignatureHelp,
    pub anchor_line: usize,
    pub anchor_col: usize,
}

/// Estado del diálogo compacto para renombrar un símbolo (`F2` / `textDocument/rename`).
#[derive(Debug, Clone)]
pub struct RenamePrompt {
    pub original: String,
    pub input: String,
    pub line: usize,
    pub utf16_col: u32,
}

/// Acción resultante de procesar eventos asíncronos de LSP en el hilo principal.
#[derive(Debug, Clone)]
pub enum LspAction {
    Redraw,
    JumpTo(LspLocation),
    ApplyWorkspaceEdit {
        edit: LspWorkspaceEdit,
        label: String,
    },
    ApplyFormatting {
        edits: Vec<LspTextEdit>,
        save_after: bool,
    },
    Notice(String),
}

struct OpenDocState {
    uri: String,
    language: Language,
    kind: LspServerKind,
    version: i32,
    sent_open: bool,
    last_text: String,
}

/// Orquestador central de servidores LSP, diagnósticos, autocompletado y hover.
pub struct LspManager {
    workspace_root: PathBuf,
    clients: HashMap<LspServerKind, LspClient>,
    unavailable: HashMap<LspServerKind, String>,
    failed: HashMap<LspServerKind, String>,
    disabled: HashSet<LspServerKind>,
    custom_commands: HashMap<LspServerKind, String>,
    preferred_candidate: HashMap<LspServerKind, usize>,
    detected_cache: HashMap<LspServerKind, Vec<LspServerSpec>>,
    open_doc: Option<OpenDocState>,
    diagnostics: HashMap<String, Vec<LspDiagnostic>>,
    pub completion: Option<CompletionPopup>,
    pub hover: Option<HoverPopup>,
    pub code_actions: Option<CodeActionPopup>,
    pub signature_help: Option<SignatureHelpPopup>,
    pub rename_prompt: Option<RenamePrompt>,
    pending_completion: Option<(u64, usize, usize, String)>,
    pending_hover: Option<(u64, usize, usize)>,
    pending_definition: Option<u64>,
    pending_code_action: Option<(u64, usize, usize)>,
    pending_rename: Option<(u64, String)>,
    pending_formatting: Option<(u64, bool)>,
    pending_signature_help: Option<(u64, usize, usize)>,
    incoming_tx: Sender<LspIncoming>,
    incoming_rx: Receiver<LspIncoming>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl LspManager {
    pub fn new<F>(workspace_root: PathBuf, wake: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let (incoming_tx, incoming_rx) = mpsc::channel();
        Self {
            workspace_root,
            clients: HashMap::new(),
            unavailable: HashMap::new(),
            failed: HashMap::new(),
            disabled: HashSet::new(),
            custom_commands: HashMap::new(),
            preferred_candidate: HashMap::new(),
            detected_cache: HashMap::new(),
            open_doc: None,
            diagnostics: HashMap::new(),
            completion: None,
            hover: None,
            code_actions: None,
            signature_help: None,
            rename_prompt: None,
            pending_completion: None,
            pending_hover: None,
            pending_definition: None,
            pending_code_action: None,
            pending_rename: None,
            pending_formatting: None,
            pending_signature_help: None,
            incoming_tx,
            incoming_rx,
            wake: Arc::new(wake),
        }
    }

    /// Cambia el workspace activo, cerrando los servidores LSP anteriores de forma ordenada.
    pub fn switch_workspace(&mut self, new_root: PathBuf) {
        self.close_document();
        self.clients.clear();
        self.unavailable.clear();
        self.failed.clear();
        self.detected_cache.clear();
        self.diagnostics.clear();
        self.dismiss_popups();
        self.workspace_root = new_root;
    }

    /// Re-escanea todos los binarios LSP soportados en el sistema (proyecto local, `$PATH` y rutas de usuario).
    pub fn rescan_servers(&mut self) -> usize {
        self.detected_cache.clear();
        self.unavailable.clear();
        let mut detected = 0usize;
        for &kind in LspServerKind::ALL {
            let candidates = detect_all_candidates(kind, &self.workspace_root);
            if !candidates.is_empty() {
                detected += 1;
            }
            self.detected_cache.insert(kind, candidates);
        }
        detected
    }

    /// Asegura que la tabla en memoria de servidores detectados esté poblada antes de mostrar el gestor.
    pub fn ensure_detected_catalog(&mut self) {
        if self.detected_cache.len() < LspServerKind::ALL.len() {
            self.rescan_servers();
        }
    }

    /// Resuelve la especificación efectiva de un servidor considerando comando personalizado y candidato elegido.
    fn effective_spec(&mut self, kind: LspServerKind) -> Result<LspServerSpec, String> {
        if let Some(custom) = self.custom_commands.get(&kind) {
            return resolve_custom_command(custom, &self.workspace_root);
        }
        let candidates = self
            .detected_cache
            .entry(kind)
            .or_insert_with(|| detect_all_candidates(kind, &self.workspace_root));
        if candidates.is_empty() {
            return Err(format!("No se encontró `{}`", kind.primary_binary()));
        }
        let idx = self
            .preferred_candidate
            .get(&kind)
            .copied()
            .unwrap_or(0)
            .min(candidates.len() - 1);
        Ok(candidates[idx].clone())
    }

    /// Inicia o reinicia explícitamente el servidor LSP indicado desde el gestor.
    pub fn start_or_restart_server(
        &mut self,
        kind: LspServerKind,
        open_doc: Option<(&Path, Language, String)>,
    ) -> String {
        self.disabled.remove(&kind);
        self.clients.remove(&kind);
        self.unavailable.remove(&kind);
        self.failed.remove(&kind);
        self.detected_cache.remove(&kind);
        self.clear_diagnostics_for_kind(kind);
        if self.open_doc.as_ref().is_some_and(|d| d.kind == kind) {
            self.open_doc = None;
            self.dismiss_popups();
        }

        let spec = match self.effective_spec(kind) {
            Ok(s) => s,
            Err(err) => {
                self.unavailable
                    .insert(kind, kind.primary_binary().to_string());
                return format!("{}: {err}", kind.label());
            }
        };
        let label = spec.display_name.clone();
        self.spawn_client_with_spec(kind, &spec);

        if let Some(err) = self.failed.get(&kind) {
            return format!("{}: {err}", kind.label());
        }

        if let Some((path, lang, text)) = open_doc {
            if LspServerKind::for_language(lang) == Some(kind) {
                self.sync_open_document(Some(path), lang, text);
            }
        }

        format!("LSP {} ({}) iniciado", kind.label(), label)
    }

    /// Detiene limpiamente el servidor LSP indicado y libera sus diagnósticos en memoria.
    pub fn stop_server(&mut self, kind: LspServerKind) -> String {
        if self.open_doc.as_ref().is_some_and(|d| d.kind == kind) {
            self.close_document();
            self.dismiss_popups();
        }
        self.failed.remove(&kind);
        self.clear_diagnostics_for_kind(kind);
        if let Some(client) = self.clients.remove(&kind) {
            let name = client.server_name.clone();
            drop(client);
            format!("LSP {} ({name}) detenido", kind.label())
        } else {
            format!("LSP {} ya estaba detenido", kind.label())
        }
    }

    /// Habilita o deshabilita el inicio automático de un servidor LSP durante esta sesión.
    pub fn toggle_server_enabled(
        &mut self,
        kind: LspServerKind,
        open_doc: Option<(&Path, Language, String)>,
    ) -> String {
        if self.disabled.contains(&kind) {
            self.disabled.remove(&kind);
            if let Some((path, lang, text)) = open_doc {
                if LspServerKind::for_language(lang) == Some(kind) {
                    self.sync_open_document(Some(path), lang, text);
                }
            }
            format!("LSP {} habilitado", kind.label())
        } else {
            let _ = self.stop_server(kind);
            self.disabled.insert(kind);
            format!("LSP {} deshabilitado", kind.label())
        }
    }

    /// Alterna entre los binarios candidatos detectados para `kind` (ej. `intelephense` ↔ `phpactor`).
    pub fn cycle_server_candidate(
        &mut self,
        kind: LspServerKind,
        open_doc: Option<(&Path, Language, String)>,
    ) -> String {
        self.ensure_detected_catalog();
        self.custom_commands.remove(&kind);
        let count = self.detected_cache.get(&kind).map_or(0, Vec::len);
        if count <= 1 {
            return format!(
                "{}: solo {} binario detectado (pulsa E para comando manual)",
                kind.label(),
                count
            );
        }
        let next = (self.preferred_candidate.get(&kind).copied().unwrap_or(0) + 1) % count;
        self.preferred_candidate.insert(kind, next);
        let chosen = self.detected_cache[&kind][next].display_name.clone();
        if self.clients.contains_key(&kind) {
            let _ = self.start_or_restart_server(kind, open_doc);
            format!("{}: cambiado a {chosen} y reiniciado", kind.label())
        } else {
            format!("{}: binario seleccionado -> {chosen}", kind.label())
        }
    }

    /// Configura (o limpia si está vacío) un comando personalizado para `kind`.
    pub fn set_custom_command(
        &mut self,
        kind: LspServerKind,
        raw: String,
        open_doc: Option<(&Path, Language, String)>,
    ) -> String {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            self.custom_commands.remove(&kind);
            self.failed.remove(&kind);
            self.unavailable.remove(&kind);
            if self.clients.contains_key(&kind) {
                return self.start_or_restart_server(kind, open_doc);
            }
            return format!("{}: restaurado a detección automática", kind.label());
        }

        match resolve_custom_command(&trimmed, &self.workspace_root) {
            Ok(spec) => {
                let cmd_desc = spec.command_line();
                self.custom_commands.insert(kind, trimmed);
                self.failed.remove(&kind);
                self.unavailable.remove(&kind);
                if self.clients.contains_key(&kind) {
                    let _ = self.start_or_restart_server(kind, open_doc);
                    format!("{}: comando `{cmd_desc}` aplicado y reiniciado", kind.label())
                } else {
                    format!("{}: comando personalizado `{cmd_desc}` guardado", kind.label())
                }
            }
            Err(err) => {
                self.custom_commands.insert(kind, trimmed);
                format!("{}: guardado con aviso ({err})", kind.label())
            }
        }
    }

    /// Devuelve el comando inicial para rellenar el editor de comando personalizado en el gestor.
    pub fn command_for_editing(&self, kind: LspServerKind) -> String {
        if let Some(custom) = self.custom_commands.get(&kind) {
            return custom.clone();
        }
        if let Some(client) = self.clients.get(&kind) {
            return client.command_line.clone();
        }
        if let Some(candidates) = self.detected_cache.get(&kind) {
            if !candidates.is_empty() {
                let idx = self
                    .preferred_candidate
                    .get(&kind)
                    .copied()
                    .unwrap_or(0)
                    .min(candidates.len() - 1);
                return candidates[idx].command_line();
            }
        }
        let (bin, args) = kind.candidates()[0];
        if args.is_empty() {
            bin.to_string()
        } else {
            format!("{bin} {}", args.join(" "))
        }
    }

    /// Genera el listado completo de servidores LSP para renderizar el Gestor de Servidores.
    pub fn server_rows(&self, active_language: Language) -> Vec<LspServerRow> {
        let active_kind = LspServerKind::for_language(active_language);
        LspServerKind::ALL
            .iter()
            .copied()
            .map(|kind| {
                let is_current_language = active_kind == Some(kind);
                let candidates = self.detected_cache.get(&kind);
                let detected_count = candidates.map_or(0, Vec::len);
                let selected_candidate = if detected_count > 0 {
                    self.preferred_candidate
                        .get(&kind)
                        .copied()
                        .unwrap_or(0)
                        .min(detected_count - 1)
                } else {
                    0
                };
                let custom_command = self.custom_commands.get(&kind).cloned();
                let diagnostic_count = self.diagnostic_count_for_kind(kind);

                if let Some(client) = self.clients.get(&kind) {
                    let state = if client.initialized {
                        LspServerRowState::Running
                    } else {
                        LspServerRowState::Starting
                    };
                    return LspServerRow {
                        kind,
                        state,
                        is_current_language,
                        server_name: client.server_name.clone(),
                        command_line: client.command_line.clone(),
                        resolved_path: Some(client.program_path.clone()),
                        pid: Some(client.pid),
                        detected_count,
                        selected_candidate,
                        custom_command,
                        diagnostic_count,
                    };
                }

                let preferred_spec = custom_command
                    .as_deref()
                    .and_then(|cmd| resolve_custom_command(cmd, &self.workspace_root).ok())
                    .or_else(|| {
                        candidates
                            .and_then(|c| c.get(selected_candidate))
                            .cloned()
                    });

                let state = if self.disabled.contains(&kind) {
                    LspServerRowState::Disabled
                } else if let Some(err) = self.failed.get(&kind) {
                    LspServerRowState::Failed(err.clone())
                } else if preferred_spec.is_some() {
                    LspServerRowState::Available
                } else {
                    LspServerRowState::Missing
                };

                let (server_name, command_line, resolved_path) = if let Some(spec) = preferred_spec {
                    (spec.display_name.clone(), spec.command_line(), Some(spec.program))
                } else if let Some(cmd) = &custom_command {
                    (cmd.clone(), cmd.clone(), None)
                } else {
                    let (bin, args) = kind.candidates()[0];
                    let cmd = if args.is_empty() {
                        bin.to_string()
                    } else {
                        format!("{bin} {}", args.join(" "))
                    };
                    (bin.to_string(), cmd, None)
                };

                LspServerRow {
                    kind,
                    state,
                    is_current_language,
                    server_name,
                    command_line,
                    resolved_path,
                    pid: None,
                    detected_count,
                    selected_candidate,
                    custom_command,
                    diagnostic_count,
                }
            })
            .collect()
    }

    /// Cantidad de procesos de servidores LSP actualmente activos (iniciando o listos).
    pub fn running_server_count(&self) -> usize {
        self.clients.len()
    }

    /// Cantidad de familias LSP que tienen al menos un binario detectado en el sistema.
    pub fn detected_server_count(&self) -> usize {
        LspServerKind::ALL
            .iter()
            .filter(|kind| {
                self.clients.contains_key(kind)
                    || self.detected_cache.get(kind).is_some_and(|c| !c.is_empty())
                    || self.custom_commands.get(kind).is_some_and(|raw| {
                        resolve_custom_command(raw, &self.workspace_root).is_ok()
                    })
            })
            .count()
    }

    fn diagnostic_count_for_kind(&self, kind: LspServerKind) -> usize {
        self.diagnostics
            .iter()
            .filter(|(uri, _)| {
                file_uri_to_path(uri)
                    .map(|p| LspServerKind::for_language(Language::from_path(Some(&p))) == Some(kind))
                    .unwrap_or(false)
            })
            .map(|(_, diags)| diags.len())
            .sum()
    }

    fn clear_diagnostics_for_kind(&mut self, kind: LspServerKind) {
        self.diagnostics.retain(|uri, _| {
            file_uri_to_path(uri)
                .map(|p| LspServerKind::for_language(Language::from_path(Some(&p))) != Some(kind))
                .unwrap_or(true)
        });
    }

    /// Reinicia el servidor LSP asociado al documento actual (útil tras instalar un binario).
    pub fn restart_for_document(
        &mut self,
        path: Option<&Path>,
        language: Language,
        text: String,
    ) -> Option<String> {
        let kind = LspServerKind::for_language(language)?;
        let open_doc = path.map(|p| (p, language, text));
        Some(self.start_or_restart_server(kind, open_doc))
    }

    /// Sincroniza la apertura o cambio de archivo activo con el servidor LSP correspondiente.
    pub fn sync_open_document(&mut self, path: Option<&Path>, language: Language, text: String) {
        self.dismiss_popups();

        let Some(path) = path else {
            self.close_document();
            return;
        };
        let Some(kind) = LspServerKind::for_language(language) else {
            self.close_document();
            return;
        };
        let Some(lang_id) = language.lsp_language_id() else {
            self.close_document();
            return;
        };

        let uri = path_to_file_uri(path);
        if self
            .open_doc
            .as_ref()
            .is_some_and(|doc| doc.uri == uri && doc.language == language)
        {
            return;
        }

        self.close_document();
        self.ensure_client(kind);

        let mut sent_open = false;
        if let Some(client) = self.clients.get(&kind) {
            if client.initialized {
                client.did_open(&uri, lang_id, 1, &text);
                sent_open = true;
            }
        }

        self.open_doc = Some(OpenDocState {
            uri,
            language,
            kind,
            version: 1,
            sent_open,
            last_text: text,
        });
    }

    /// Notifica al servidor LSP que el contenido en memoria del archivo activo cambió.
    pub fn notify_change(&mut self, path: Option<&Path>, language: Language, text: String) {
        self.hover = None;
        let Some(path) = path else {
            return;
        };
        let uri = path_to_file_uri(path);

        let needs_reopen = self
            .open_doc
            .as_ref()
            .is_none_or(|d| d.uri != uri || d.language != language);
        if needs_reopen {
            self.sync_open_document(Some(path), language, text);
            return;
        }

        if let Some(doc) = self.open_doc.as_mut() {
            doc.version += 1;
            doc.last_text = text;
            if let Some(client) = self.clients.get(&doc.kind) {
                if client.initialized {
                    if !doc.sent_open {
                        if let Some(lang_id) = doc.language.lsp_language_id() {
                            client.did_open(&doc.uri, lang_id, doc.version, &doc.last_text);
                            doc.sent_open = true;
                        }
                    } else {
                        client.did_change(&doc.uri, doc.version, &doc.last_text);
                    }
                }
            }
        }
    }

    /// Notifica `textDocument/didSave` tras guardar en disco (`Ctrl+S`).
    pub fn notify_save(&mut self, path: Option<&Path>, text: &str) {
        let Some(path) = path else {
            return;
        };
        let uri = path_to_file_uri(path);
        if let Some(doc) = self.open_doc.as_ref() {
            if doc.uri == uri {
                if let Some(client) = self.clients.get(&doc.kind) {
                    if client.initialized && doc.sent_open {
                        client.did_save(&doc.uri, text);
                    }
                }
            }
        }
    }

    /// Envía `textDocument/didClose` para el archivo abierto actualmente.
    pub fn close_document(&mut self) {
        if let Some(doc) = self.open_doc.take() {
            if doc.sent_open {
                if let Some(client) = self.clients.get(&doc.kind) {
                    if client.initialized {
                        client.did_close(&doc.uri);
                    }
                }
            }
        }
    }

    /// Solicita autocompletado en la posición indicada (`line`, `utf16_col`).
    pub fn request_completion(
        &mut self,
        line: usize,
        char_col: usize,
        utf16_col: u32,
        prefix: String,
    ) -> bool {
        self.hover = None;
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        if !client.initialized || !doc.sent_open {
            return false;
        }
        let req_id = client.request_completion(
            &doc.uri,
            LspPosition {
                line: line as u32,
                character: utf16_col,
            },
        );
        self.pending_completion = Some((req_id, line, char_col, prefix));
        true
    }

    /// Comprueba si `inserted` termina en un carácter disparador del servidor activo (ej. `.`, `:`, `>`, `$`).
    pub fn should_auto_trigger_completion(&self, inserted: &str) -> bool {
        let Some(last_ch) = inserted.chars().last() else {
            return false;
        };
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        client.initialized && doc.sent_open && client.trigger_chars.contains(&last_ch)
    }

    /// Solicita documentación `textDocument/hover` bajo el cursor.
    pub fn request_hover(&mut self, line: usize, char_col: usize, utf16_col: u32) -> bool {
        self.completion = None;
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        if !client.initialized || !doc.sent_open {
            return false;
        }
        let req_id = client.request_hover(
            &doc.uri,
            LspPosition {
                line: line as u32,
                character: utf16_col,
            },
        );
        self.pending_hover = Some((req_id, line, char_col));
        true
    }

    /// Solicita `textDocument/definition` para saltar a la declaración del símbolo.
    pub fn request_definition(&mut self, line: usize, utf16_col: u32) -> bool {
        self.dismiss_popups();
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        if !client.initialized || !doc.sent_open {
            return false;
        }
        let req_id = client.request_definition(
            &doc.uri,
            LspPosition {
                line: line as u32,
                character: utf16_col,
            },
        );
        self.pending_definition = Some(req_id);
        true
    }

    /// Solicita acciones rápidas (`textDocument/codeAction`) en la posición/selección actual.
    pub fn request_code_action(
        &mut self,
        start_line: usize,
        start_char_col: usize,
        start_utf16: u32,
        end_line: usize,
        end_utf16: u32,
    ) -> bool {
        self.dismiss_popups();
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        if !client.initialized || !doc.sent_open {
            return false;
        }
        let diags = self
            .diagnostics
            .get(&doc.uri)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let range = LspRange {
            start: LspPosition {
                line: start_line as u32,
                character: start_utf16,
            },
            end: LspPosition {
                line: end_line as u32,
                character: end_utf16,
            },
        };
        let req_id = client.request_code_action(&doc.uri, range, diags);
        self.pending_code_action = Some((req_id, start_line, start_char_col));
        true
    }

    /// Solicita renombrado de símbolo (`textDocument/rename`) en la posición indicada.
    pub fn request_rename(&mut self, line: usize, utf16_col: u32, new_name: String) -> bool {
        self.dismiss_popups();
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        if !client.initialized || !doc.sent_open {
            return false;
        }
        let req_id = client.request_rename(
            &doc.uri,
            LspPosition {
                line: line as u32,
                character: utf16_col,
            },
            &new_name,
        );
        self.pending_rename = Some((req_id, new_name));
        true
    }

    /// Solicita formateo del documento activo (`textDocument/formatting`).
    pub fn request_formatting(&mut self, tab_size: usize, save_after: bool) -> bool {
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        if !client.initialized || !doc.sent_open {
            return false;
        }
        let req_id = client.request_formatting(&doc.uri, tab_size, true);
        self.pending_formatting = Some((req_id, save_after));
        true
    }

    /// Comprueba si `inserted` dispara automáticamente `signatureHelp` (ej. `(` o `,`).
    pub fn should_auto_trigger_signature_help(&self, inserted: &str) -> bool {
        let Some(last_ch) = inserted.chars().last() else {
            return false;
        };
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        client.initialized && doc.sent_open && client.signature_trigger_chars.contains(&last_ch)
    }

    /// Solicita ayuda de firma (`textDocument/signatureHelp`) bajo el cursor.
    pub fn request_signature_help(&mut self, line: usize, char_col: usize, utf16_col: u32) -> bool {
        let Some(doc) = self.open_doc.as_ref() else {
            return false;
        };
        let Some(client) = self.clients.get(&doc.kind) else {
            return false;
        };
        if !client.initialized || !doc.sent_open {
            return false;
        }
        let req_id = client.request_signature_help(
            &doc.uri,
            LspPosition {
                line: line as u32,
                character: utf16_col,
            },
        );
        self.pending_signature_help = Some((req_id, line, char_col));
        true
    }

    /// Indica si hay un cliente LSP listo para el documento actual.
    pub fn is_open_doc_ready(&self) -> bool {
        self.open_doc.as_ref().is_some_and(|doc| {
            doc.sent_open
                && self
                    .clients
                    .get(&doc.kind)
                    .is_some_and(|c| c.initialized)
        })
    }

    /// Cierra popups flotantes de autocompletado, hover, code actions, signature help y rename.
    pub fn dismiss_popups(&mut self) {
        self.completion = None;
        self.hover = None;
        self.code_actions = None;
        self.signature_help = None;
        self.rename_prompt = None;
        self.pending_completion = None;
        self.pending_hover = None;
        self.pending_code_action = None;
        self.pending_signature_help = None;
    }

    /// Actualiza el filtro del popup de autocompletado si el cursor sigue en la misma línea.
    pub fn update_completion_filter(&mut self, line: usize, col: usize, prefix: String) {
        let should_close = self.completion.as_mut().is_some_and(|popup| {
            if popup.anchor_line != line || col < popup.anchor_col.saturating_sub(popup.prefix.chars().count()) {
                return true;
            }
            popup.set_prefix(prefix);
            popup.is_empty()
        });
        if should_close {
            self.completion = None;
        }
    }

    /// Devuelve todos los diagnósticos publicados para la ruta dada.
    pub fn diagnostics_for_path(&self, path: Option<&Path>) -> &[LspDiagnostic] {
        let Some(path) = path else {
            return &[];
        };
        let uri = path_to_file_uri(path);
        self.diagnostics.get(&uri).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Devuelve `(errores, avisos)` para el archivo indicado.
    pub fn diagnostic_counts(&self, path: Option<&Path>) -> (usize, usize) {
        let mut errors = 0usize;
        let mut warnings = 0usize;
        for d in self.diagnostics_for_path(path) {
            match d.severity {
                LspSeverity::Error => errors += 1,
                LspSeverity::Warning => warnings += 1,
                _ => {}
            }
        }
        (errors, warnings)
    }

    /// Estado resumido del LSP para el lenguaje del archivo activo.
    pub fn status_for_language(&self, language: Language) -> LspStatusState {
        let Some(kind) = LspServerKind::for_language(language) else {
            return LspStatusState::Unsupported;
        };
        if self.disabled.contains(&kind) {
            return LspStatusState::Disabled;
        }
        if let Some(client) = self.clients.get(&kind) {
            if client.initialized {
                LspStatusState::Ready(client.server_name.clone())
            } else {
                LspStatusState::Starting(client.server_name.clone())
            }
        } else if let Some(missing) = self.unavailable.get(&kind) {
            LspStatusState::Unavailable(missing.clone())
        } else if let Some(err) = self.failed.get(&kind) {
            LspStatusState::Failed(err.clone())
        } else {
            LspStatusState::Unavailable(kind.primary_binary().to_string())
        }
    }

    /// Procesa todos los eventos asíncronos pendientes sin bloquear el hilo principal.
    pub fn poll(&mut self) -> Vec<LspAction> {
        let mut actions = Vec::new();
        while let Ok(ev) = self.incoming_rx.try_recv() {
            match ev {
                LspIncoming::Initialized {
                    kind,
                    pid,
                    server_name,
                    trigger_chars,
                    signature_trigger_chars,
                } => {
                    if let Some(client) = self.clients.get_mut(&kind) {
                        if client.pid != pid {
                            continue;
                        }
                        client.initialized = true;
                        client.server_name = server_name;
                        if !trigger_chars.is_empty() {
                            client.trigger_chars = trigger_chars;
                        }
                        if !signature_trigger_chars.is_empty() {
                            client.signature_trigger_chars = signature_trigger_chars;
                        }
                        client.send_initialized();

                        if let Some(doc) = self.open_doc.as_mut() {
                            if doc.kind == kind && !doc.sent_open {
                                if let Some(lang_id) = doc.language.lsp_language_id() {
                                    client.did_open(
                                        &doc.uri,
                                        lang_id,
                                        doc.version,
                                        &doc.last_text,
                                    );
                                    doc.sent_open = true;
                                }
                            }
                        }
                    }
                    actions.push(LspAction::Redraw);
                }
                LspIncoming::Diagnostics { uri, diagnostics } => {
                    if diagnostics.is_empty() {
                        self.diagnostics.remove(&uri);
                    } else {
                        self.diagnostics.insert(uri, diagnostics);
                    }
                    actions.push(LspAction::Redraw);
                }
                LspIncoming::Completion { request_id, items } => {
                    if let Some((expected_id, line, col, prefix)) = self.pending_completion.as_ref()
                    {
                        if *expected_id == request_id {
                            let popup = CompletionPopup::new(items, *line, *col, prefix.clone());
                            self.pending_completion = None;
                            if !popup.is_empty() {
                                self.completion = Some(popup);
                            } else {
                                self.completion = None;
                            }
                            actions.push(LspAction::Redraw);
                        }
                    }
                }
                LspIncoming::Hover { request_id, hover } => {
                    if let Some((expected_id, line, col)) = self.pending_hover {
                        if expected_id == request_id {
                            self.pending_hover = None;
                            if let Some(h) = hover {
                                self.hover = Some(HoverPopup {
                                    lines: h.lines,
                                    anchor_line: line,
                                    anchor_col: col,
                                });
                            } else {
                                self.hover = None;
                                actions.push(LspAction::Notice("LSP: sin documentación aquí".into()));
                            }
                            actions.push(LspAction::Redraw);
                        }
                    }
                }
                LspIncoming::Definition {
                    request_id,
                    locations,
                } => {
                    if self.pending_definition == Some(request_id) {
                        self.pending_definition = None;
                        if let Some(loc) = locations.into_iter().next() {
                            actions.push(LspAction::JumpTo(loc));
                        } else {
                            actions.push(LspAction::Notice("LSP: definición no encontrada".into()));
                        }
                    }
                }
                LspIncoming::CodeActions {
                    request_id,
                    actions: found_actions,
                } => {
                    if let Some((expected_id, line, col)) = self.pending_code_action
                        && expected_id == request_id
                    {
                        self.pending_code_action = None;
                        if found_actions.is_empty() {
                            self.code_actions = None;
                            actions.push(LspAction::Notice(
                                "LSP: sin acciones rápidas disponibles aquí".into(),
                            ));
                        } else {
                            self.code_actions = Some(CodeActionPopup {
                                actions: found_actions,
                                selected: 0,
                                anchor_line: line,
                                anchor_col: col,
                            });
                        }
                        actions.push(LspAction::Redraw);
                    }
                }
                LspIncoming::Rename {
                    request_id,
                    edit,
                    error,
                } => {
                    if let Some((expected_id, new_name)) = self.pending_rename.take() {
                        if expected_id == request_id {
                            if let Some(err) = error {
                                actions.push(LspAction::Notice(format!("Rename LSP: {err}")));
                            } else if edit.is_empty() {
                                actions.push(LspAction::Notice(
                                    "LSP: no se pudo renombrar este símbolo".into(),
                                ));
                            } else {
                                actions.push(LspAction::ApplyWorkspaceEdit {
                                    edit,
                                    label: format!("Renombrado a `{new_name}`"),
                                });
                            }
                        } else {
                            self.pending_rename = Some((expected_id, new_name));
                        }
                    }
                }
                LspIncoming::Formatting { request_id, edits } => {
                    if let Some((expected_id, save_after)) = self.pending_formatting
                        && expected_id == request_id
                    {
                        self.pending_formatting = None;
                        actions.push(LspAction::ApplyFormatting { edits, save_after });
                    }
                }
                LspIncoming::SignatureHelp { request_id, help } => {
                    if let Some((expected_id, line, col)) = self.pending_signature_help
                        && expected_id == request_id
                    {
                        self.pending_signature_help = None;
                        if let Some(h) = help {
                            self.signature_help = Some(SignatureHelpPopup {
                                help: h,
                                anchor_line: line,
                                anchor_col: col,
                            });
                        } else {
                            self.signature_help = None;
                        }
                        actions.push(LspAction::Redraw);
                    }
                }
                LspIncoming::Exited { kind, pid, reason } => {
                    // Ignorar cierres tardíos de procesos que ya fueron detenidos o reiniciados.
                    if self.clients.get(&kind).is_none_or(|c| c.pid != pid) {
                        continue;
                    }
                    self.clients.remove(&kind);
                    self.failed.insert(kind, reason);
                    if self.open_doc.as_ref().is_some_and(|d| d.kind == kind) {
                        if let Some(doc) = self.open_doc.as_mut() {
                            doc.sent_open = false;
                        }
                    }
                    actions.push(LspAction::Redraw);
                }
            }
        }
        actions
    }

    fn ensure_client(&mut self, kind: LspServerKind) {
        if self.disabled.contains(&kind)
            || self.clients.contains_key(&kind)
            || self.unavailable.contains_key(&kind)
            || self.failed.contains_key(&kind)
        {
            return;
        }
        let Ok(spec) = self.effective_spec(kind) else {
            self.unavailable
                .insert(kind, kind.primary_binary().to_string());
            return;
        };
        self.spawn_client_with_spec(kind, &spec);
    }

    fn spawn_client_with_spec(&mut self, kind: LspServerKind, spec: &LspServerSpec) {
        match LspClient::spawn(
            kind,
            spec,
            &self.workspace_root,
            self.incoming_tx.clone(),
            Arc::clone(&self.wake),
        ) {
            Ok(client) => {
                self.clients.insert(kind, client);
            }
            Err(err) => {
                self.failed.insert(kind, err);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn maps_all_five_requested_languages_to_lsp_servers() {
        assert_eq!(LspServerKind::for_language(Language::Rust), Some(LspServerKind::Rust));
        assert_eq!(LspServerKind::for_language(Language::Bash), Some(LspServerKind::Bash));
        assert_eq!(
            LspServerKind::for_language(Language::TypeScript),
            Some(LspServerKind::TypeScript)
        );
        assert_eq!(
            LspServerKind::for_language(Language::Tsx),
            Some(LspServerKind::TypeScript)
        );
        assert_eq!(
            LspServerKind::for_language(Language::JavaScript),
            Some(LspServerKind::TypeScript)
        );
        assert_eq!(
            LspServerKind::for_language(Language::Jsx),
            Some(LspServerKind::TypeScript)
        );
        assert_eq!(LspServerKind::for_language(Language::Php), Some(LspServerKind::Php));
        assert_eq!(LspServerKind::for_language(Language::Python), Some(LspServerKind::Python));
        assert_eq!(LspServerKind::for_language(Language::Json), Some(LspServerKind::Json));
        assert_eq!(LspServerKind::for_language(Language::Toml), Some(LspServerKind::Toml));
        assert_eq!(LspServerKind::for_language(Language::Css), Some(LspServerKind::Css));
        assert_eq!(LspServerKind::for_language(Language::PlainText), None);
        assert_eq!(LspServerKind::ALL.len(), 8);
    }

    #[test]
    fn lsp_server_manager_controls_enable_disable_custom_cmd_and_modal() {
        let root = std::env::temp_dir();
        let mut mgr = LspManager::new(root, || {});
        let rows = mgr.server_rows(Language::Rust);
        assert_eq!(rows.len(), LspServerKind::ALL.len());
        assert!(rows[0].is_current_language);

        // Deshabilitar Rust impide el arranque y refleja estado Disabled.
        let msg = mgr.toggle_server_enabled(LspServerKind::Rust, None);
        assert!(msg.contains("deshabilitado"));
        assert_eq!(mgr.status_for_language(Language::Rust), LspStatusState::Disabled);
        assert_eq!(
            mgr.server_rows(Language::Rust)[0].state,
            LspServerRowState::Disabled
        );

        // Rehabilitar Rust quita el bloqueo.
        let msg2 = mgr.toggle_server_enabled(LspServerKind::Rust, None);
        assert!(msg2.contains("habilitado"));
        assert_ne!(mgr.status_for_language(Language::Rust), LspStatusState::Disabled);

        // Comando personalizado vacío restaura autodetección.
        let _ = mgr.set_custom_command(LspServerKind::Python, "custom-lsp --stdio".into(), None);
        assert_eq!(
            mgr.command_for_editing(LspServerKind::Python),
            "custom-lsp --stdio"
        );
        let reset_msg = mgr.set_custom_command(LspServerKind::Python, "   ".into(), None);
        assert!(reset_msg.contains("automática"));

        // Navegación del modal del gestor LSP.
        let mut modal = LspServerModal::open_for(Some(LspServerKind::Php));
        assert_eq!(modal.selected_kind(), LspServerKind::Php);
        modal.move_down();
        assert_eq!(modal.selected_kind(), LspServerKind::Bash);
        modal.move_up();
        assert_eq!(modal.selected_kind(), LspServerKind::Php);
        modal.begin_edit_command("phpactor language-server".into());
        assert!(modal.editing_command);
        modal.pop_command_char();
        modal.push_command_str("r");
        assert_eq!(modal.command_input, "phpactor language-server");
        modal.cancel_edit_command();
        assert!(!modal.editing_command);
    }

    #[test]
    fn completion_popup_filters_and_navigates() {
        let items = vec![
            LspCompletionItem {
                label: "println!".into(),
                insert_text: "println!()".into(),
                filter_text: "println!".into(),
                kind: Some(15),
                detail: Some("macro".into()),
                text_edit: None,
            },
            LspCompletionItem {
                label: "push_str".into(),
                insert_text: "push_str".into(),
                filter_text: "push_str".into(),
                kind: Some(2),
                detail: None,
                text_edit: None,
            },
            LspCompletionItem {
                label: "my_print".into(),
                insert_text: "my_print".into(),
                filter_text: "my_print".into(),
                kind: Some(3),
                detail: None,
                text_edit: None,
            },
        ];

        let mut popup = CompletionPopup::new(items, 0, 2, "pr".into());
        assert_eq!(popup.len(), 2);
        // Prefijo exacto ("println!") aparece antes que substring ("my_print")
        assert_eq!(popup.selected_item().unwrap().label, "println!");
        popup.move_down(5);
        assert_eq!(popup.selected_item().unwrap().label, "my_print");
        popup.move_up();
        assert_eq!(popup.selected_item().unwrap().label, "println!");
    }

    #[test]
    fn end_to_end_mock_lsp_initialize_diagnostics_completion_hover_and_definition() {
        // Solo ejecutamos el test E2E si `python3` está disponible en el entorno.
        let python = Path::new("/usr/bin/python3");
        if !python.exists() {
            return;
        }

        let mock_script = r#"
import json, sys

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

def read_msg():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        s = line.decode("ascii", errors="ignore").strip()
        if not s:
            if length is not None:
                break
            continue
        if s.lower().startswith("content-length:"):
            length = int(s.split(":", 1)[1].strip())
    data = sys.stdin.buffer.read(length)
    return json.loads(data.decode("utf-8"))

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    msg_id = msg.get("id")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "serverInfo": {"name": "mock-lsp"},
                "capabilities": {
                    "textDocumentSync": 1,
                    "completionProvider": {"triggerCharacters": [".", ":"]},
                    "hoverProvider": True,
                    "definitionProvider": True
                }
            }
        })
    elif method == "textDocument/didOpen":
        uri = msg["params"]["textDocument"]["uri"]
        send({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": uri,
                "diagnostics": [{
                    "range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 8}},
                    "severity": 1,
                    "message": "variable no usada"
                }]
            }
        })
    elif method == "textDocument/completion":
        send({
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": [{"label": "saludar", "kind": 3, "detail": "fn saludar()"}]
        })
    elif method == "textDocument/hover":
        send({
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {"contents": {"kind": "markdown", "value": "```rust\nfn saludar()\n```"}}
        })
    elif method == "textDocument/definition":
        uri = msg["params"]["textDocument"]["uri"]
        send({
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {"uri": uri, "range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 7}}}
        })
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": msg_id, "result": None})
    elif method == "exit":
        break
"#;

        let root = std::env::temp_dir();
        let test_file = root.join("fragua_mock_lsp_test.rs");
        let mut mgr = LspManager::new(root.clone(), || {});
        let spec = LspServerSpec {
            program: python.to_path_buf(),
            args: vec!["-u".into(), "-c".into(), mock_script.into()],
            display_name: "mock-lsp".into(),
        };
        mgr.spawn_client_with_spec(LspServerKind::Rust, &spec);
        mgr.sync_open_document(
            Some(&test_file),
            Language::Rust,
            "let demo = 1;\n\nfn saludar() {}\n".into(),
        );

        let wait_until = |mgr: &mut LspManager, cond: &dyn Fn(&LspManager) -> bool| -> Vec<LspAction> {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut collected = Vec::new();
            while Instant::now() < deadline {
                collected.extend(mgr.poll());
                if cond(mgr) {
                    return collected;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            collected
        };

        // 1. Esperar inicialización + diagnóstico publicado tras `didOpen`
        wait_until(&mut mgr, &|m| {
            matches!(m.status_for_language(Language::Rust), LspStatusState::Ready(_))
                && !m.diagnostics_for_path(Some(&test_file)).is_empty()
        });
        assert_eq!(
            mgr.status_for_language(Language::Rust),
            LspStatusState::Ready("mock-lsp".into())
        );
        assert_eq!(mgr.diagnostic_counts(Some(&test_file)), (1, 0));

        // 2. Probar autocompletado
        assert!(mgr.request_completion(0, 3, 3, "sal".into()));
        wait_until(&mut mgr, &|m| m.completion.is_some());
        assert_eq!(
            mgr.completion.as_ref().unwrap().selected_item().unwrap().label,
            "saludar"
        );

        // 3. Probar hover
        assert!(mgr.request_hover(0, 4, 4));
        wait_until(&mut mgr, &|m| m.hover.is_some());
        assert_eq!(mgr.hover.as_ref().unwrap().lines, vec!["fn saludar()"]);

        // 4. Probar ir a definición
        assert!(mgr.request_definition(0, 4));
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut jumped = None;
        while Instant::now() < deadline {
            for act in mgr.poll() {
                if let LspAction::JumpTo(loc) = act {
                    jumped = Some(loc);
                }
            }
            if jumped.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let loc = jumped.expect("se esperaba salto LspAction::JumpTo");
        assert_eq!(loc.path, test_file);
        assert_eq!(loc.range.start.line, 2);

        // 5. Detener explícitamente desde el gestor LSP no debe marcar el servidor como Failed.
        assert_eq!(mgr.running_server_count(), 1);
        let stop_msg = mgr.stop_server(LspServerKind::Rust);
        assert!(stop_msg.contains("detenido"));
        assert_eq!(mgr.running_server_count(), 0);
        std::thread::sleep(Duration::from_millis(50));
        let _ = mgr.poll();
        assert!(!matches!(
            mgr.status_for_language(Language::Rust),
            LspStatusState::Failed(_)
        ));
    }
}
