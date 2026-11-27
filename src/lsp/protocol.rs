//! Tipos, codificación JSON-RPC 2.0 y utilidades del protocolo LSP 3.17 (`lsp::protocol`).
//!
//! Implementado directamente sobre `serde_json` sin runtimes pesados:
//! - Framing estándar `Content-Length: N\r\n\r\n<json>`.
//! - Conversión segura entre rutas POSIX y URIs `file://...` (con percent-encoding).
//! - Conversión exacta entre índices de carácter Rust y columnas UTF-16 de LSP.
//! - Parsers tolerantes para `publishDiagnostics`, `completion`, `hover` y `definition`.

use std::io::{self, BufRead};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Posición 0-based en el protocolo LSP (`character` expresado en unidades UTF-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

/// Rango `[start, end)` en un documento según LSP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LspRange {
    pub start: LspPosition,
    pub end: LspPosition,
}

/// Severidad de diagnóstico según la especificación LSP (`DiagnosticSeverity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LspSeverity {
    Error = 1,
    Warning = 2,
    Information = 3,
    Hint = 4,
}

impl LspSeverity {
    pub fn from_u64(v: u64) -> Self {
        match v {
            1 => Self::Error,
            2 => Self::Warning,
            3 => Self::Information,
            _ => Self::Hint,
        }
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Aviso",
            Self::Information => "Info",
            Self::Hint => "Sugerencia",
        }
    }
}

/// Diagnóstico publicado por un servidor LSP para un documento concreto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDiagnostic {
    pub range: LspRange,
    pub severity: LspSeverity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
}

/// Edición puntual asociada a una sugerencia de autocompletado (`TextEdit`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspTextEdit {
    pub range: LspRange,
    pub new_text: String,
}

/// Elemento individual de autocompletado devuelto por `textDocument/completion`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCompletionItem {
    pub label: String,
    pub insert_text: String,
    pub filter_text: String,
    pub kind: Option<u32>,
    pub detail: Option<String>,
    pub text_edit: Option<LspTextEdit>,
}

/// Ubicación destino para `textDocument/definition`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLocation {
    pub path: PathBuf,
    pub range: LspRange,
}

/// Contenido formateado de documentación devuelto por `textDocument/hover`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspHover {
    pub lines: Vec<String>,
}

// ─── Framing JSON-RPC 2.0 ────────────────────────────────────────────────────

/// Empaqueta un cuerpo JSON con la cabecera estándar `Content-Length` de LSP.
pub fn encode_jsonrpc_message(body: &str) -> Vec<u8> {
    let header = format!("Content-Length: {}\r\n\r\n", body.len());
    let mut out = Vec::with_capacity(header.len() + body.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(body.as_bytes());
    out
}

/// Lee un mensaje JSON-RPC completo desde `reader`. Devuelve `Ok(None)` al alcanzar EOF.
pub fn read_jsonrpc_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("Content-Length") {
                if let Ok(len) = val.trim().parse::<usize>() {
                    content_length = Some(len);
                }
            }
        }
    }

    let Some(len) = content_length else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

// ─── Conversión de URIs `file://` ────────────────────────────────────────────

/// Convierte una ruta local en un URI `file://` con percent-encoding seguro.
pub fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 16);
    out.push_str("file://");
    if !raw.starts_with('/') {
        out.push('/');
    }
    for byte in raw.as_bytes() {
        let b = *byte;
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Convierte un URI `file://` de vuelta a [`PathBuf`] decodificando `%XX`.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = path_part.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                decoded.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8(decoded).ok()?;
    Some(PathBuf::from(s))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ─── Conversión de Columnas UTF-16 ↔ Índice de Carácter ──────────────────────

/// Convierte una columna basada en `char` (0-based) de `line` a unidades UTF-16 de LSP.
pub fn char_col_to_utf16_col(line: &str, char_col: usize) -> u32 {
    line.chars()
        .take(char_col)
        .map(|c| c.len_utf16() as u32)
        .sum()
}

/// Convierte una columna UTF-16 de LSP a índice de carácter `char` (0-based) en `line`.
pub fn utf16_col_to_char_col(line: &str, utf16_col: u32) -> usize {
    let mut u16_acc = 0u32;
    for (idx, ch) in line.chars().enumerate() {
        if u16_acc >= utf16_col {
            return idx;
        }
        u16_acc += ch.len_utf16() as u32;
    }
    line.chars().count()
}

// ─── Parsers de Respuestas LSP ───────────────────────────────────────────────

fn parse_position(val: &Value) -> Option<LspPosition> {
    Some(LspPosition {
        line: val.get("line")?.as_u64()? as u32,
        character: val.get("character")?.as_u64()? as u32,
    })
}

fn parse_range(val: &Value) -> Option<LspRange> {
    Some(LspRange {
        start: parse_position(val.get("start")?)?,
        end: parse_position(val.get("end")?)?,
    })
}

/// Parsea el arreglo `diagnostics` de una notificación `textDocument/publishDiagnostics`.
pub fn parse_diagnostics(params: &Value) -> Vec<LspDiagnostic> {
    let Some(arr) = params.get("diagnostics").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(range) = item.get("range").and_then(parse_range) else {
            continue;
        };
        let message = item
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if message.is_empty() {
            continue;
        }
        let severity = item
            .get("severity")
            .and_then(Value::as_u64)
            .map(LspSeverity::from_u64)
            .unwrap_or(LspSeverity::Error);
        let source = item
            .get("source")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let code = item.get("code").and_then(|c| {
            c.as_str()
                .map(ToOwned::to_owned)
                .or_else(|| c.as_i64().map(|n| n.to_string()))
        });
        out.push(LspDiagnostic {
            range,
            severity,
            message,
            source,
            code,
        });
    }
    out.sort_by_key(|d| (d.range.start.line, d.range.start.character, d.severity));
    out
}

/// Parsea una respuesta de `textDocument/completion` (`CompletionItem[]` o `CompletionList`).
pub fn parse_completion_items(result: &Value) -> Vec<LspCompletionItem> {
    let arr = if let Some(a) = result.as_array() {
        a
    } else if let Some(a) = result.get("items").and_then(Value::as_array) {
        a
    } else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(arr.len().min(200));
    for item in arr.iter().take(200) {
        let Some(label) = item.get("label").and_then(Value::as_str) else {
            continue;
        };
        if label.is_empty() {
            continue;
        }
        let is_snippet = item
            .get("insertTextFormat")
            .and_then(Value::as_u64)
            .is_some_and(|f| f == 2);

        let text_edit = item.get("textEdit").and_then(|te| {
            let range = te
                .get("range")
                .or_else(|| te.get("insert"))
                .and_then(parse_range)?;
            let raw_new = te.get("newText").and_then(Value::as_str)?;
            let new_text = if is_snippet {
                strip_snippet_placeholders(raw_new)
            } else {
                raw_new.to_string()
            };
            Some(LspTextEdit { range, new_text })
        });

        let raw_insert = item
            .get("insertText")
            .and_then(Value::as_str)
            .unwrap_or(label);
        let insert_text = if is_snippet {
            strip_snippet_placeholders(raw_insert)
        } else {
            raw_insert.to_string()
        };

        let filter_text = item
            .get("filterText")
            .and_then(Value::as_str)
            .unwrap_or(label)
            .to_string();

        let kind = item.get("kind").and_then(Value::as_u64).map(|k| k as u32);
        let detail = item
            .get("detail")
            .and_then(Value::as_str)
            .map(|d| d.lines().next().unwrap_or("").trim().to_string())
            .filter(|d| !d.is_empty());

        out.push(LspCompletionItem {
            label: label.to_string(),
            insert_text,
            filter_text,
            kind,
            detail,
            text_edit,
        });
    }
    out
}

/// Limpia placeholders básicos de snippets LSP (`$0`, `$1`, `${1:nombre}`, `\$`) a texto plano.
pub fn strip_snippet_placeholders(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if matches!(next, '$' | '}' | '\\') {
                out.push(next);
                i += 2;
                continue;
            }
        }
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1].is_ascii_digit() {
                i += 2;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                continue;
            }
            if chars[i + 1] == '{' {
                // Buscar `${N:texto}` o `${N}` o `${N|a,b|}`
                let mut j = i + 2;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ':' {
                    j += 1;
                    let start = j;
                    let mut depth = 1usize;
                    while j < chars.len() && depth > 0 {
                        if chars[j] == '{' {
                            depth += 1;
                        } else if chars[j] == '}' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        j += 1;
                    }
                    let inner: String = chars[start..j].iter().collect();
                    out.push_str(&strip_snippet_placeholders(&inner));
                    i = (j + 1).min(chars.len());
                    continue;
                } else if j < chars.len() && chars[j] == '|' {
                    j += 1;
                    let start = j;
                    while j < chars.len() && chars[j] != ',' && chars[j] != '|' && chars[j] != '}' {
                        j += 1;
                    }
                    for &c in &chars[start..j] {
                        out.push(c);
                    }
                    while j < chars.len() && chars[j] != '}' {
                        j += 1;
                    }
                    i = (j + 1).min(chars.len());
                    continue;
                } else if j < chars.len() && chars[j] == '}' {
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Etiqueta corta de tipo de autocompletado (`CompletionItemKind`).
pub fn completion_kind_tag(kind: Option<u32>) -> &'static str {
    match kind {
        Some(1) => "txt",
        Some(2) => "mth",
        Some(3) => "fn ",
        Some(4) => "new",
        Some(5) => "fld",
        Some(6) => "var",
        Some(7) => "cls",
        Some(8) => "ifc",
        Some(9) => "mod",
        Some(10) => "prp",
        Some(11) => "uni",
        Some(12) => "val",
        Some(13) => "enm",
        Some(14) => "kw ",
        Some(15) => "snp",
        Some(16) => "col",
        Some(17) => "fil",
        Some(18) => "ref",
        Some(19) => "dir",
        Some(20) => "evl",
        Some(21) => "cst",
        Some(22) => "str",
        Some(23) => "evt",
        Some(24) => "opr",
        Some(25) => "typ",
        _ => "sym",
    }
}

/// Parsea una respuesta `textDocument/hover` a líneas legibles para mostrar en la tarjeta flotante.
pub fn parse_hover(result: &Value) -> Option<LspHover> {
    if result.is_null() {
        return None;
    }
    let contents = result.get("contents")?;
    let mut raw_blocks: Vec<String> = Vec::new();

    if let Some(s) = contents.as_str() {
        raw_blocks.push(s.to_string());
    } else if let Some(obj) = contents.as_object() {
        if let Some(val) = obj.get("value").and_then(Value::as_str) {
            raw_blocks.push(val.to_string());
        }
    } else if let Some(arr) = contents.as_array() {
        for entry in arr {
            if let Some(s) = entry.as_str() {
                raw_blocks.push(s.to_string());
            } else if let Some(val) = entry.get("value").and_then(Value::as_str) {
                raw_blocks.push(val.to_string());
            }
        }
    }

    let mut lines: Vec<String> = Vec::new();
    for block in raw_blocks {
        for line in block.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("```") {
                continue;
            }
            if trimmed == "---" {
                continue;
            }
            if trimmed.is_empty() && lines.last().is_some_and(String::is_empty) {
                continue;
            }
            lines.push(line.trim_end().to_string());
            if lines.len() >= 14 {
                break;
            }
        }
        if lines.len() >= 14 {
            break;
        }
    }
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }

    if lines.is_empty() {
        None
    } else {
        Some(LspHover { lines })
    }
}

/// Parsea una respuesta `textDocument/definition` (`Location`, `Location[]` o `LocationLink[]`).
pub fn parse_definition_locations(result: &Value) -> Vec<LspLocation> {
    let mut out = Vec::new();
    if result.is_null() {
        return out;
    }

    let parse_one = |val: &Value| -> Option<LspLocation> {
        // Location estándar: { uri, range }
        if let (Some(uri), Some(range)) = (
            val.get("uri").and_then(Value::as_str),
            val.get("range").and_then(parse_range),
        ) {
            let path = file_uri_to_path(uri)?;
            return Some(LspLocation { path, range });
        }
        // LocationLink: { targetUri, targetSelectionRange | targetRange }
        if let Some(uri) = val.get("targetUri").and_then(Value::as_str) {
            let range = val
                .get("targetSelectionRange")
                .or_else(|| val.get("targetRange"))
                .and_then(parse_range)?;
            let path = file_uri_to_path(uri)?;
            return Some(LspLocation { path, range });
        }
        None
    };

    if let Some(arr) = result.as_array() {
        for item in arr {
            if let Some(loc) = parse_one(item) {
                out.push(loc);
            }
        }
    } else if let Some(loc) = parse_one(result) {
        out.push(loc);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn jsonrpc_framing_roundtrip() {
        let body = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let framed = encode_jsonrpc_message(body);
        let mut cursor = Cursor::new(framed);
        let decoded = read_jsonrpc_message(&mut cursor).unwrap();
        assert_eq!(decoded.as_deref(), Some(body));
        assert_eq!(read_jsonrpc_message(&mut cursor).unwrap(), None);
    }

    #[test]
    fn file_uri_roundtrip_with_spaces_and_unicode() {
        let path = Path::new("/home/sabo/Mi Proyecto/código test.rs");
        let uri = path_to_file_uri(path);
        assert!(uri.starts_with("file:///home/sabo/Mi%20Proyecto/"));
        let back = file_uri_to_path(&uri).unwrap();
        assert_eq!(back, path);
    }

    #[test]
    fn utf16_and_char_column_conversions() {
        // '🦀' ocupa 1 char en Rust pero 2 unidades UTF-16 en LSP
        let line = "let s = \"🦀á\";";
        let col_after_crab = 10; // 'l','e','t',' ','s',' ','=',' ','"','🦀' -> índice 10 es 'á'
        let u16_col = char_col_to_utf16_col(line, col_after_crab);
        assert_eq!(u16_col, 11);
        assert_eq!(utf16_col_to_char_col(line, u16_col), col_after_crab);
    }

    #[test]
    fn strips_snippet_placeholders_cleanly() {
        assert_eq!(
            strip_snippet_placeholders("println!(\"${1:hola}\", ${2:val})$0"),
            "println!(\"hola\", val)"
        );
        assert_eq!(
            strip_snippet_placeholders("echo \\$HOME ${1|foo,bar|}"),
            "echo $HOME foo"
        );
    }

    #[test]
    fn parses_diagnostics_completions_hover_and_definitions() {
        let diag_json: Value = serde_json::json!({
            "uri": "file:///tmp/main.rs",
            "diagnostics": [
                {
                    "range": { "start": { "line": 3, "character": 4 }, "end": { "line": 3, "character": 9 } },
                    "severity": 1,
                    "source": "rustc",
                    "code": "E0425",
                    "message": "cannot find value `foo`"
                }
            ]
        });
        let diags = parse_diagnostics(&diag_json);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, LspSeverity::Error);
        assert_eq!(diags[0].message, "cannot find value `foo`");

        let comp_json: Value = serde_json::json!({
            "isIncomplete": false,
            "items": [
                {
                    "label": "println!",
                    "kind": 15,
                    "detail": "macro_rules!",
                    "insertTextFormat": 2,
                    "insertText": "println!(\"$1\")$0"
                }
            ]
        });
        let items = parse_completion_items(&comp_json);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].insert_text, "println!(\"\")");

        let hover_json: Value = serde_json::json!({
            "contents": { "kind": "markdown", "value": "```rust\nfn main()\n```\n---\nPunto de entrada" }
        });
        let hover = parse_hover(&hover_json).unwrap();
        assert_eq!(hover.lines, vec!["fn main()", "Punto de entrada"]);

        let def_json: Value = serde_json::json!([
            {
                "targetUri": "file:///tmp/lib.rs",
                "targetSelectionRange": {
                    "start": { "line": 10, "character": 7 },
                    "end": { "line": 10, "character": 12 }
                }
            }
        ]);
        let defs = parse_definition_locations(&def_json);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].path, PathBuf::from("/tmp/lib.rs"));
        assert_eq!(defs[0].range.start.line, 10);
    }
}
