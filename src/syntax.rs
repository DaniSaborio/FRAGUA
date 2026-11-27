//! Motor de resaltado sintáctico al vuelo basado en `tree-sitter-highlight`.
//!
//! Analiza únicamente el bloque de líneas visibles del viewport (más un breve prefijo
//! de contexto para comentarios o strings multilínea) sin guardar ninguna caché en disco.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

use crate::ui::{Rgba8, Theme};

/// Nombres de capturas `tree-sitter` reconocidos y mapeados a la paleta de [`Theme`].
const HIGHLIGHT_NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "constant",
    "constant.builtin",
    "constructor",
    "embedded",
    "escape",
    "function",
    "function.builtin",
    "function.macro",
    "function.method",
    "keyword",
    "label",
    "module",
    "module.builtin",
    "number",
    "operator",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.special",
    "string",
    "string.special",
    "tag",
    "type",
    "type.builtin",
    "variable",
    "variable.builtin",
    "variable.parameter",
];

/// Lenguajes soportados para resaltado sintáctico en tiempo real (y LSP cuando aplica).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    JavaScript,
    Jsx,
    TypeScript,
    Tsx,
    Php,
    Python,
    Json,
    Bash,
    Toml,
    Css,
    Markdown,
    PlainText,
}

impl Language {
    /// Detecta el lenguaje a partir de la extensión o nombre del archivo.
    pub fn from_path(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::PlainText;
        };

        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let detected = match ext.to_ascii_lowercase().as_str() {
                "rs" => Self::Rust,
                "js" | "mjs" | "cjs" => Self::JavaScript,
                "jsx" => Self::Jsx,
                "ts" | "mts" | "cts" => Self::TypeScript,
                "tsx" => Self::Tsx,
                "php" | "phtml" | "php3" | "php4" | "php5" | "phps" | "inc" => Self::Php,
                "py" | "pyi" => Self::Python,
                "json" | "jsonc" => Self::Json,
                "sh" | "bash" | "zsh" | "ksh" | "bashrc" => Self::Bash,
                "toml" => Self::Toml,
                "css" => Self::Css,
                "md" | "markdown" | "mdown" | "mkd" | "mdx" => Self::Markdown,
                _ => Self::PlainText,
            };
            if detected != Self::PlainText {
                return detected;
            }
        }

        // Dotfiles y scripts habituales de shell sin extensión clásica.
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            match name {
                ".bashrc" | ".bash_profile" | ".bash_aliases" | ".bash_logout" | ".zshrc"
                | ".zprofile" | ".zshenv" | ".profile" | "PKGBUILD" => return Self::Bash,
                _ => {}
            }
        }

        Self::PlainText
    }

    /// Detecta el lenguaje usando la ruta y, si no tiene extensión reconocida, la primera línea (shebang / `<?php`).
    pub fn from_path_and_content(path: Option<&Path>, first_line: &str) -> Self {
        let by_path = Self::from_path(path);
        if by_path != Self::PlainText {
            return by_path;
        }
        let trimmed = first_line.trim_start();
        if trimmed.starts_with("<?php") || trimmed.starts_with("<?=") {
            return Self::Php;
        }
        if let Some(shebang) = trimmed.strip_prefix("#!") {
            let lower = shebang.to_ascii_lowercase();
            if lower.contains("bash")
                || lower.contains("zsh")
                || lower.contains("/sh")
                || lower.ends_with(" sh")
            {
                return Self::Bash;
            }
            if lower.contains("php") {
                return Self::Php;
            }
            if lower.contains("ts-node") || lower.contains("tsx") || lower.contains("deno") {
                return Self::TypeScript;
            }
            if lower.contains("node") || lower.contains("bun") {
                return Self::JavaScript;
            }
            if lower.contains("python") {
                return Self::Python;
            }
        }
        Self::PlainText
    }

    /// Etiqueta corta en mayúsculas para mostrar en la barra de estado y resumen.
    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "RUST",
            Self::JavaScript => "JAVASCRIPT",
            Self::Jsx => "JSX",
            Self::TypeScript => "TYPESCRIPT",
            Self::Tsx => "TSX",
            Self::Php => "PHP",
            Self::Python => "PYTHON",
            Self::Json => "JSON",
            Self::Bash => "BASH",
            Self::Toml => "TOML",
            Self::Css => "CSS",
            Self::Markdown => "MARKDOWN",
            Self::PlainText => "TEXT",
        }
    }

    /// Resuelve un lenguaje de bloque de código Markdown (ej. ```` ```rust ````, ```` ```bash ````).
    pub fn from_fence_tag(tag: &str) -> Option<Self> {
        let token = tag
            .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
            .next()?
            .trim()
            .to_ascii_lowercase();
        match token.as_str() {
            "rs" | "rust" => Some(Self::Rust),
            "js" | "javascript" | "mjs" | "cjs" => Some(Self::JavaScript),
            "jsx" => Some(Self::Jsx),
            "ts" | "typescript" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "php" => Some(Self::Php),
            "py" | "python" | "python3" => Some(Self::Python),
            "json" | "jsonc" => Some(Self::Json),
            "sh" | "bash" | "zsh" | "shell" | "console" => Some(Self::Bash),
            "toml" => Some(Self::Toml),
            "css" => Some(Self::Css),
            _ => None,
        }
    }

    /// Identificador `languageId` estándar del protocolo LSP para lenguajes con soporte LSP.
    pub fn lsp_language_id(self) -> Option<&'static str> {
        match self {
            Self::Rust => Some("rust"),
            Self::Bash => Some("shellscript"),
            Self::TypeScript => Some("typescript"),
            Self::Tsx => Some("typescriptreact"),
            Self::JavaScript => Some("javascript"),
            Self::Jsx => Some("javascriptreact"),
            Self::Php => Some("php"),
            Self::Python => Some("python"),
            Self::Json => Some("json"),
            Self::Toml => Some("toml"),
            Self::Css => Some("css"),
            Self::Markdown | Self::PlainText => None,
        }
    }

    /// Gramática `tree-sitter` nativa para análisis sintáctico y detección de errores en vivo.
    pub fn tree_sitter_language(self) -> Option<tree_sitter::Language> {
        match self {
            Self::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
            Self::JavaScript | Self::Jsx => Some(tree_sitter_javascript::LANGUAGE.into()),
            Self::TypeScript => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
            Self::Tsx => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
            Self::Php => Some(tree_sitter_php::LANGUAGE_PHP.into()),
            Self::Python => Some(tree_sitter_python::LANGUAGE.into()),
            Self::Json => Some(tree_sitter_json::LANGUAGE.into()),
            Self::Bash => Some(tree_sitter_bash::LANGUAGE.into()),
            Self::Toml => Some(tree_sitter_toml_ng::LANGUAGE.into()),
            Self::Css => Some(tree_sitter_css::LANGUAGE.into()),
            Self::Markdown | Self::PlainText => None,
        }
    }
}

/// Segmento coloreado expresado como rango de bytes relativo a una línea concreta.
#[derive(Debug, Clone)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub color: Rgba8,
}

/// Motor de resaltado sintáctico en memoria.
pub struct SyntaxEngine {
    language: Language,
    config: Option<HighlightConfiguration>,
    embedded_configs: HashMap<Language, HighlightConfiguration>,
    highlighter: Highlighter,
}

impl SyntaxEngine {
    /// Inicializa el motor con la gramática correspondiente a `language`.
    pub fn new(language: Language) -> Self {
        let config = build_config(language);
        Self {
            language,
            config,
            embedded_configs: HashMap::new(),
            highlighter: Highlighter::new(),
        }
    }

    /// Cambia la gramática activa solo si el lenguaje cambió respecto al frame anterior.
    pub fn set_language(&mut self, language: Language) {
        if self.language != language {
            self.language = language;
            self.config = build_config(language);
        }
    }

    /// Resalta únicamente las líneas visibles del viewport (precedidas por `prefix_lines`
    /// para conservar contexto léxico) y devuelve un vector de [`HighlightSpan`] por línea.
    pub fn highlight_viewport_lines(
        &mut self,
        prefix_lines: &[String],
        visible_lines: &[String],
        theme: &Theme,
    ) -> Vec<Vec<HighlightSpan>> {
        if visible_lines.is_empty() {
            return Vec::new();
        }
        if self.language == Language::Markdown {
            return self.highlight_markdown_viewport(prefix_lines, visible_lines, theme);
        }
        let Some(config) = &self.config else {
            return vec![Vec::new(); visible_lines.len()];
        };
        highlight_lines_with_config(
            &mut self.highlighter,
            config,
            self.language,
            prefix_lines,
            visible_lines,
            theme,
        )
    }

    /// Resaltado nativo de Markdown con bloques de código embebidos (`tree-sitter`) y formato inline.
    fn highlight_markdown_viewport(
        &mut self,
        prefix_lines: &[String],
        visible_lines: &[String],
        theme: &Theme,
    ) -> Vec<Vec<HighlightSpan>> {
        let mut result = vec![Vec::new(); visible_lines.len()];
        let mut fence: Option<(char, usize, Option<Language>)> = None;

        for line in prefix_lines {
            if let Some((ch, len, _)) = fence {
                if is_fence_close(line, ch, len) {
                    fence = None;
                }
            } else if let Some((ch, len, lang_tag)) = parse_fence_open(line) {
                fence = Some((ch, len, Language::from_fence_tag(lang_tag)));
            }
        }

        let mut i = 0usize;
        while i < visible_lines.len() {
            let line = &visible_lines[i];
            if let Some((ch, len, emb_lang)) = fence {
                if is_fence_close(line, ch, len) {
                    if !line.is_empty() {
                        result[i].push(HighlightSpan {
                            range: 0..line.len(),
                            color: theme.accent_orange,
                        });
                    }
                    fence = None;
                    i += 1;
                    continue;
                }

                // Recolectar el bloque contiguo dentro del fence para resaltarlo en un solo pase.
                let block_start = i;
                while i < visible_lines.len() && !is_fence_close(&visible_lines[i], ch, len) {
                    i += 1;
                }
                let block_slice = &visible_lines[block_start..i];
                if let Some(lang) = emb_lang {
                    if !self.embedded_configs.contains_key(&lang) {
                        if let Some(cfg) = build_config(lang) {
                            self.embedded_configs.insert(lang, cfg);
                        }
                    }
                    if let Some(cfg) = self.embedded_configs.get(&lang) {
                        let highlighted = highlight_lines_with_config(
                            &mut self.highlighter,
                            cfg,
                            lang,
                            &[],
                            block_slice,
                            theme,
                        );
                        for (offset, spans) in highlighted.into_iter().enumerate() {
                            result[block_start + offset] = spans;
                        }
                        continue;
                    }
                }
                for (offset, code_line) in block_slice.iter().enumerate() {
                    if !code_line.is_empty() {
                        result[block_start + offset].push(HighlightSpan {
                            range: 0..code_line.len(),
                            color: theme.accent_green,
                        });
                    }
                }
                continue;
            }

            if let Some((ch, len, lang_tag)) = parse_fence_open(line) {
                let indent = line.len() - line.trim_start().len();
                let fence_end = (indent + len).min(line.len());
                result[i].push(HighlightSpan {
                    range: indent..fence_end,
                    color: theme.accent_orange,
                });
                if fence_end < line.len() {
                    result[i].push(HighlightSpan {
                        range: fence_end..line.len(),
                        color: theme.accent_cyan,
                    });
                }
                fence = Some((ch, len, Language::from_fence_tag(lang_tag)));
                i += 1;
                continue;
            }

            result[i] = highlight_markdown_line(line, theme);
            i += 1;
        }

        result
    }
}

/// Ejecuta un pase de `tree-sitter-highlight` sobre un bloque de líneas visibles.
fn highlight_lines_with_config(
    highlighter: &mut Highlighter,
    config: &HighlightConfiguration,
    language: Language,
    prefix_lines: &[String],
    visible_lines: &[String],
    theme: &Theme,
) -> Vec<Vec<HighlightSpan>> {
    let mut result = vec![Vec::new(); visible_lines.len()];
    if visible_lines.is_empty() {
        return result;
    }

    // Concatenamos el contexto corto + líneas visibles en un único pase de tree-sitter.
    let mut source = String::new();

    // En archivos PHP largos desplazados más allá de la cabecera `<?php`, inyectamos una
    // etiqueta sintética antes del prefijo para que `tree-sitter-php` parsee en modo PHP.
    if language == Language::Php {
        let has_php_open_tag = prefix_lines
            .iter()
            .chain(visible_lines.iter())
            .any(|l| l.contains("<?"));
        if !has_php_open_tag {
            source.push_str("<?php\n");
        }
    }

    for line in prefix_lines {
        source.push_str(line);
        source.push('\n');
    }
    let mut line_starts = Vec::with_capacity(visible_lines.len());
    for line in visible_lines {
        line_starts.push(source.len());
        source.push_str(line);
        source.push('\n');
    }
    let visible_start = line_starts[0];

    let Ok(events) = highlighter.highlight(config, source.as_bytes(), None, None, |_| None) else {
        return result;
    };

    let mut stack: Vec<usize> = Vec::with_capacity(8);
    let mut cur_line = 0usize;

    for event in events {
        let Ok(event) = event else { break };
        match event {
            HighlightEvent::HighlightStart(h) => stack.push(h.0),
            HighlightEvent::HighlightEnd => {
                stack.pop();
            }
            HighlightEvent::Source { start, end } => {
                if end <= visible_start {
                    continue;
                }
                let Some(&highlight_idx) = stack.last() else {
                    continue;
                };
                let color = color_for_highlight(highlight_idx, theme);

                let seg_start = start.max(visible_start);
                let seg_end = end;
                if seg_start >= seg_end {
                    continue;
                }

                while cur_line + 1 < line_starts.len() && line_starts[cur_line + 1] <= seg_start {
                    cur_line += 1;
                }

                let mut line_idx = cur_line;
                let mut pos = seg_start;
                while pos < seg_end && line_idx < visible_lines.len() {
                    let l_start = line_starts[line_idx];
                    let l_len = visible_lines[line_idx].len();
                    let l_end = l_start + l_len;

                    if pos < l_end {
                        let local_start = pos - l_start;
                        let local_end = seg_end.min(l_end) - l_start;
                        if local_start < local_end {
                            result[line_idx].push(HighlightSpan {
                                range: local_start..local_end,
                                color,
                            });
                        }
                    }

                    pos = l_end + 1;
                    line_idx += 1;
                }
            }
        }
    }

    result
}

/// Construye la configuración `tree-sitter-highlight` para el lenguaje solicitado.
fn build_config(language: Language) -> Option<HighlightConfiguration> {
    let mut config = match language {
        Language::Rust => HighlightConfiguration::new(
            tree_sitter_rust::LANGUAGE.into(),
            "rust",
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            tree_sitter_rust::INJECTIONS_QUERY,
            "",
        )
        .ok()?,
        Language::JavaScript => HighlightConfiguration::new(
            tree_sitter_javascript::LANGUAGE.into(),
            "javascript",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::INJECTIONS_QUERY,
            tree_sitter_javascript::LOCALS_QUERY,
        )
        .ok()?,
        Language::Jsx => {
            let query = format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
            );
            HighlightConfiguration::new(
                tree_sitter_javascript::LANGUAGE.into(),
                "jsx",
                &query,
                tree_sitter_javascript::INJECTIONS_QUERY,
                tree_sitter_javascript::LOCALS_QUERY,
            )
            .ok()?
        }
        Language::TypeScript => {
            // `tree-sitter-typescript::HIGHLIGHTS_QUERY` solo añade extensiones TS;
            // se combina con la query base de JavaScript para strings, comentarios, keywords, etc.
            let query = format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            );
            let locals = format!(
                "{}\n{}",
                tree_sitter_javascript::LOCALS_QUERY,
                tree_sitter_typescript::LOCALS_QUERY
            );
            HighlightConfiguration::new(
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                "typescript",
                &query,
                "",
                &locals,
            )
            .or_else(|_| {
                HighlightConfiguration::new(
                    tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                    "typescript",
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                    "",
                    tree_sitter_typescript::LOCALS_QUERY,
                )
            })
            .ok()?
        }
        Language::Tsx => {
            let query = format!(
                "{}\n{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            );
            let locals = format!(
                "{}\n{}",
                tree_sitter_javascript::LOCALS_QUERY,
                tree_sitter_typescript::LOCALS_QUERY
            );
            HighlightConfiguration::new(
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                "tsx",
                &query,
                "",
                &locals,
            )
            .or_else(|_| {
                HighlightConfiguration::new(
                    tree_sitter_typescript::LANGUAGE_TSX.into(),
                    "tsx",
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                    "",
                    tree_sitter_typescript::LOCALS_QUERY,
                )
            })
            .ok()?
        }
        Language::Php => HighlightConfiguration::new(
            tree_sitter_php::LANGUAGE_PHP.into(),
            "php",
            tree_sitter_php::HIGHLIGHTS_QUERY,
            tree_sitter_php::INJECTIONS_QUERY,
            "",
        )
        .ok()?,
        Language::Python => HighlightConfiguration::new(
            tree_sitter_python::LANGUAGE.into(),
            "python",
            tree_sitter_python::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .ok()?,
        Language::Json => HighlightConfiguration::new(
            tree_sitter_json::LANGUAGE.into(),
            "json",
            tree_sitter_json::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .ok()?,
        Language::Bash => HighlightConfiguration::new(
            tree_sitter_bash::LANGUAGE.into(),
            "bash",
            tree_sitter_bash::HIGHLIGHT_QUERY,
            "",
            "",
        )
        .ok()?,
        Language::Toml => HighlightConfiguration::new(
            tree_sitter_toml_ng::LANGUAGE.into(),
            "toml",
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .ok()?,
        Language::Css => HighlightConfiguration::new(
            tree_sitter_css::LANGUAGE.into(),
            "css",
            tree_sitter_css::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .ok()?,
        Language::Markdown | Language::PlainText => return None,
    };

    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

// ─── Resaltado Nativo de Markdown ────────────────────────────────────────────

fn parse_fence_open(line: &str) -> Option<(char, usize, &str)> {
    let trimmed = line.trim_start();
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed[count..];
    // En CommonMark una apertura con backticks no puede contener backticks en el info string.
    if ch == '`' && rest.contains('`') {
        return None;
    }
    Some((ch, count, rest.trim()))
}

fn is_fence_close(line: &str, ch: char, min_len: usize) -> bool {
    let trimmed = line.trim_start();
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch == ' ' || ch == '\t' {
            continue;
        }
        if ch == '-' || ch == '*' || ch == '_' || ch == '=' {
            match marker {
                None => {
                    marker = Some(ch);
                    count = 1;
                }
                Some(m) if m == ch => count += 1,
                _ => return false,
            }
        } else {
            return false;
        }
    }
    count >= 3
}

fn is_table_separator(trimmed: &str) -> bool {
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn highlight_markdown_line(line: &str, theme: &Theme) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    if line.is_empty() {
        return spans;
    }

    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if trimmed.is_empty() {
        return spans;
    }

    // 1. Encabezados ATX (`#` .. `######`)
    if trimmed.starts_with('#') {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after_hashes = &trimmed[hashes..];
            if after_hashes.is_empty()
                || after_hashes.starts_with(' ')
                || after_hashes.starts_with('\t')
            {
                let marker_end = indent + hashes;
                spans.push(HighlightSpan {
                    range: indent..marker_end,
                    color: theme.accent_magenta,
                });
                let title_col = match hashes {
                    1 => theme.accent_cyan,
                    2 => theme.accent_yellow,
                    3 => theme.text_primary,
                    _ => theme.accent_primary,
                };
                if marker_end < line.len() {
                    highlight_markdown_inline(line, marker_end, title_col, theme, &mut spans);
                }
                return spans;
            }
        }
    }

    // 2. Separadores horizontales (`---`, `***`, `___`, `===`) y separadores de tabla
    if is_horizontal_rule(trimmed) || is_table_separator(trimmed) {
        spans.push(HighlightSpan {
            range: indent..line.len(),
            color: theme.accent_purple,
        });
        return spans;
    }

    // 3. Definiciones de referencia de enlaces (`[id]: https://...`)
    if trimmed.starts_with('[') {
        if let Some(close_rel) = trimmed.find("]:") {
            if close_rel > 1 {
                let def_end = indent + close_rel + 2;
                spans.push(HighlightSpan {
                    range: indent..def_end,
                    color: theme.accent_cyan,
                });
                if def_end < line.len() {
                    spans.push(HighlightSpan {
                        range: def_end..line.len(),
                        color: theme.accent_primary,
                    });
                }
                return spans;
            }
        }
    }

    // 4. Citas (`> `) y alertas GitHub (`> [!NOTE]`, `> [!WARNING]`, etc.)
    if trimmed.starts_with('>') {
        let mut cursor = indent;
        let bytes = line.as_bytes();
        while cursor < bytes.len() && (bytes[cursor] == b'>' || bytes[cursor] == b' ') {
            if bytes[cursor] == b'>' {
                spans.push(HighlightSpan {
                    range: cursor..cursor + 1,
                    color: theme.accent_purple,
                });
            }
            cursor += 1;
        }
        let rest = &line[cursor..];
        let alert_match = [
            ("[!NOTE]", theme.accent_cyan),
            ("[!TIP]", theme.accent_green),
            ("[!IMPORTANT]", theme.accent_primary),
            ("[!WARNING]", theme.accent_yellow),
            ("[!CAUTION]", theme.accent_red),
        ]
        .into_iter()
        .find(|(tag, _)| rest.starts_with(tag));

        if let Some((tag, col)) = alert_match {
            let tag_end = cursor + tag.len();
            spans.push(HighlightSpan {
                range: cursor..tag_end,
                color: col,
            });
            cursor = tag_end;
        }
        if cursor < line.len() {
            highlight_markdown_inline(line, cursor, theme.text_secondary, theme, &mut spans);
        }
        return spans;
    }

    // 5. Listas con viñetas (`- `, `* `, `+ `), listas numeradas (`1. `, `1) `) y tareas (`[x]` / `[ ]`)
    let mut start_inline = indent;
    let bytes = line.as_bytes();
    let bullet_len = if trimmed.len() >= 2
        && matches!(bytes[indent], b'-' | b'*' | b'+')
        && matches!(bytes[indent + 1], b' ' | b'\t')
    {
        Some(1usize)
    } else {
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && trimmed.len() > digits + 1
            && matches!(bytes[indent + digits], b'.' | b')')
            && matches!(bytes[indent + digits + 1], b' ' | b'\t')
        {
            Some(digits + 1)
        } else {
            None
        }
    };

    if let Some(marker_len) = bullet_len {
        let marker_end = indent + marker_len;
        spans.push(HighlightSpan {
            range: indent..marker_end,
            color: theme.accent_orange,
        });
        let after_marker = marker_end + 1;
        // Casilla de tarea (`[x] `, `[X] `, `[ ] `)
        if let Some(rest) = line.get(after_marker..) {
            if rest.starts_with("[x] ")
                || rest.starts_with("[X] ")
                || rest == "[x]"
                || rest == "[X]"
            {
                spans.push(HighlightSpan {
                    range: after_marker..after_marker + 3,
                    color: theme.accent_green,
                });
                start_inline = after_marker + 3;
            } else if rest.starts_with("[ ] ") || rest == "[ ]" {
                spans.push(HighlightSpan {
                    range: after_marker..after_marker + 3,
                    color: theme.accent_yellow,
                });
                start_inline = after_marker + 3;
            } else {
                start_inline = after_marker;
            }
        }
    }

    highlight_markdown_inline(line, start_inline, theme.text_code, theme, &mut spans);
    spans
}

fn push_span(spans: &mut Vec<HighlightSpan>, range: Range<usize>, color: Rgba8) {
    if range.start < range.end {
        spans.push(HighlightSpan { range, color });
    }
}

fn highlight_markdown_inline(
    line: &str,
    from: usize,
    base_color: Rgba8,
    theme: &Theme,
    spans: &mut Vec<HighlightSpan>,
) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = from.min(len);
    let mut plain_start = i;

    let flush_plain = |spans: &mut Vec<HighlightSpan>, start: usize, end: usize| {
        if base_color != theme.text_code && start < end {
            push_span(spans, start..end, base_color);
        }
    };

    while i < len {
        let b = bytes[i];

        // Escape con barra invertida (`\*`, `\[`, `` \` ``)
        if b == b'\\' && i + 1 < len {
            let next_char_len = line[i + 1..].chars().next().map_or(1, char::len_utf8);
            flush_plain(spans, plain_start, i);
            push_span(spans, i..i + 1 + next_char_len, theme.accent_orange);
            i += 1 + next_char_len;
            plain_start = i;
            continue;
        }

        // Separador de columnas de tabla (`|`)
        if b == b'|' {
            flush_plain(spans, plain_start, i);
            push_span(spans, i..i + 1, theme.accent_purple);
            i += 1;
            plain_start = i;
            continue;
        }

        // Código inline (`` `code` `` o ```` ``code`` ````)
        if b == b'`' {
            let mut ticks = 0usize;
            while i + ticks < len && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if let Some(rel_close) = find_exact_backticks(&line[i + ticks..], ticks) {
                let code_start = i + ticks;
                let code_end = code_start + rel_close;
                let close_end = code_end + ticks;
                flush_plain(spans, plain_start, i);
                push_span(spans, i..code_start, theme.text_operator);
                push_span(spans, code_start..code_end, theme.accent_green);
                push_span(spans, code_end..close_end, theme.text_operator);
                i = close_end;
                plain_start = i;
                continue;
            }
        }

        // Comentarios HTML (`<!-- ... -->`), autolinks (`<https://...>`) y etiquetas HTML (`<tag>`)
        if b == b'<' {
            let rest = &line[i..];
            if rest.starts_with("<!--") {
                let end = rest.find("-->").map_or(len, |p| i + p + 3);
                flush_plain(spans, plain_start, i);
                push_span(spans, i..end, theme.text_muted);
                i = end;
                plain_start = i;
                continue;
            }
            if let Some(gt_rel) = rest.find('>') {
                let inside = &rest[1..gt_rel];
                if inside.starts_with("http://")
                    || inside.starts_with("https://")
                    || inside.contains('@')
                {
                    flush_plain(spans, plain_start, i);
                    push_span(spans, i..i + 1, theme.text_operator);
                    push_span(spans, i + 1..i + gt_rel, theme.accent_primary);
                    push_span(spans, i + gt_rel..i + gt_rel + 1, theme.text_operator);
                    i += gt_rel + 1;
                    plain_start = i;
                    continue;
                }
                if is_html_tag(inside) {
                    flush_plain(spans, plain_start, i);
                    push_span(spans, i..i + gt_rel + 1, theme.accent_red);
                    i += gt_rel + 1;
                    plain_start = i;
                    continue;
                }
            }
        }

        // Enlaces e imágenes: `![alt](url)`, `[texto](url)`, `[texto][ref]`
        if b == b'[' || (b == b'!' && i + 1 < len && bytes[i + 1] == b'[') {
            let is_img = b == b'!';
            let open_bracket = if is_img { i + 1 } else { i };
            if let Some(close_rel) = line[open_bracket + 1..].find(']') {
                let close_bracket = open_bracket + 1 + close_rel;
                if close_bracket + 1 < len && bytes[close_bracket + 1] == b'(' {
                    if let Some(paren_rel) = line[close_bracket + 2..].find(')') {
                        let close_paren = close_bracket + 2 + paren_rel;
                        flush_plain(spans, plain_start, i);
                        push_span(spans, i..open_bracket + 1, theme.text_operator);
                        push_span(spans, open_bracket + 1..close_bracket, theme.accent_cyan);
                        push_span(spans, close_bracket..close_bracket + 2, theme.text_operator);
                        push_span(spans, close_bracket + 2..close_paren, theme.accent_primary);
                        push_span(spans, close_paren..close_paren + 1, theme.text_operator);
                        i = close_paren + 1;
                        plain_start = i;
                        continue;
                    }
                } else if close_bracket + 1 < len && bytes[close_bracket + 1] == b'[' {
                    if let Some(ref_rel) = line[close_bracket + 2..].find(']') {
                        let close_ref = close_bracket + 2 + ref_rel;
                        flush_plain(spans, plain_start, i);
                        push_span(spans, i..open_bracket + 1, theme.text_operator);
                        push_span(spans, open_bracket + 1..close_bracket, theme.accent_cyan);
                        push_span(spans, close_bracket..close_bracket + 2, theme.text_operator);
                        push_span(spans, close_bracket + 2..close_ref, theme.accent_primary);
                        push_span(spans, close_ref..close_ref + 1, theme.text_operator);
                        i = close_ref + 1;
                        plain_start = i;
                        continue;
                    }
                }
            }
        }

        // URLs directas (`https://...` o `http://...`)
        if b == b'h'
            && (line[i..].starts_with("https://") || line[i..].starts_with("http://"))
        {
            let mut end = i;
            while end < len
                && !matches!(
                    bytes[end],
                    b' ' | b'\t' | b')' | b']' | b'>' | b'"' | b'\'' | b'`'
                )
            {
                end += 1;
            }
            flush_plain(spans, plain_start, i);
            push_span(spans, i..end, theme.accent_primary);
            i = end;
            plain_start = i;
            continue;
        }

        // Tachado (`~~texto~~`)
        if b == b'~' && i + 1 < len && bytes[i + 1] == b'~' {
            if let Some(rel_close) = line[i + 2..].find("~~") {
                if rel_close > 0 {
                    let close_end = i + 2 + rel_close + 2;
                    flush_plain(spans, plain_start, i);
                    push_span(spans, i..close_end, theme.text_muted);
                    i = close_end;
                    plain_start = i;
                    continue;
                }
            }
        }

        // Énfasis: `***bold+italic***`, `**bold**`, `*italic*` y equivalentes con `_`
        if b == b'*' || b == b'_' {
            // Para `_` evitamos falsos positivos dentro de identificadores `snake_case`.
            let prev_is_word = b == b'_'
                && i > 0
                && line[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric());

            if !prev_is_word {
                let triple = if b == b'*' { "***" } else { "___" };
                let double = if b == b'*' { "**" } else { "__" };

                if line[i..].starts_with(triple) {
                    if let Some(rel) = find_delim(&line[i + 3..], triple, b == b'_') {
                        if rel > 0 {
                            let inner_start = i + 3;
                            let inner_end = inner_start + rel;
                            let end = inner_end + 3;
                            flush_plain(spans, plain_start, i);
                            push_span(spans, i..inner_start, theme.text_operator);
                            push_span(spans, inner_start..inner_end, theme.accent_orange);
                            push_span(spans, inner_end..end, theme.text_operator);
                            i = end;
                            plain_start = i;
                            continue;
                        }
                    }
                } else if line[i..].starts_with(double) {
                    if let Some(rel) = find_delim(&line[i + 2..], double, b == b'_') {
                        if rel > 0 {
                            let inner_start = i + 2;
                            let inner_end = inner_start + rel;
                            let end = inner_end + 2;
                            flush_plain(spans, plain_start, i);
                            push_span(spans, i..inner_start, theme.text_operator);
                            push_span(spans, inner_start..inner_end, theme.accent_yellow);
                            push_span(spans, inner_end..end, theme.text_operator);
                            i = end;
                            plain_start = i;
                            continue;
                        }
                    }
                } else if i + 1 < len && bytes[i + 1] != b' ' && bytes[i + 1] != b {
                    let single = if b == b'*' { "*" } else { "_" };
                    if let Some(rel) = find_delim(&line[i + 1..], single, b == b'_') {
                        if rel > 0 && bytes[i + rel] != b' ' {
                            let inner_start = i + 1;
                            let inner_end = inner_start + rel;
                            let end = inner_end + 1;
                            flush_plain(spans, plain_start, i);
                            push_span(spans, i..inner_start, theme.text_operator);
                            push_span(spans, inner_start..inner_end, theme.accent_magenta);
                            push_span(spans, inner_end..end, theme.text_operator);
                            i = end;
                            plain_start = i;
                            continue;
                        }
                    }
                }
            }
        }

        let step = line[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }

    flush_plain(spans, plain_start, len);
}

fn find_exact_backticks(s: &str, ticks: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == ticks {
                return Some(start);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn find_delim(s: &str, delim: &str, check_word_boundary: bool) -> Option<usize> {
    let mut offset = 0usize;
    while let Some(pos) = s[offset..].find(delim) {
        let abs = offset + pos;
        let after = abs + delim.len();
        let blocked = check_word_boundary
            && s[after..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric());
        if !blocked {
            return Some(abs);
        }
        offset = after;
    }
    None
}

fn is_html_tag(inside: &str) -> bool {
    let s = inside.trim();
    if s.is_empty() {
        return false;
    }
    let body = s.strip_prefix('/').unwrap_or(s);
    let mut chars = body.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
}

/// Asigna un color de [`Theme`] a cada captura sintáctica reconocida.
fn color_for_highlight(index: usize, theme: &Theme) -> Rgba8 {
    match HIGHLIGHT_NAMES.get(index).copied().unwrap_or("") {
        "comment" => theme.text_muted,
        "keyword" | "label" => theme.accent_magenta,
        "function" | "function.builtin" | "function.method" | "function.macro" => {
            theme.accent_cyan
        }
        "type" | "type.builtin" | "constructor" | "module" | "module.builtin" | "tag" => {
            theme.accent_yellow
        }
        "string" | "string.special" => theme.accent_green,
        "number" | "boolean" | "constant" | "constant.builtin" | "escape" | "attribute" => {
            theme.accent_orange
        }
        "operator" | "punctuation" | "punctuation.bracket" | "punctuation.delimiter"
        | "punctuation.special" | "embedded" => theme.text_operator,
        "property" | "variable.parameter" => theme.text_secondary,
        "variable.builtin" => theme.accent_primary,
        _ => theme.text_code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_languages_by_extension_dotfile_and_shebang() {
        assert_eq!(Language::from_path(Some(Path::new("main.rs"))), Language::Rust);
        assert_eq!(Language::from_path(Some(Path::new("deploy.sh"))), Language::Bash);
        assert_eq!(Language::from_path(Some(Path::new("/home/u/.bashrc"))), Language::Bash);
        assert_eq!(Language::from_path(Some(Path::new("app.ts"))), Language::TypeScript);
        assert_eq!(Language::from_path(Some(Path::new("View.tsx"))), Language::Tsx);
        assert_eq!(Language::from_path(Some(Path::new("index.js"))), Language::JavaScript);
        assert_eq!(Language::from_path(Some(Path::new("Button.jsx"))), Language::Jsx);
        assert_eq!(Language::from_path(Some(Path::new("index.php"))), Language::Php);
        assert_eq!(Language::from_path(Some(Path::new("README.md"))), Language::Markdown);
        assert_eq!(Language::from_path(Some(Path::new("notes.mdx"))), Language::Markdown);
        assert_eq!(
            Language::from_path_and_content(Some(Path::new("run")), "#!/usr/bin/env bash"),
            Language::Bash
        );
        assert_eq!(
            Language::from_path_and_content(None, "<?php echo 1;"),
            Language::Php
        );
    }

    #[test]
    fn highlights_rust_viewport_lines() {
        let theme = Theme::dark(false);
        let mut engine = SyntaxEngine::new(Language::Rust);
        let lines = vec![
            "fn main() {".to_string(),
            "    let x: usize = 42; // comentario".to_string(),
            "}".to_string(),
        ];
        let spans = engine.highlight_viewport_lines(&[], &lines, &theme);
        assert_eq!(spans.len(), 3);
        assert!(spans[0].iter().any(|s| s.color == theme.accent_magenta));
        assert!(spans[1].iter().any(|s| s.color == theme.text_muted));
        assert!(spans[1].iter().any(|s| s.color == theme.accent_orange));
    }

    #[test]
    fn highlights_bash_viewport_lines() {
        let theme = Theme::dark(false);
        let mut engine = SyntaxEngine::new(Language::Bash);
        let lines = vec![
            "# script de prueba".to_string(),
            "if [ -f \"test.txt\" ]; then echo $HOME; fi".to_string(),
        ];
        let spans = engine.highlight_viewport_lines(&[], &lines, &theme);
        assert!(spans[0].iter().any(|s| s.color == theme.text_muted));
        assert!(spans[1].iter().any(|s| s.color == theme.accent_magenta));
        assert!(spans[1].iter().any(|s| s.color == theme.accent_green));
        assert!(spans[1].iter().any(|s| s.color == theme.accent_cyan));
    }

    #[test]
    fn highlights_typescript_tsx_javascript_and_jsx() {
        let theme = Theme::dark(false);

        // TypeScript: keywords + tipos + strings + comentarios + números
        let mut ts = SyntaxEngine::new(Language::TypeScript);
        let ts_lines = vec![
            "interface User { name: string; age: number; } // perfil".to_string(),
            "const greet = (u: User): string => \"hola\";".to_string(),
        ];
        let ts_spans = ts.highlight_viewport_lines(&[], &ts_lines, &theme);
        assert!(ts_spans[0].iter().any(|s| s.color == theme.accent_magenta));
        assert!(ts_spans[0].iter().any(|s| s.color == theme.accent_yellow));
        assert!(ts_spans[0].iter().any(|s| s.color == theme.text_muted));
        assert!(ts_spans[1].iter().any(|s| s.color == theme.accent_green));
        assert!(ts_spans[1].iter().any(|s| s.color == theme.accent_cyan));

        // TSX: etiquetas JSX + tipos TS
        let mut tsx = SyntaxEngine::new(Language::Tsx);
        let tsx_lines = vec!["const el: JSX.Element = <div className=\"box\">Hola</div>;".to_string()];
        let tsx_spans = tsx.highlight_viewport_lines(&[], &tsx_lines, &theme);
        assert!(tsx_spans[0].iter().any(|s| s.color == theme.accent_magenta));
        assert!(tsx_spans[0].iter().any(|s| s.color == theme.accent_yellow));
        assert!(tsx_spans[0].iter().any(|s| s.color == theme.accent_green));

        // JavaScript & JSX
        let mut js = SyntaxEngine::new(Language::JavaScript);
        let js_lines = vec!["function suma(a, b) { return a + 10; }".to_string()];
        let js_spans = js.highlight_viewport_lines(&[], &js_lines, &theme);
        assert!(js_spans[0].iter().any(|s| s.color == theme.accent_magenta));
        assert!(js_spans[0].iter().any(|s| s.color == theme.accent_cyan));
        assert!(js_spans[0].iter().any(|s| s.color == theme.accent_orange));

        let mut jsx = SyntaxEngine::new(Language::Jsx);
        let jsx_lines = vec!["export const Card = () => <section id=\"main\" />;".to_string()];
        let jsx_spans = jsx.highlight_viewport_lines(&[], &jsx_lines, &theme);
        assert!(jsx_spans[0].iter().any(|s| s.color == theme.accent_yellow));
        assert!(jsx_spans[0].iter().any(|s| s.color == theme.accent_orange));
    }

    #[test]
    fn highlights_php_with_and_without_opening_tag_in_viewport() {
        let theme = Theme::dark(false);
        let mut php = SyntaxEngine::new(Language::Php);

        // Con etiqueta `<?php` visible
        let top_lines = vec![
            "<?php".to_string(),
            "class Servicio { public function hola(string $n): string { return \"hola\"; } }"
                .to_string(),
        ];
        let top_spans = php.highlight_viewport_lines(&[], &top_lines, &theme);
        assert!(top_spans[0].iter().any(|s| s.color == theme.accent_yellow));
        assert!(top_spans[1].iter().any(|s| s.color == theme.accent_magenta));
        assert!(top_spans[1].iter().any(|s| s.color == theme.accent_cyan));
        assert!(top_spans[1].iter().any(|s| s.color == theme.accent_green));

        // Desplazado en medio del archivo (sin `<?php` en el prefijo ni en el viewport)
        let mid_lines = vec![
            "// comentario en línea 200".to_string(),
            "public function calcular(int $x): int { return $x + 42; }".to_string(),
        ];
        let mid_spans = php.highlight_viewport_lines(&[], &mid_lines, &theme);
        assert!(mid_spans[0].iter().any(|s| s.color == theme.text_muted));
        assert!(mid_spans[1].iter().any(|s| s.color == theme.accent_magenta));
        assert!(mid_spans[1].iter().any(|s| s.color == theme.accent_cyan));
        assert!(mid_spans[1].iter().any(|s| s.color == theme.accent_orange));
    }

    #[test]
    fn highlights_markdown_headings_inline_lists_quotes_tables_and_fenced_code() {
        let theme = Theme::dark(false);
        let mut md = SyntaxEngine::new(Language::Markdown);
        let lines = vec![
            "# Título principal".to_string(),
            "## Subtítulo con `código`".to_string(),
            "- [x] **Hecho** con *énfasis* y [enlace](https://example.com)".to_string(),
            "> [!TIP] Consejo útil".to_string(),
            "| Col A | Col B |".to_string(),
            "| --- | --- |".to_string(),
            "```rust".to_string(),
            "fn demo() -> usize { 42 }".to_string(),
            "```".to_string(),
        ];

        let spans = md.highlight_viewport_lines(&[], &lines, &theme);
        assert_eq!(spans.len(), lines.len());

        // Encabezado H1: `#` magenta + texto cian
        assert!(spans[0].iter().any(|s| s.color == theme.accent_magenta));
        assert!(spans[0].iter().any(|s| s.color == theme.accent_cyan));

        // Encabezado H2 con código inline
        assert!(spans[1].iter().any(|s| s.color == theme.accent_yellow));
        assert!(spans[1].iter().any(|s| s.color == theme.accent_green));

        // Lista con checkbox `[x]`, negrita, cursiva y enlace
        assert!(spans[2].iter().any(|s| s.color == theme.accent_orange));
        assert!(spans[2].iter().any(|s| s.color == theme.accent_green));
        assert!(spans[2].iter().any(|s| s.color == theme.accent_yellow));
        assert!(spans[2].iter().any(|s| s.color == theme.accent_magenta));
        assert!(spans[2].iter().any(|s| s.color == theme.accent_cyan));
        assert!(spans[2].iter().any(|s| s.color == theme.accent_primary));

        // Cita con alerta GitHub `[!TIP]`
        assert!(spans[3].iter().any(|s| s.color == theme.accent_purple));
        assert!(spans[3].iter().any(|s| s.color == theme.accent_green));

        // Tabla y separador
        assert!(spans[4].iter().any(|s| s.color == theme.accent_purple));
        assert!(spans[5].iter().any(|s| s.color == theme.accent_purple));

        // Bloque de código Rust embebido resaltado con tree-sitter
        assert!(spans[6].iter().any(|s| s.color == theme.accent_orange));
        assert!(spans[6].iter().any(|s| s.color == theme.accent_cyan));
        assert!(spans[7].iter().any(|s| s.color == theme.accent_magenta));
        assert!(spans[7].iter().any(|s| s.color == theme.accent_orange));
        assert!(spans[8].iter().any(|s| s.color == theme.accent_orange));

        // Scroll dentro de un bloque de código abierto en `prefix_lines`
        let prefix = vec!["```rust".to_string()];
        let mid_code = vec!["let valor = \"hola\";".to_string()];
        let mid_spans = md.highlight_viewport_lines(&prefix, &mid_code, &theme);
        assert!(mid_spans[0].iter().any(|s| s.color == theme.accent_magenta));
        assert!(mid_spans[0].iter().any(|s| s.color == theme.accent_green));
    }
}
