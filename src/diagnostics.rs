//! Motor de diagnósticos y consejos de error en tiempo real (`diagnostics`).
//!
//! Combina dos fuentes complementarias sin caché en disco:
//! 1. **Análisis sintáctico instantáneo en memoria (`tree-sitter`)**: detecta errores de
//!    sintaxis, tokens faltantes (`;`, `)`, `}`, `]`, comillas, etc.) y delimitadores sin
//!    cerrar en tiempo real al escribir para los 11 lenguajes soportados, incluso sin
//!    servidor LSP instalado o en archivos sin guardar.
//! 2. **Diagnósticos semánticos LSP**: enriquece los errores/avisos de `rust-analyzer`,
//!    `typescript-language-server`, `intelephense` y `bash-language-server` con consejos
//!    prácticos legibles en español.

use tree_sitter::{Node, Parser, Point};

use crate::lsp::protocol::{LspDiagnostic, LspPosition, LspRange, LspSeverity};
use crate::syntax::Language;

/// Límite superior de diagnósticos sintácticos por documento para mantener 60 FPS fluidos.
const MAX_SYNTAX_DIAGNOSTICS: usize = 64;

/// Diagnóstico unificado (LSP o sintaxis en vivo) listo para renderizado y consejos inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeDiagnostic {
    pub range: LspRange,
    pub severity: LspSeverity,
    pub message: String,
    pub advice: Option<String>,
    pub source: String,
    pub code: Option<String>,
}

impl CodeDiagnostic {
    /// Texto compacto para mostrar al final de la línea (Error Lens).
    pub fn inline_summary(&self) -> String {
        let icon = match self.severity {
            LspSeverity::Error => "✖",
            LspSeverity::Warning => "⚠",
            LspSeverity::Information => "ℹ",
            LspSeverity::Hint => "💡",
        };
        if let Some(advice) = &self.advice {
            if self.message.chars().count() + advice.chars().count() <= 84 {
                return format!("{icon} {} · {}", self.message, advice);
            }
        }
        format!("{icon} {}", self.message)
    }
}

/// Analizador sintáctico incremental por revisión del documento usando `tree-sitter`.
pub struct SyntaxDiagnostics {
    parser: Parser,
    last_revision: u64,
    last_language: Language,
    has_checked: bool,
    syntax_diags: Vec<CodeDiagnostic>,
}

impl Default for SyntaxDiagnostics {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntaxDiagnostics {
    pub fn new() -> Self {
        Self {
            parser: Parser::new(),
            last_revision: 0,
            last_language: Language::PlainText,
            has_checked: false,
            syntax_diags: Vec::new(),
        }
    }

    /// Re-analiza el buffer solo si cambió la revisión del documento o el lenguaje activo.
    pub fn check_if_needed<F>(&mut self, revision: u64, language: Language, get_text: F)
    where
        F: FnOnce() -> String,
    {
        if self.has_checked && self.last_revision == revision && self.last_language == language {
            return;
        }
        self.last_revision = revision;
        self.last_language = language;
        self.has_checked = true;
        self.syntax_diags.clear();

        let Some(ts_lang) = language.tree_sitter_language() else {
            return;
        };
        if self.parser.set_language(&ts_lang).is_err() {
            return;
        }

        let text = get_text();
        if text.trim().is_empty() {
            return;
        }

        let Some(tree) = self.parser.parse(&text, None) else {
            return;
        };

        let root = tree.root_node();
        if !root.has_error() {
            return;
        }

        let lines: Vec<&str> = text.split('\n').collect();
        let unclosed_delims = find_unclosed_delimiters(&text, language);
        let mut collected: Vec<CodeDiagnostic> = Vec::new();
        collect_syntax_errors(
            root,
            &text,
            &lines,
            language,
            &unclosed_delims,
            &mut collected,
        );

        // Si tree-sitter marcó `has_error()` pero ningún nodo hoja quedó registrado
        // (caso raro en recuperación EOF), añadir el primer delimitador sin cerrar.
        if collected.is_empty() {
            if let Some(&(open_ch, open_line, open_col)) = unclosed_delims.last() {
                let expected = closing_for(open_ch);
                let pos = LspPosition {
                    line: open_line as u32,
                    character: open_col as u32,
                };
                collected.push(CodeDiagnostic {
                    range: LspRange {
                        start: pos,
                        end: LspPosition {
                            line: pos.line,
                            character: pos.character + 1,
                        },
                    },
                    severity: LspSeverity::Error,
                    message: format!("'{open_ch}' sin cerrar"),
                    advice: Some(format!("Cierra el bloque o expresión con '{expected}'")),
                    source: "syntax".into(),
                    code: None,
                });
            }
        }

        collected.sort_by_key(|d| (d.range.start.line, d.range.start.character, d.severity));
        collected.dedup_by(|a, b| {
            a.range.start.line == b.range.start.line
                && a.range.start.character == b.range.start.character
                && a.message == b.message
        });
        self.syntax_diags = collected;
    }

    /// Diagnósticos sintácticos en memoria del documento actual.
    pub fn diagnostics(&self) -> &[CodeDiagnostic] {
        &self.syntax_diags
    }
}

/// Combina diagnósticos de LSP (prioritarios) con diagnósticos sintácticos `tree-sitter` en vivo.
pub fn merge_diagnostics(
    lsp_diags: &[LspDiagnostic],
    syntax_diags: &[CodeDiagnostic],
) -> Vec<CodeDiagnostic> {
    let mut out = Vec::with_capacity(lsp_diags.len() + syntax_diags.len());

    for d in lsp_diags {
        let advice = advise_for_lsp_diagnostic(d);
        out.push(CodeDiagnostic {
            range: d.range,
            severity: d.severity,
            message: d.message.clone(),
            advice,
            source: d.source.clone().unwrap_or_else(|| "lsp".into()),
            code: d.code.clone(),
        });
    }

    // Añadir errores de sintaxis en vivo en líneas donde LSP aún no reportó un Error.
    for sd in syntax_diags {
        let already_covered = lsp_diags.iter().any(|ld| {
            ld.severity == LspSeverity::Error
                && ld.range.start.line <= sd.range.start.line
                && sd.range.start.line <= ld.range.end.line
        });
        if !already_covered {
            out.push(sd.clone());
        }
    }

    out.sort_by_key(|d| (d.range.start.line, d.range.start.character, d.severity));
    out
}

/// Cuenta `(errores, avisos)` en una lista de diagnósticos unificados.
pub fn diagnostic_counts(diags: &[CodeDiagnostic]) -> (usize, usize) {
    let mut errors = 0usize;
    let mut warnings = 0usize;
    for d in diags {
        match d.severity {
            LspSeverity::Error => errors += 1,
            LspSeverity::Warning => warnings += 1,
            _ => {}
        }
    }
    (errors, warnings)
}

/// Devuelve el diagnóstico más severo que cubre `line` (0-based), si existe.
pub fn diagnostic_on_line(diags: &[CodeDiagnostic], line: usize) -> Option<&CodeDiagnostic> {
    let line_u32 = line as u32;
    diags
        .iter()
        .filter(|d| d.range.start.line <= line_u32 && line_u32 <= d.range.end.line)
        .min_by_key(|d| d.severity)
}

/// Devuelve el siguiente o anterior diagnóstico respecto a `(cur_line, cur_utf16_col)`.
pub fn adjacent_diagnostic(
    diags: &[CodeDiagnostic],
    cur_line: usize,
    cur_utf16_col: usize,
    forward: bool,
) -> Option<&CodeDiagnostic> {
    if diags.is_empty() {
        return None;
    }
    let cur = (cur_line as u32, cur_utf16_col as u32);
    if forward {
        diags
            .iter()
            .find(|d| (d.range.start.line, d.range.start.character) > cur)
            .or_else(|| diags.first())
    } else {
        diags
            .iter()
            .rev()
            .find(|d| (d.range.start.line, d.range.start.character) < cur)
            .or_else(|| diags.last())
    }
}

// ─── Recorrido AST y Generación de Consejos ──────────────────────────────────

fn collect_syntax_errors(
    root: Node<'_>,
    source: &str,
    lines: &[&str],
    language: Language,
    unclosed_delims: &[(char, usize, usize)],
    out: &mut Vec<CodeDiagnostic>,
) {
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if out.len() >= MAX_SYNTAX_DIAGNOSTICS {
            break;
        }
        if !node.has_error() && !node.is_error() && !node.is_missing() {
            continue;
        }

        if node.is_missing() {
            let (message, advice) = describe_missing_node(node, language, unclosed_delims);
            let range = node_to_lsp_range(node, lines);
            out.push(CodeDiagnostic {
                range,
                severity: LspSeverity::Error,
                message,
                advice: Some(advice),
                source: "syntax".into(),
                code: None,
            });
            continue;
        }

        if node.is_error() {
            // Si el nodo ERROR tiene hijos ERROR/MISSING más específicos, preferimos los hijos.
            let mut has_specific_child_error = false;
            let mut child_cursor = node.walk();
            for child in node.children(&mut child_cursor) {
                if child.is_error() || child.is_missing() {
                    has_specific_child_error = true;
                    break;
                }
            }
            if has_specific_child_error {
                let mut children = Vec::new();
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.has_error() || child.is_error() || child.is_missing() {
                        children.push(child);
                    }
                }
                for child in children.into_iter().rev() {
                    stack.push(child);
                }
                continue;
            }

            let (message, advice) = describe_error_node(node, source, language, unclosed_delims);
            let range = node_to_lsp_range(node, lines);
            out.push(CodeDiagnostic {
                range,
                severity: LspSeverity::Error,
                message,
                advice: Some(advice),
                source: "syntax".into(),
                code: None,
            });
            continue;
        }

        // Descender en orden normal (push en reverso para procesar de arriba a abajo).
        let mut children = Vec::new();
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.has_error() || child.is_error() || child.is_missing() {
                children.push(child);
            }
        }
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
}

fn describe_missing_node(
    node: Node<'_>,
    language: Language,
    unclosed_delims: &[(char, usize, usize)],
) -> (String, String) {
    let kind = node.kind();
    match kind {
        ";" => (
            "Falta ';'".into(),
            "Agrega ';' al final de la sentencia".into(),
        ),
        ")" => {
            if let Some(&('(', ln, _)) = unclosed_delims.iter().rev().find(|d| d.0 == '(') {
                (
                    "Falta ')'".into(),
                    format!("Cierra el paréntesis abierto en la línea {}", ln + 1),
                )
            } else {
                ("Falta ')'".into(), "Cierra el paréntesis abierto".into())
            }
        }
        "}" => {
            if let Some(&('{', ln, _)) = unclosed_delims.iter().rev().find(|d| d.0 == '{') {
                (
                    "Falta '}'".into(),
                    format!("Cierra la llave abierta en la línea {}", ln + 1),
                )
            } else {
                ("Falta '}'".into(), "Cierra el bloque con '}'".into())
            }
        }
        "]" => {
            if let Some(&('[', ln, _)) = unclosed_delims.iter().rev().find(|d| d.0 == '[') {
                (
                    "Falta ']'".into(),
                    format!("Cierra el corchete abierto en la línea {}", ln + 1),
                )
            } else {
                ("Falta ']'".into(), "Cierra el corchete abierto".into())
            }
        }
        "\"" | "'" | "`" => (
            format!("Cadena sin cerrar (falta {kind})"),
            format!("Cierra el texto literal con {kind}"),
        ),
        ":" => (
            "Falta ':'".into(),
            match language {
                Language::Python => "Las cabeceras de bloque en Python terminan con ':'".into(),
                Language::Json => "Separa clave y valor JSON con ':'".into(),
                _ => "Agrega ':' para completar la anotación o par clave-valor".into(),
            },
        ),
        "," => (
            "Falta ','".into(),
            "Separa los elementos de la lista con ','".into(),
        ),
        "=>" | "->" => (
            format!("Falta '{kind}'"),
            format!("Completa la flecha '{kind}' en la firma o rama"),
        ),
        "fi" | "done" | "esac" | "then" => (
            format!("Falta '{kind}'"),
            format!("Completa el bloque de shell cerrándolo con '{kind}'"),
        ),
        "identifier" | "type_identifier" | "field_identifier" => (
            "Se esperaba un identificador".into(),
            "Escribe un nombre válido para la variable, función o tipo".into(),
        ),
        _ => (
            format!("Se esperaba '{kind}'"),
            format!("Revisa la sintaxis y completa '{kind}' en esta posición"),
        ),
    }
}

fn describe_error_node(
    node: Node<'_>,
    source: &str,
    language: Language,
    unclosed_delims: &[(char, usize, usize)],
) -> (String, String) {
    let raw_slice = source
        .get(node.start_byte()..node.end_byte())
        .unwrap_or("")
        .trim();
    let first_line = raw_slice.lines().next().unwrap_or("").trim();
    let preview: String = first_line.chars().take(24).collect();

    if first_line.is_empty() {
        if let Some(&(open_ch, ln, _)) = unclosed_delims.last() {
            let expected = closing_for(open_ch);
            return (
                format!("Bloque '{open_ch}' sin cerrar"),
                format!(
                    "Falta '{expected}' para cerrar '{open_ch}' (línea {})",
                    ln + 1
                ),
            );
        }
        return (
            "Expresión incompleta".into(),
            "Completa la sentencia o revisa el bloque anterior".into(),
        );
    }

    // Delimitadores de cierre inesperados.
    if matches!(first_line, ")" | "}" | "]") {
        let opener = match first_line {
            ")" => '(',
            "}" => '{',
            _ => '[',
        };
        return (
            format!("'{first_line}' inesperado"),
            format!("No hay un '{opener}' abierto que coincida con '{first_line}'"),
        );
    }

    // Comillas sin cerrar en el fragmento.
    if (first_line.starts_with('"') && first_line.matches('"').count() % 2 == 1)
        || (first_line.starts_with('\'') && first_line.matches('\'').count() % 2 == 1)
    {
        let q = first_line.chars().next().unwrap_or('"');
        return (
            "Cadena sin cerrar".into(),
            format!("Cierra la cadena literal con {q}"),
        );
    }

    // Coma final en JSON (error muy frecuente).
    if language == Language::Json && first_line.starts_with(',') {
        return (
            "Coma inválida en JSON".into(),
            "JSON no permite comas finales antes de '}' o ']'".into(),
        );
    }

    // Si hay delimitadores sin cerrar y el error abarca varias líneas.
    if node.end_position().row > node.start_position().row {
        if let Some(&(open_ch, ln, _)) = unclosed_delims.last() {
            let expected = closing_for(open_ch);
            return (
                format!("Error de sintaxis cerca de '{preview}'"),
                format!(
                    "Revisa '{open_ch}' sin cerrar en línea {} (falta '{expected}')",
                    ln + 1
                ),
            );
        }
    }

    let hint = match language {
        Language::Rust => "Revisa ';', tipos o delimitadores en la expresión Rust",
        Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx => {
            "Revisa paréntesis, llaves o sintaxis de la expresión JS/TS"
        }
        Language::Php => "Revisa ';', etiquetas '<?php' o prefijo '$' en variables PHP",
        Language::Python => "Revisa indentación, ':' al final del bloque o paréntesis",
        Language::Json => "Verifica comillas dobles en claves, ':' y ausencia de comas finales",
        Language::Bash => "Revisa comillas, espacios en `[ ... ]` o cierres `fi`/`done`",
        Language::Toml => "Revisa formato `clave = valor`, comillas o cabeceras `[tabla]`",
        Language::Css => "Revisa propiedades `prop: valor;` y llaves `{ ... }`",
        Language::Markdown => "Revisa el formato Markdown en esta línea",
        Language::PlainText => "Revisa la sintaxis en esta línea",
    };

    (
        format!("Sintaxis inesperada cerca de '{preview}'"),
        hint.into(),
    )
}

/// Genera un consejo práctico en español para diagnósticos comunes provenientes de LSP.
pub fn advise_for_lsp_diagnostic(diag: &LspDiagnostic) -> Option<String> {
    let lower = diag.message.to_ascii_lowercase();

    if lower.contains("expected `;`") || lower.contains("expected ';'") || lower.contains("';' expected") {
        return Some("Agrega ';' al final de la sentencia".into());
    }
    if lower.contains("cannot find value") || lower.contains("cannot find name") || lower.contains("undefined variable") {
        return Some("Verifica el nombre, declárala o importa el símbolo correspondiente".into());
    }
    if lower.contains("cannot find type") || lower.contains("cannot find module") || lower.contains("unresolved import") {
        return Some("Revisa la ruta del módulo o añade el `use` / `import` faltante".into());
    }
    if lower.contains("mismatched types") || lower.contains("is not assignable to type") {
        return Some("Alinea el tipo del valor con el tipo esperado o realiza una conversión explícita".into());
    }
    if lower.contains("unused variable") || lower.contains("is declared but its value is never read") {
        return Some("Usa la variable o antepón `_` al nombre si es intencional".into());
    }
    if lower.contains("unused import") {
        return Some("Elimina la importación sin uso para mantener el archivo limpio".into());
    }
    if lower.contains("does not exist on type") || lower.contains("no method named") || lower.contains("no field") {
        return Some("Comprueba la ortografía del miembro o el tipo real de la expresión".into());
    }
    if lower.contains("borrow of moved value") || lower.contains("use of moved value") {
        return Some("Pasa una referencia (`&`) o clona el valor antes de moverlo".into());
    }
    if lower.contains("cannot borrow") && lower.contains("mutable") {
        return Some("Declara la variable como `mut` o evita préstamos solapados".into());
    }
    if lower.contains("missing lifetime") {
        return Some("Anota explícitamente el tiempo de vida (ej. `'a`) o devuelve un tipo propio".into());
    }
    if lower.contains("expected `}`") || lower.contains("expected `)`") || lower.contains("expected `]`") {
        return Some("Revisa que todos los bloques y paréntesis estén balanceados".into());
    }
    if lower.contains("syntax error") || lower.contains("unexpected token") {
        return Some("Revisa delimitadores, comas y estructura alrededor de esta posición".into());
    }
    None
}

// ─── Utilidades de Conversión y Balanceo de Delimitadores ────────────────────

fn node_to_lsp_range(node: Node<'_>, lines: &[&str]) -> LspRange {
    let start_pt = node.start_position();
    let end_pt = node.end_position();
    let start = point_to_lsp_pos(start_pt, lines);
    let mut end = point_to_lsp_pos(end_pt, lines);

    // Si es un nodo MISSING de ancho 0 (o error en el mismo punto), garantizar al menos 1 columna.
    if end.line == start.line && end.character <= start.character {
        end.character = start.character + 1;
    }
    // Evitar que un nodo ERROR multilínea gigante pinte todo el archivo: acotar a la línea inicial.
    if end.line > start.line {
        let start_line_len = lines
            .get(start.line as usize)
            .map(|l| l.encode_utf16().count() as u32)
            .unwrap_or(start.character + 1);
        end = LspPosition {
            line: start.line,
            character: start_line_len.max(start.character + 1),
        };
    }

    LspRange { start, end }
}

fn point_to_lsp_pos(pt: Point, lines: &[&str]) -> LspPosition {
    let line_idx = pt.row.min(lines.len().saturating_sub(1));
    let line_str = lines.get(line_idx).copied().unwrap_or("");
    let utf16_col = byte_col_to_utf16_col(line_str, pt.column);
    LspPosition {
        line: line_idx as u32,
        character: utf16_col,
    }
}

/// Convierte un desplazamiento en bytes UTF-8 de `tree-sitter` a columna UTF-16 de LSP.
pub fn byte_col_to_utf16_col(line: &str, byte_col: usize) -> u32 {
    let mut u16_acc = 0u32;
    let clamped = byte_col.min(line.len());
    for (byte_idx, ch) in line.char_indices() {
        if byte_idx >= clamped {
            break;
        }
        u16_acc += ch.len_utf16() as u32;
    }
    u16_acc
}

fn closing_for(open: char) -> char {
    match open {
        '(' => ')',
        '{' => '}',
        '[' => ']',
        _ => open,
    }
}

/// Escáner léxico ligero para detectar delimitadores `(`, `{`, `[` sin cerrar ignorando strings/comentarios.
fn find_unclosed_delimiters(source: &str, language: Language) -> Vec<(char, usize, usize)> {
    let mut stack: Vec<(char, usize, usize)> = Vec::new();
    let chars: Vec<char> = source.chars().collect();
    let mut i = 0usize;
    let mut line = 0usize;
    let mut col_u16 = 0usize;
    let mut in_string: Option<char> = None;
    let mut in_block_comment = false;

    let hash_comments = matches!(language, Language::Python | Language::Bash | Language::Toml);
    let slash_comments = !matches!(language, Language::Python | Language::Bash | Language::Toml);

    while i < chars.len() {
        let ch = chars[i];

        if ch == '\n' {
            line += 1;
            col_u16 = 0;
            // En lenguajes con cadenas de una sola línea, no propagar comilla rota al infinito.
            if in_string.is_some() && matches!(language, Language::Json | Language::Css) {
                in_string = None;
            }
            i += 1;
            continue;
        }

        if in_block_comment {
            if ch == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                in_block_comment = false;
                i += 2;
                col_u16 += 2;
                continue;
            }
            col_u16 += ch.len_utf16();
            i += 1;
            continue;
        }

        if let Some(q) = in_string {
            if ch == '\\' && i + 1 < chars.len() {
                col_u16 += ch.len_utf16() + chars[i + 1].len_utf16();
                i += 2;
                continue;
            }
            if ch == q {
                in_string = None;
            }
            col_u16 += ch.len_utf16();
            i += 1;
            continue;
        }

        // Comentarios de línea (`//` o `#`)
        if slash_comments && ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if slash_comments && ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            in_block_comment = true;
            i += 2;
            col_u16 += 2;
            continue;
        }
        if hash_comments && ch == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        // Cadenas (en Rust evitamos confundir lifetimes `'a` con char literals)
        if ch == '"' || (ch == '`' && matches!(language, Language::JavaScript | Language::Jsx | Language::TypeScript | Language::Tsx | Language::Bash)) {
            in_string = Some(ch);
            col_u16 += 1;
            i += 1;
            continue;
        }
        if ch == '\'' {
            if language == Language::Rust {
                // Char literal `'x'` o `'\n'`; si no cierra pronto, es un lifetime (`'a`).
                if i + 2 < chars.len() && chars[i + 2] == '\'' && chars[i + 1] != '\\' {
                    i += 3;
                    col_u16 += 3;
                    continue;
                }
                if i + 3 < chars.len() && chars[i + 1] == '\\' && chars[i + 3] == '\'' {
                    i += 4;
                    col_u16 += 4;
                    continue;
                }
            } else {
                in_string = Some('\'');
                col_u16 += 1;
                i += 1;
                continue;
            }
        }

        match ch {
            '(' | '{' | '[' => stack.push((ch, line, col_u16)),
            ')' | '}' | ']' => {
                if let Some(&(top, _, _)) = stack.last() {
                    if closing_for(top) == ch {
                        stack.pop();
                    }
                }
            }
            _ => {}
        }

        col_u16 += ch.len_utf16();
        i += 1;
    }

    stack
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rust_missing_semicolon_and_unclosed_brace() {
        let mut checker = SyntaxDiagnostics::new();
        let broken_rust = "fn main() {\n    let x = 42\n    println!(\"{}\", x);\n";
        checker.check_if_needed(1, Language::Rust, || broken_rust.to_string());
        let diags = checker.diagnostics();
        assert!(!diags.is_empty(), "Debe detectar errores de sintaxis en Rust");
        assert!(
            diags.iter().all(|d| d.severity == LspSeverity::Error && d.advice.is_some()),
            "Cada error sintáctico debe incluir consejo práctico"
        );
    }

    #[test]
    fn clean_rust_code_produces_zero_diagnostics() {
        let mut checker = SyntaxDiagnostics::new();
        let valid_rust = "fn main() {\n    let x = 42;\n    println!(\"{x}\");\n}\n";
        checker.check_if_needed(1, Language::Rust, || valid_rust.to_string());
        assert!(checker.diagnostics().is_empty());
    }

    #[test]
    fn detects_json_and_js_and_python_syntax_errors() {
        let mut checker = SyntaxDiagnostics::new();

        checker.check_if_needed(1, Language::Json, || "{\"a\": 1,}".into());
        assert!(!checker.diagnostics().is_empty());

        checker.check_if_needed(2, Language::JavaScript, || "function f(a { return a; }".into());
        assert!(!checker.diagnostics().is_empty());

        checker.check_if_needed(3, Language::Python, || "def hola(x)\n    return x\n".into());
        assert!(!checker.diagnostics().is_empty());
    }

    #[test]
    fn merges_lsp_and_syntax_diagnostics_without_duplicating_same_error_line() {
        let lsp = vec![LspDiagnostic {
            range: LspRange {
                start: LspPosition { line: 2, character: 4 },
                end: LspPosition { line: 2, character: 10 },
            },
            severity: LspSeverity::Error,
            message: "cannot find value `foo` in this scope".into(),
            source: Some("rustc".into()),
            code: Some("E0425".into()),
        }];
        let syntax = vec![
            CodeDiagnostic {
                range: LspRange {
                    start: LspPosition { line: 2, character: 8 },
                    end: LspPosition { line: 2, character: 9 },
                },
                severity: LspSeverity::Error,
                message: "Falta ';'".into(),
                advice: Some("Agrega ';'".into()),
                source: "syntax".into(),
                code: None,
            },
            CodeDiagnostic {
                range: LspRange {
                    start: LspPosition { line: 5, character: 0 },
                    end: LspPosition { line: 5, character: 1 },
                },
                severity: LspSeverity::Error,
                message: "Falta '}'".into(),
                advice: Some("Cierra el bloque".into()),
                source: "syntax".into(),
                code: None,
            },
        ];

        let merged = merge_diagnostics(&lsp, &syntax);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].source, "rustc");
        assert!(merged[0].advice.is_some());
        assert_eq!(merged[1].range.start.line, 5);
    }

    #[test]
    fn converts_utf8_byte_columns_to_utf16_accurately() {
        // '🦀' = 4 bytes UTF-8, 2 unidades UTF-16; 'á' = 2 bytes UTF-8, 1 unidad UTF-16
        let line = "let s = \"🦀á\";";
        let byte_idx_of_semi = line.find(';').unwrap();
        // 'l'(1)+'e'(1)+'t'(1)+' '(1)+'s'(1)+' '(1)+'='(1)+' '(1)+'"'(1)+'🦀'(2)+'á'(1)+'"'(1) = 13
        assert_eq!(byte_col_to_utf16_col(line, byte_idx_of_semi), 13);
    }
}
