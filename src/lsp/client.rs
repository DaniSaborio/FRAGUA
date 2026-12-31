//! Proceso de servidor LSP y transporte JSON-RPC asíncrono sobre `stdio` (`lsp::client`).
//!
//! Cada servidor soportado (`rust-analyzer`, `bash-language-server`,
//! `typescript-language-server`/`vtsls`, `intelephense`/`phpactor`) se lanza bajo demanda
//! en hilos de fondo sin bloquear jamás el renderizado GPU ni crear cachés en disco.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};

use crate::lsp::protocol::{
    LspCodeAction, LspCompletionItem, LspDiagnostic, LspHover, LspLocation, LspPosition, LspRange,
    LspSignatureHelp, LspTextEdit, LspWorkspaceEdit, encode_jsonrpc_message, parse_code_actions,
    parse_completion_items, parse_definition_locations, parse_diagnostics, parse_hover,
    parse_signature_help, parse_text_edits, parse_workspace_edit, path_to_file_uri,
    read_jsonrpc_message,
};
use crate::syntax::Language;

/// Familia de servidor LSP (TS/TSX/JS/JSX comparten un mismo servidor TypeScript/JavaScript).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LspServerKind {
    Rust,
    TypeScript,
    Php,
    Bash,
    Python,
    Json,
    Toml,
    Css,
}

impl LspServerKind {
    /// Lista ordenada de todas las familias de servidores LSP gestionables en Fragua.
    pub const ALL: &'static [Self] = &[
        Self::Rust,
        Self::TypeScript,
        Self::Php,
        Self::Bash,
        Self::Python,
        Self::Json,
        Self::Toml,
        Self::Css,
    ];

    /// Determina qué servidor LSP corresponde al [`Language`] de un archivo.
    pub fn for_language(lang: Language) -> Option<Self> {
        match lang {
            Language::Rust => Some(Self::Rust),
            Language::Bash => Some(Self::Bash),
            Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx => {
                Some(Self::TypeScript)
            }
            Language::Php => Some(Self::Php),
            Language::Python => Some(Self::Python),
            Language::Json => Some(Self::Json),
            Language::Toml => Some(Self::Toml),
            Language::Css => Some(Self::Css),
            Language::Markdown | Language::PlainText => None,
        }
    }

    /// Nombre legible del ecosistema/lenguaje mostrado en el gestor de servidores LSP.
    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::TypeScript => "TS / JS",
            Self::Php => "PHP",
            Self::Bash => "Bash / Shell",
            Self::Python => "Python",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Css => "CSS",
        }
    }

    /// Extensiones asociadas a esta familia de servidor.
    pub fn extensions_label(self) -> &'static str {
        match self {
            Self::Rust => ".rs",
            Self::TypeScript => ".ts .tsx .js .jsx",
            Self::Php => ".php .phtml",
            Self::Bash => ".sh .bash .zsh",
            Self::Python => ".py .pyi",
            Self::Json => ".json .jsonc",
            Self::Toml => ".toml",
            Self::Css => ".css",
        }
    }

    /// Nombre principal del binario esperado (usado en mensajes de estado cuando no está instalado).
    pub fn primary_binary(self) -> &'static str {
        match self {
            Self::Rust => "rust-analyzer",
            Self::TypeScript => "typescript-language-server",
            Self::Php => "intelephense",
            Self::Bash => "bash-language-server",
            Self::Python => "pyright-langserver",
            Self::Json => "vscode-json-language-server",
            Self::Toml => "taplo",
            Self::Css => "vscode-css-language-server",
        }
    }

    /// Variable de entorno opcional para sobreescribir el comando del servidor LSP.
    pub fn env_override_var(self) -> &'static str {
        match self {
            Self::Rust => "FRAGUA_LSP_RUST",
            Self::TypeScript => "FRAGUA_LSP_TS",
            Self::Php => "FRAGUA_LSP_PHP",
            Self::Bash => "FRAGUA_LSP_BASH",
            Self::Python => "FRAGUA_LSP_PYTHON",
            Self::Json => "FRAGUA_LSP_JSON",
            Self::Toml => "FRAGUA_LSP_TOML",
            Self::Css => "FRAGUA_LSP_CSS",
        }
    }

    /// Comando sugerido para instalar el servidor desde la terminal integrada.
    pub fn install_command(self) -> &'static str {
        match self {
            Self::Rust => "rustup component add rust-analyzer",
            Self::TypeScript => "npm install -g typescript-language-server typescript",
            Self::Php => "npm install -g intelephense",
            Self::Bash => "npm install -g bash-language-server",
            Self::Python => "npm install -g pyright",
            Self::Json => "npm install -g vscode-langservers-extracted",
            Self::Toml => "cargo install taplo-cli --features lsp",
            Self::Css => "npm install -g vscode-langservers-extracted",
        }
    }

    /// Candidatos `(binario, argumentos)` probados en orden de prioridad.
    pub fn candidates(self) -> &'static [(&'static str, &'static [&'static str])] {
        match self {
            Self::Rust => &[("rust-analyzer", &[])],
            Self::TypeScript => &[
                ("typescript-language-server", &["--stdio"]),
                ("vtsls", &["--stdio"]),
            ],
            Self::Php => &[
                ("intelephense", &["--stdio"]),
                ("phpactor", &["language-server"]),
                ("php-language-server", &[]),
            ],
            Self::Bash => &[("bash-language-server", &["start"])],
            Self::Python => &[
                ("pyright-langserver", &["--stdio"]),
                ("basedpyright-langserver", &["--stdio"]),
                ("pylsp", &[]),
                ("jedi-language-server", &[]),
            ],
            Self::Json => &[("vscode-json-language-server", &["--stdio"])],
            Self::Toml => &[("taplo", &["lsp", "stdio"])],
            Self::Css => &[("vscode-css-language-server", &["--stdio"])],
        }
    }
}

/// Especificación resuelta de un servidor LSP ejecutable en el sistema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub display_name: String,
}

impl LspServerSpec {
    /// Representación textual del comando resuelto (ej. `intelephense --stdio`).
    pub fn command_line(&self) -> String {
        if self.args.is_empty() {
            self.display_name.clone()
        } else {
            format!("{} {}", self.display_name, self.args.join(" "))
        }
    }
}

/// Resuelve un comando personalizado introducido por el usuario (ej. `"phpactor language-server"`).
pub fn resolve_custom_command(raw: &str, workspace_root: &Path) -> Result<LspServerSpec, String> {
    let mut parts = raw.split_whitespace();
    let Some(cmd) = parts.next() else {
        return Err("Comando vacío".into());
    };
    let args: Vec<String> = parts.map(ToOwned::to_owned).collect();
    let Some(resolved) = resolve_executable(cmd, workspace_root) else {
        return Err(format!("No se encontró el ejecutable `{cmd}`"));
    };
    let display_name = resolved
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| cmd.to_string());
    Ok(LspServerSpec {
        program: resolved,
        args,
        display_name,
    })
}

/// Detecta todos los ejecutables candidatos instalados en el sistema para `kind`.
pub fn detect_all_candidates(kind: LspServerKind, workspace_root: &Path) -> Vec<LspServerSpec> {
    let mut found = Vec::new();

    if let Ok(raw) = env::var(kind.env_override_var()) {
        if let Ok(spec) = resolve_custom_command(&raw, workspace_root) {
            found.push(spec);
        }
    }

    for &(bin, args) in kind.candidates() {
        if let Some(program) = resolve_executable(bin, workspace_root) {
            if !found.iter().any(|s| s.program == program) {
                found.push(LspServerSpec {
                    program,
                    args: args.iter().map(|s| (*s).to_string()).collect(),
                    display_name: bin.to_string(),
                });
            }
        }
    }

    found
}

fn resolve_executable(cmd: &str, workspace_root: &Path) -> Option<PathBuf> {
    let direct = Path::new(cmd);
    if direct.components().count() > 1 {
        return is_executable_file(direct).then(|| direct.to_path_buf());
    }

    // Buscar primero en herramientas locales del proyecto (`node_modules/.bin`, `vendor/bin`).
    for local_rel in ["node_modules/.bin", "vendor/bin"] {
        let candidate = workspace_root.join(local_rel).join(cmd);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }

    // Buscar en `$PATH`.
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(cmd);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    // Rutas habituales de usuario en Linux (cargo, npm/pnpm, composer, local bin).
    if let Ok(home) = env::var("HOME") {
        let home_dir = PathBuf::from(home);
        for rel in [
            ".cargo/bin",
            ".local/bin",
            ".local/share/pnpm/bin",
            ".local/share/pnpm",
            ".npm-global/bin",
            ".bun/bin",
            ".config/composer/vendor/bin",
            ".composer/vendor/bin",
            ".nvm/current/bin",
        ] {
            let candidate = home_dir.join(rel).join(cmd);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

/// Tipo de petición saliente para enrutar su respuesta JSON-RPC al llegar desde el servidor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingRequestKind {
    Initialize,
    Completion,
    Hover,
    Definition,
    CodeAction,
    Rename,
    Formatting,
    SignatureHelp,
    Shutdown,
}

/// Evento asíncrono enviado desde el hilo lector de un [`LspClient`] hacia [`crate::lsp::LspManager`].
#[derive(Debug)]
pub(crate) enum LspIncoming {
    Initialized {
        kind: LspServerKind,
        pid: u32,
        server_name: String,
        trigger_chars: Vec<char>,
        signature_trigger_chars: Vec<char>,
    },
    Diagnostics {
        uri: String,
        diagnostics: Vec<LspDiagnostic>,
    },
    Completion {
        request_id: u64,
        items: Vec<LspCompletionItem>,
    },
    Hover {
        request_id: u64,
        hover: Option<LspHover>,
    },
    Definition {
        request_id: u64,
        locations: Vec<LspLocation>,
    },
    CodeActions {
        request_id: u64,
        actions: Vec<LspCodeAction>,
    },
    Rename {
        request_id: u64,
        edit: LspWorkspaceEdit,
        error: Option<String>,
    },
    Formatting {
        request_id: u64,
        edits: Vec<LspTextEdit>,
    },
    SignatureHelp {
        request_id: u64,
        help: Option<LspSignatureHelp>,
    },
    Exited {
        kind: LspServerKind,
        pid: u32,
        reason: String,
    },
}

/// Cliente activo conectado a un proceso servidor LSP mediante pipes `stdin`/`stdout`.
pub(crate) struct LspClient {
    pub pid: u32,
    pub server_name: String,
    pub program_path: PathBuf,
    pub command_line: String,
    pub initialized: bool,
    pub trigger_chars: Vec<char>,
    pub signature_trigger_chars: Vec<char>,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, PendingRequestKind>>>,
    write_tx: Sender<String>,
    child: Mutex<Child>,
}

impl LspClient {
    /// Arranca el servidor definido por `spec` e inicia el handshake `initialize`.
    pub fn spawn(
        kind: LspServerKind,
        spec: &LspServerSpec,
        workspace_root: &Path,
        incoming_tx: Sender<LspIncoming>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            .current_dir(workspace_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("No se pudo iniciar {}: {e}", spec.display_name))?;

        let pid = child.id();
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Sin stdin en proceso LSP".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Sin stdout en proceso LSP".to_string())?;

        let (write_tx, write_rx) = mpsc::channel::<String>();
        let pending: Arc<Mutex<HashMap<u64, PendingRequestKind>>> =
            Arc::new(Mutex::new(HashMap::new()));

        // Hilo escritor: envía mensajes JSON-RPC en orden con framing `Content-Length`.
        thread::spawn(move || {
            while let Ok(body) = write_rx.recv() {
                let framed = encode_jsonrpc_message(&body);
                if stdin.write_all(&framed).is_err() || stdin.flush().is_err() {
                    break;
                }
            }
        });

        // Hilo lector: procesa respuestas, notificaciones y peticiones inversas del servidor.
        let reader_pending = Arc::clone(&pending);
        let reader_write_tx = write_tx.clone();
        let default_name = spec.display_name.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let body = match read_jsonrpc_message(&mut reader) {
                    Ok(Some(msg)) => msg,
                    Ok(None) => break,
                    Err(_) => break,
                };
                let Ok(msg) = serde_json::from_str::<Value>(&body) else {
                    continue;
                };

                let has_id = msg.get("id").is_some();
                let method = msg.get("method").and_then(Value::as_str);

                // 1. Petición enviada por el servidor hacia el cliente (tiene `id` y `method`).
                if has_id && method.is_some() {
                    handle_server_request(&msg, &reader_write_tx);
                    continue;
                }

                // 2. Notificación del servidor (`method` sin `id`).
                if let Some(method_name) = method {
                    if method_name == "textDocument/publishDiagnostics" {
                        if let Some(params) = msg.get("params") {
                            if let Some(uri) = params.get("uri").and_then(Value::as_str) {
                                let diagnostics = parse_diagnostics(params);
                                let _ = incoming_tx.send(LspIncoming::Diagnostics {
                                    uri: uri.to_string(),
                                    diagnostics,
                                });
                                wake();
                            }
                        }
                    }
                    continue;
                }

                // 3. Respuesta a una petición nuestra (`id` sin `method`).
                let Some(resp_id) = msg.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let req_kind = reader_pending
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&resp_id));
                let Some(req_kind) = req_kind else {
                    continue;
                };

                let result = msg.get("result").unwrap_or(&Value::Null);
                let error_msg = msg
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                match req_kind {
                    PendingRequestKind::Initialize => {
                        let server_name = result
                            .get("serverInfo")
                            .and_then(|s| s.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or(&default_name)
                            .to_string();
                        let trigger_chars = extract_trigger_chars(result);
                        let signature_trigger_chars = extract_signature_trigger_chars(result);
                        let _ = incoming_tx.send(LspIncoming::Initialized {
                            kind,
                            pid,
                            server_name,
                            trigger_chars,
                            signature_trigger_chars,
                        });
                        wake();
                    }
                    PendingRequestKind::Completion => {
                        let items = parse_completion_items(result);
                        let _ = incoming_tx.send(LspIncoming::Completion {
                            request_id: resp_id,
                            items,
                        });
                        wake();
                    }
                    PendingRequestKind::Hover => {
                        let hover = parse_hover(result);
                        let _ = incoming_tx.send(LspIncoming::Hover {
                            request_id: resp_id,
                            hover,
                        });
                        wake();
                    }
                    PendingRequestKind::Definition => {
                        let locations = parse_definition_locations(result);
                        let _ = incoming_tx.send(LspIncoming::Definition {
                            request_id: resp_id,
                            locations,
                        });
                        wake();
                    }
                    PendingRequestKind::CodeAction => {
                        let actions = parse_code_actions(result);
                        let _ = incoming_tx.send(LspIncoming::CodeActions {
                            request_id: resp_id,
                            actions,
                        });
                        wake();
                    }
                    PendingRequestKind::Rename => {
                        let edit = parse_workspace_edit(result);
                        let _ = incoming_tx.send(LspIncoming::Rename {
                            request_id: resp_id,
                            edit,
                            error: error_msg,
                        });
                        wake();
                    }
                    PendingRequestKind::Formatting => {
                        let edits = parse_text_edits(result);
                        let _ = incoming_tx.send(LspIncoming::Formatting {
                            request_id: resp_id,
                            edits,
                        });
                        wake();
                    }
                    PendingRequestKind::SignatureHelp => {
                        let help = parse_signature_help(result);
                        let _ = incoming_tx.send(LspIncoming::SignatureHelp {
                            request_id: resp_id,
                            help,
                        });
                        wake();
                    }
                    PendingRequestKind::Shutdown => {}
                }
            }

            let _ = incoming_tx.send(LspIncoming::Exited {
                kind,
                pid,
                reason: "Conexión LSP cerrada".into(),
            });
            wake();
        });

        let client = Self {
            pid,
            server_name: spec.display_name.clone(),
            program_path: spec.program.clone(),
            command_line: spec.command_line(),
            initialized: false,
            trigger_chars: default_trigger_chars(kind),
            signature_trigger_chars: vec!['(', ','],
            next_id: AtomicU64::new(1),
            pending,
            write_tx,
            child: Mutex::new(child),
        };

        client.send_initialize(workspace_root);
        Ok(client)
    }

    fn send_initialize(&self, workspace_root: &Path) {
        let root_uri = path_to_file_uri(workspace_root);
        let folder_name = workspace_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "workspace".to_string());

        let params = json!({
            "processId": std::process::id(),
            "clientInfo": {
                "name": "Fragua",
                "version": env!("CARGO_PKG_VERSION")
            },
            "rootPath": workspace_root.to_string_lossy(),
            "rootUri": root_uri,
            "workspaceFolders": [{
                "uri": root_uri,
                "name": folder_name
            }],
            "capabilities": {
                "workspace": {
                    "workspaceFolders": true,
                    "configuration": true
                },
                "textDocument": {
                    "synchronization": {
                        "dynamicRegistration": false,
                        "willSave": false,
                        "willSaveWaitUntil": false,
                        "didSave": true
                    },
                    "completion": {
                        "dynamicRegistration": false,
                        "completionItem": {
                            "snippetSupport": true,
                            "documentationFormat": ["plaintext", "markdown"],
                            "insertReplaceSupport": false
                        }
                    },
                    "hover": {
                        "dynamicRegistration": false,
                        "contentFormat": ["plaintext", "markdown"]
                    },
                    "definition": {
                        "dynamicRegistration": false,
                        "linkSupport": true
                    },
                    "codeAction": {
                        "dynamicRegistration": false,
                        "codeActionLiteralSupport": {
                            "codeActionKind": {
                                "valueSet": ["", "quickfix", "refactor", "source"]
                            }
                        }
                    },
                    "rename": {
                        "dynamicRegistration": false,
                        "prepareSupport": false
                    },
                    "formatting": {
                        "dynamicRegistration": false
                    },
                    "signatureHelp": {
                        "dynamicRegistration": false,
                        "signatureInformation": {
                            "documentationFormat": ["plaintext", "markdown"],
                            "parameterInformation": {
                                "labelOffsetSupport": true
                            },
                            "activeParameterSupport": true
                        }
                    },
                    "publishDiagnostics": {
                        "relatedInformation": false
                    }
                }
            }
        });
        let _ = self.send_request("initialize", params, PendingRequestKind::Initialize);
    }

    pub fn send_initialized(&self) {
        self.send_notification("initialized", json!({}));
    }

    pub fn did_open(&self, uri: &str, language_id: &str, version: i32, text: &str) {
        self.send_notification(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": language_id,
                    "version": version,
                    "text": text
                }
            }),
        );
    }

    pub fn did_change(&self, uri: &str, version: i32, text: &str) {
        self.send_notification(
            "textDocument/didChange",
            json!({
                "textDocument": {
                    "uri": uri,
                    "version": version
                },
                "contentChanges": [{
                    "text": text
                }]
            }),
        );
    }

    pub fn did_save(&self, uri: &str, text: &str) {
        self.send_notification(
            "textDocument/didSave",
            json!({
                "textDocument": { "uri": uri },
                "text": text
            }),
        );
    }

    pub fn did_close(&self, uri: &str) {
        self.send_notification(
            "textDocument/didClose",
            json!({
                "textDocument": { "uri": uri }
            }),
        );
    }

    pub fn request_completion(&self, uri: &str, pos: LspPosition) -> u64 {
        self.send_request(
            "textDocument/completion",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": pos.line, "character": pos.character }
            }),
            PendingRequestKind::Completion,
        )
    }

    pub fn request_hover(&self, uri: &str, pos: LspPosition) -> u64 {
        self.send_request(
            "textDocument/hover",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": pos.line, "character": pos.character }
            }),
            PendingRequestKind::Hover,
        )
    }

    pub fn request_definition(&self, uri: &str, pos: LspPosition) -> u64 {
        self.send_request(
            "textDocument/definition",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": pos.line, "character": pos.character }
            }),
            PendingRequestKind::Definition,
        )
    }

    pub fn request_code_action(
        &self,
        uri: &str,
        range: LspRange,
        diagnostics: &[LspDiagnostic],
    ) -> u64 {
        let diag_json: Vec<Value> = diagnostics
            .iter()
            .filter(|d| {
                d.range.end.line >= range.start.line && d.range.start.line <= range.end.line
            })
            .map(|d| {
                let mut obj = json!({
                    "range": {
                        "start": { "line": d.range.start.line, "character": d.range.start.character },
                        "end": { "line": d.range.end.line, "character": d.range.end.character }
                    },
                    "severity": d.severity as u64,
                    "message": d.message
                });
                if let Some(src) = &d.source {
                    obj["source"] = Value::String(src.clone());
                }
                if let Some(code) = &d.code {
                    obj["code"] = Value::String(code.clone());
                }
                obj
            })
            .collect();

        self.send_request(
            "textDocument/codeAction",
            json!({
                "textDocument": { "uri": uri },
                "range": {
                    "start": { "line": range.start.line, "character": range.start.character },
                    "end": { "line": range.end.line, "character": range.end.character }
                },
                "context": {
                    "diagnostics": diag_json
                }
            }),
            PendingRequestKind::CodeAction,
        )
    }

    pub fn request_rename(&self, uri: &str, pos: LspPosition, new_name: &str) -> u64 {
        self.send_request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": pos.line, "character": pos.character },
                "newName": new_name
            }),
            PendingRequestKind::Rename,
        )
    }

    pub fn request_formatting(&self, uri: &str, tab_size: usize, insert_spaces: bool) -> u64 {
        self.send_request(
            "textDocument/formatting",
            json!({
                "textDocument": { "uri": uri },
                "options": {
                    "tabSize": tab_size,
                    "insertSpaces": insert_spaces
                }
            }),
            PendingRequestKind::Formatting,
        )
    }

    pub fn request_signature_help(&self, uri: &str, pos: LspPosition) -> u64 {
        self.send_request(
            "textDocument/signatureHelp",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": pos.line, "character": pos.character }
            }),
            PendingRequestKind::SignatureHelp,
        )
    }

    pub fn send_request(&self, method: &str, params: Value, kind: PendingRequestKind) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut map) = self.pending.lock() {
            map.insert(id, kind);
        }
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        })
        .to_string();
        let _ = self.write_tx.send(body);
        id
    }

    pub fn send_notification(&self, method: &str, params: Value) {
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        })
        .to_string();
        let _ = self.write_tx.send(body);
    }

    /// Solicita cierre limpio y asegura que el proceso hijo termine sin dejar procesos huérfanos.
    pub fn shutdown(&self) {
        let _ = self.send_request("shutdown", Value::Null, PendingRequestKind::Shutdown);
        self.send_notification("exit", Value::Null);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Responde automáticamente peticiones del servidor para evitar bloqueos en el protocolo.
fn handle_server_request(msg: &Value, write_tx: &Sender<String>) {
    let Some(id) = msg.get("id") else {
        return;
    };
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let result = if method == "workspace/configuration" {
        let count = msg
            .get("params")
            .and_then(|p| p.get("items"))
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(1);
        Value::Array(vec![json!({}); count])
    } else {
        Value::Null
    };

    let reply = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
    .to_string();
    let _ = write_tx.send(reply);
}

fn extract_trigger_chars(init_result: &Value) -> Vec<char> {
    let mut out = Vec::new();
    if let Some(arr) = init_result
        .get("capabilities")
        .and_then(|c| c.get("completionProvider"))
        .and_then(|cp| cp.get("triggerCharacters"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(s) = item.as_str()
                && let Some(ch) = s.chars().next()
                && !out.contains(&ch)
            {
                out.push(ch);
            }
        }
    }
    out
}

fn extract_signature_trigger_chars(init_result: &Value) -> Vec<char> {
    let mut out = Vec::new();
    if let Some(arr) = init_result
        .get("capabilities")
        .and_then(|c| c.get("signatureHelpProvider"))
        .and_then(|sp| sp.get("triggerCharacters"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(s) = item.as_str()
                && let Some(ch) = s.chars().next()
                && !out.contains(&ch)
            {
                out.push(ch);
            }
        }
    }
    out
}

fn default_trigger_chars(kind: LspServerKind) -> Vec<char> {
    match kind {
        LspServerKind::Rust => vec!['.', ':'],
        LspServerKind::Bash => vec!['$', '/'],
        LspServerKind::TypeScript => vec!['.', '/', '"', '\''],
        LspServerKind::Php => vec!['>', ':', '$', '\\'],
        LspServerKind::Python => vec!['.', '@'],
        LspServerKind::Json => vec!['"', ':'],
        LspServerKind::Toml => vec!['.', '=', '['],
        LspServerKind::Css => vec![':', '-', '.'],
    }
}
