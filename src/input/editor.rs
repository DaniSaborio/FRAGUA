//! Manejo de teclado en la vista principal del editor (`input::editor`).
//!
//! Prioridad de captura de teclas:
//! 1. Modal de apertura rápida (`Ctrl+P` / [`FuzzyFinder`]).
//! 2. Atajos globales (`Alt+←/→`, `Ctrl+\``, `Ctrl+Shift+T/B/P/O/Q`).
//! 3. Terminal integrada cuando `focus == FocusTarget::Terminal`.
//! 4. Barra superior de búsqueda en archivo (`Ctrl+F`).
//! 5. Edición normal de código en [`EditorState`].

use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::editor::EditorState;
use crate::input::{FocusTarget, InputOutcome};
use crate::lsp::{LspManager, LspServerModal};
use crate::terminal::TerminalState;
use crate::ui::Theme;
use crate::workspace::{FuzzyFinder, GlobalSearch};

/// Procesa un evento de teclado en la vista del editor y devuelve la acción requerida.
#[allow(clippy::too_many_arguments)]
pub fn handle_editor_key_event(
    event: &KeyEvent,
    modifiers: ModifiersState,
    focus: &mut FocusTarget,
    editor: &mut EditorState,
    terminal: &mut TerminalState,
    finder: &mut Option<FuzzyFinder>,
    global_search: &mut Option<GlobalSearch>,
    lsp: &mut LspManager,
    lsp_modal: &mut Option<LspServerModal>,
    visible_lines: usize,
    visible_cols: usize,
    theme: &Theme,
) -> InputOutcome {
    if event.state != ElementState::Pressed {
        return InputOutcome::Ignored;
    }

    let ctrl = modifiers.control_key();
    let shift = modifiers.shift_key();
    let alt = modifiers.alt_key();

    // ─── 1. Buscador Fuzzy Efímero (Ctrl+P) ──────────────────────────────────
    if let Some(f) = finder.as_mut() {
        return handle_finder_keys(event, ctrl, alt, f);
    }

    // ─── 1A. Buscador Global en Proyecto (Ctrl+Shift+F) ──────────────────────
    if let Some(gs) = global_search.as_mut() {
        return handle_global_search_keys(event, ctrl, alt, gs, || editor.clipboard_text());
    }

    // ─── 1B. Gestor de Servidores LSP (Ctrl+L) ───────────────────────────────
    if let Some(modal) = lsp_modal.as_mut() {
        return handle_lsp_modal_keys(event, ctrl, alt, modal, || editor.clipboard_text());
    }

    // ─── 1C. Diálogo compacto de Rename LSP (F2) ─────────────────────────────
    if let Some(rename) = lsp.rename_prompt.as_mut() {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                lsp.rename_prompt = None;
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::Enter) => return InputOutcome::LspSubmitRename,
            Key::Named(NamedKey::Backspace) => {
                rename.input.pop();
                return InputOutcome::Redraw;
            }
            Key::Character(c) if ctrl && !alt && c.eq_ignore_ascii_case("v") => {
                if let Some(txt) = editor.clipboard_text() {
                    for ch in txt.chars() {
                        if !ch.is_control() {
                            rename.input.push(ch);
                        }
                    }
                    return InputOutcome::Redraw;
                }
                return InputOutcome::Ignored;
            }
            _ => {
                if !ctrl && !alt
                    && let Some(txt) = &event.text
                {
                    let mut added = false;
                    for ch in txt.chars() {
                        if !ch.is_control() {
                            rename.input.push(ch);
                            added = true;
                        }
                    }
                    if added {
                        return InputOutcome::Redraw;
                    }
                }
            }
        }
        return InputOutcome::Ignored;
    }

    // ─── 2. Atajos Globales (funcionan desde Editor o Terminal) ──────────────
    if alt && !ctrl && !shift {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => {
                *focus = FocusTarget::Editor;
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::ArrowRight) => {
                if !editor.show_terminal {
                    editor.show_terminal = true;
                    *focus = FocusTarget::Terminal;
                    return InputOutcome::LayoutChanged;
                }
                *focus = FocusTarget::Terminal;
                return InputOutcome::Redraw;
            }
            _ => {}
        }
    }

    // Ctrl+` o Ctrl+º (teclados ES) -> alternar foco entre Editor y Terminal;
    // Ctrl++ / Ctrl+- / Ctrl+0 -> ajustar o restaurar el zoom global de la GUI.
    if ctrl && !alt {
        if let Key::Character(c) = &event.logical_key {
            let lower = c.to_ascii_lowercase();
            match lower.as_str() {
                "+" | "=" => return InputOutcome::ZoomIn,
                "-" | "_" => return InputOutcome::ZoomOut,
                "0" => return InputOutcome::ZoomReset,
                _ => {}
            }
            if lower == "`" || lower == "º" || lower == "ª" || lower == "~" {
                if *focus == FocusTarget::Editor {
                    if !editor.show_terminal {
                        editor.show_terminal = true;
                        *focus = FocusTarget::Terminal;
                        return InputOutcome::LayoutChanged;
                    }
                    *focus = FocusTarget::Terminal;
                } else {
                    *focus = FocusTarget::Editor;
                }
                return InputOutcome::Redraw;
            }

            if !shift && lower == "l" {
                return InputOutcome::OpenLspManager;
            }

            if shift {
                match lower.as_str() {
                    "t" => {
                        editor.show_terminal = !editor.show_terminal;
                        if !editor.show_terminal && *focus == FocusTarget::Terminal {
                            *focus = FocusTarget::Editor;
                        } else if editor.show_terminal {
                            *focus = FocusTarget::Terminal;
                        }
                        return InputOutcome::LayoutChanged;
                    }
                    "b" => {
                        editor.show_sidebar = !editor.show_sidebar;
                        return InputOutcome::LayoutChanged;
                    }
                    "f" => return InputOutcome::OpenGlobalSearch,
                    "p" => return InputOutcome::OpenFinder,
                    "o" => return InputOutcome::OpenWelcome,
                    "l" => return InputOutcome::LspRestart,
                    "q" => return InputOutcome::Quit,
                    _ => {}
                }
            }
        }
    }

    // ─── 3. Terminal Integrada ───────────────────────────────────────────────
    if *focus == FocusTarget::Terminal {
        if ctrl && shift && !alt
            && let Key::Character(c) = &event.logical_key
        {
            if c.eq_ignore_ascii_case("c") {
                return InputOutcome::TerminalCopySelection;
            }
            if c.eq_ignore_ascii_case("v") {
                if let Some(txt) = editor.clipboard_text() {
                    terminal.clear_selection();
                    terminal.paste_text(&txt);
                    return InputOutcome::Redraw;
                }
                return InputOutcome::Ignored;
            }
        }

        if terminal.handle_key_event(event, modifiers) {
            terminal.clear_selection();
            return InputOutcome::Redraw;
        }
        return InputOutcome::Ignored;
    }

    // ─── 4. Barra Superior de Búsqueda y Reemplazo (Ctrl+F / Ctrl+H) ─────────
    if editor.search.active {
        lsp.dismiss_popups();
        return handle_search_keys(event, ctrl, shift, alt, editor, visible_lines, visible_cols);
    }

    // ─── 4A. Navegación en Popup Flotante de Acciones Rápidas LSP (Ctrl+.) ───
    if let Some(ca) = lsp.code_actions.as_mut() {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                lsp.code_actions = None;
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::ArrowUp) => {
                ca.move_up();
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::ArrowDown) => {
                ca.move_down();
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::Enter) => return InputOutcome::LspAcceptCodeAction,
            _ => {
                lsp.code_actions = None;
            }
        }
    }

    // ─── 4B. Navegación en Popup Flotante de Autocompletado LSP ──────────────
    if let Some(popup) = lsp.completion.as_mut() {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                lsp.dismiss_popups();
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::ArrowUp) => {
                popup.move_up();
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::ArrowDown) => {
                popup.move_down(8);
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Tab) => {
                return InputOutcome::LspAcceptCompletion;
            }
            Key::Character(c) if ctrl && !alt => match c.to_ascii_lowercase().as_str() {
                "p" => {
                    popup.move_up();
                    return InputOutcome::Redraw;
                }
                "n" => {
                    popup.move_down(8);
                    return InputOutcome::Redraw;
                }
                _ => {}
            },
            _ => {}
        }
    }

    // ─── 5. Atajos LSP y Edición Normal de Código ────────────────────────────
    if alt && !ctrl {
        if !shift && matches!(&event.logical_key, Key::Named(NamedKey::Backspace)) {
            return InputOutcome::LspJumpBack;
        }
        if let Key::Character(c) = &event.logical_key {
            let lower = c.to_ascii_lowercase();
            if !shift && lower == "z" {
                editor.toggle_word_wrap();
                editor.ensure_cursor_visible(visible_lines, visible_cols);
                return InputOutcome::Redraw;
            }
            if shift && lower == "f" {
                return InputOutcome::LspFormatDocument;
            }
            if shift && lower == "s" {
                editor.toggle_format_on_save();
                return InputOutcome::Redraw;
            }
        }
    }

    if !ctrl && !alt {
        match &event.logical_key {
            Key::Named(NamedKey::F2) => return InputOutcome::LspStartRename,
            Key::Named(NamedKey::F12) => return InputOutcome::LspGotoDefinition,
            Key::Named(NamedKey::F8) => {
                return if shift {
                    InputOutcome::LspPrevDiagnostic
                } else {
                    InputOutcome::LspNextDiagnostic
                };
            }
            _ => {}
        }
    }

    if ctrl && !alt {
        match &event.logical_key {
            Key::Named(NamedKey::Space) => {
                return if shift {
                    InputOutcome::LspSignatureHelp
                } else {
                    InputOutcome::LspTriggerCompletion
                };
            }
            Key::Character(c) => match c.to_ascii_lowercase().as_str() {
                " " => {
                    return if shift {
                        InputOutcome::LspSignatureHelp
                    } else {
                        InputOutcome::LspTriggerCompletion
                    };
                }
                "." => return InputOutcome::LspCodeAction,
                "k" => return InputOutcome::LspHover,
                "p" => {
                    lsp.dismiss_popups();
                    return InputOutcome::OpenFinder;
                }
                "f" => {
                    lsp.dismiss_popups();
                    editor.open_search();
                    return InputOutcome::Redraw;
                }
                "h" => {
                    lsp.dismiss_popups();
                    editor.open_replace();
                    return InputOutcome::Redraw;
                }
                "s" => return InputOutcome::SaveRequested,
                "b" => {
                    editor.show_sidebar = !editor.show_sidebar;
                    return InputOutcome::LayoutChanged;
                }
                "z" => {
                    lsp.dismiss_popups();
                    if shift {
                        editor.redo();
                    } else {
                        editor.undo();
                    }
                    editor.ensure_cursor_visible(visible_lines, visible_cols);
                    return InputOutcome::Redraw;
                }
                "y" => {
                    lsp.dismiss_popups();
                    editor.redo();
                    editor.ensure_cursor_visible(visible_lines, visible_cols);
                    return InputOutcome::Redraw;
                }
                "c" => {
                    editor.copy();
                    return InputOutcome::Redraw;
                }
                "x" => {
                    lsp.dismiss_popups();
                    editor.cut();
                    editor.ensure_cursor_visible(visible_lines, visible_cols);
                    return InputOutcome::Redraw;
                }
                "v" => {
                    lsp.dismiss_popups();
                    editor.paste();
                    editor.ensure_cursor_visible(visible_lines, visible_cols);
                    return InputOutcome::Redraw;
                }
                "a" => {
                    lsp.dismiss_popups();
                    editor.select_all();
                    return InputOutcome::Redraw;
                }
                "q" => return InputOutcome::Quit,
                _ => {}
            },
            _ => {}
        }
    }

    match &event.logical_key {
        Key::Named(NamedKey::Escape) => {
            if lsp.hover.is_some()
                || lsp.completion.is_some()
                || lsp.code_actions.is_some()
                || lsp.signature_help.is_some()
            {
                lsp.dismiss_popups();
                return InputOutcome::Redraw;
            }
            editor.clear_selection();
            editor.status_notice = None;
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::ArrowLeft) => {
            lsp.dismiss_popups();
            editor.move_left(shift, ctrl);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::ArrowRight) => {
            lsp.dismiss_popups();
            editor.move_right(shift, ctrl);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::ArrowUp) => {
            lsp.dismiss_popups();
            editor.move_up(shift);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::ArrowDown) => {
            lsp.dismiss_popups();
            editor.move_down(shift);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Home) => {
            lsp.dismiss_popups();
            editor.move_home(shift, ctrl);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::End) => {
            lsp.dismiss_popups();
            editor.move_end(shift, ctrl);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::PageUp) => {
            lsp.dismiss_popups();
            editor.page_up(visible_lines, shift);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::PageDown) => {
            lsp.dismiss_popups();
            editor.page_down(visible_lines, shift);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Enter) => {
            lsp.dismiss_popups();
            editor.insert_newline();
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Tab) => {
            lsp.dismiss_popups();
            editor.insert_tab(theme.tab_width);
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Backspace) => {
            editor.backspace();
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Delete) => {
            lsp.dismiss_popups();
            editor.delete_forward();
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        _ => {}
    }

    if !ctrl && !alt {
        if let Some(text) = &event.text {
            let clean: String = text.chars().filter(|c| !c.is_control()).collect();
            if !clean.is_empty() {
                editor.insert_str(&clean);
                editor.ensure_cursor_visible(visible_lines, visible_cols);
                return InputOutcome::Redraw;
            }
        }
    }

    InputOutcome::Ignored
}

/// Procesa las teclas cuando el modal del Gestor de Servidores LSP (`Ctrl+L`) está abierto.
fn handle_lsp_modal_keys<F>(
    event: &KeyEvent,
    ctrl: bool,
    alt: bool,
    modal: &mut LspServerModal,
    mut clipboard_text: F,
) -> InputOutcome
where
    F: FnMut() -> Option<String>,
{
    if modal.editing_command {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                modal.cancel_edit_command();
                return InputOutcome::Redraw;
            }
            Key::Named(NamedKey::Enter) => return InputOutcome::LspManagerApplyCommand,
            Key::Named(NamedKey::Backspace) => {
                modal.pop_command_char();
                return InputOutcome::Redraw;
            }
            Key::Character(c) if ctrl && !alt && c.eq_ignore_ascii_case("v") => {
                if let Some(txt) = clipboard_text() {
                    modal.push_command_str(&txt);
                    return InputOutcome::Redraw;
                }
                return InputOutcome::Ignored;
            }
            _ => {
                if !ctrl && !alt {
                    if let Some(txt) = &event.text {
                        let before = modal.command_input.len();
                        modal.push_command_str(txt);
                        if modal.command_input.len() != before {
                            return InputOutcome::Redraw;
                        }
                    }
                }
            }
        }
        return InputOutcome::Ignored;
    }

    match &event.logical_key {
        Key::Named(NamedKey::Escape) => InputOutcome::CloseLspManager,
        Key::Named(NamedKey::ArrowUp) => {
            modal.move_up();
            InputOutcome::Redraw
        }
        Key::Named(NamedKey::ArrowDown) => {
            modal.move_down();
            InputOutcome::Redraw
        }
        Key::Named(NamedKey::Enter) => InputOutcome::LspManagerStartSelected,
        Key::Named(NamedKey::Space) => InputOutcome::LspManagerToggleSelected,
        Key::Named(NamedKey::F5) => InputOutcome::LspManagerRescan,
        Key::Character(c) if ctrl && !alt => match c.to_ascii_lowercase().as_str() {
            "l" => InputOutcome::CloseLspManager,
            "q" => InputOutcome::Quit,
            _ => InputOutcome::Ignored,
        },
        Key::Character(c) if !ctrl && !alt => match c.to_ascii_lowercase().as_str() {
            "k" => {
                modal.move_up();
                InputOutcome::Redraw
            }
            "j" => {
                modal.move_down();
                InputOutcome::Redraw
            }
            "r" => InputOutcome::LspManagerStartSelected,
            "s" => InputOutcome::LspManagerStopSelected,
            "d" => InputOutcome::LspManagerToggleSelected,
            "c" => InputOutcome::LspManagerCycleCandidate,
            "e" => InputOutcome::LspManagerEditCommand,
            "i" => InputOutcome::LspManagerInstallSelected,
            "f" => InputOutcome::LspManagerRescan,
            _ => InputOutcome::Ignored,
        },
        _ => InputOutcome::Ignored,
    }
}

/// Procesa las teclas cuando el modal `Ctrl+P` está abierto.
fn handle_finder_keys(
    event: &KeyEvent,
    ctrl: bool,
    alt: bool,
    finder: &mut FuzzyFinder,
) -> InputOutcome {
    match &event.logical_key {
        Key::Named(NamedKey::Escape) => return InputOutcome::CloseFinder,
        Key::Named(NamedKey::ArrowUp) => {
            finder.move_up();
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::ArrowDown) => {
            finder.move_down();
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Enter) => {
            if let Some(path) = finder.selected_path() {
                return InputOutcome::OpenFile(path);
            }
            return InputOutcome::CloseFinder;
        }
        Key::Named(NamedKey::Backspace) => {
            finder.pop_char();
            return InputOutcome::Redraw;
        }
        Key::Character(c) if ctrl => match c.to_ascii_lowercase().as_str() {
            "p" | "k" => {
                finder.move_up();
                return InputOutcome::Redraw;
            }
            "n" | "j" => {
                finder.move_down();
                return InputOutcome::Redraw;
            }
            _ => return InputOutcome::Ignored,
        },
        _ => {
            if !ctrl && !alt {
                if let Some(txt) = &event.text {
                    let mut added = false;
                    for ch in txt.chars() {
                        if !ch.is_control() {
                            finder.push_char(ch);
                            added = true;
                        }
                    }
                    if added {
                        return InputOutcome::Redraw;
                    }
                }
            }
        }
    }
    InputOutcome::Ignored
}

/// Procesa las teclas cuando el modal de búsqueda global `Ctrl+Shift+F` está abierto.
fn handle_global_search_keys<F>(
    event: &KeyEvent,
    ctrl: bool,
    alt: bool,
    gs: &mut GlobalSearch,
    mut clipboard_text: F,
) -> InputOutcome
where
    F: FnMut() -> Option<String>,
{
    match &event.logical_key {
        Key::Named(NamedKey::Escape) => return InputOutcome::CloseGlobalSearch,
        Key::Named(NamedKey::ArrowUp) => {
            gs.move_up();
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::ArrowDown) => {
            gs.move_down();
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Enter) => {
            if let Some(m) = gs.selected_match() {
                return InputOutcome::OpenGlobalSearchMatch {
                    path: m.path.clone(),
                    line: m.line,
                    col: m.col,
                };
            }
            return InputOutcome::CloseGlobalSearch;
        }
        Key::Named(NamedKey::Backspace) => {
            gs.pop_char();
            return InputOutcome::Redraw;
        }
        Key::Character(c) if ctrl && !alt => match c.to_ascii_lowercase().as_str() {
            "p" | "k" => {
                gs.move_up();
                return InputOutcome::Redraw;
            }
            "n" | "j" => {
                gs.move_down();
                return InputOutcome::Redraw;
            }
            "v" => {
                if let Some(txt) = clipboard_text() {
                    gs.push_str(&txt);
                    return InputOutcome::Redraw;
                }
                return InputOutcome::Ignored;
            }
            _ => return InputOutcome::Ignored,
        },
        _ => {
            if !ctrl
                && !alt
                && let Some(txt) = &event.text
            {
                let mut added = false;
                for ch in txt.chars() {
                    if !ch.is_control() {
                        gs.push_char(ch);
                        added = true;
                    }
                }
                if added {
                    return InputOutcome::Redraw;
                }
            }
        }
    }
    InputOutcome::Ignored
}

/// Procesa las teclas cuando la barra superior de búsqueda/reemplazo (`Ctrl+F` / `Ctrl+H`) está activa.
fn handle_search_keys(
    event: &KeyEvent,
    ctrl: bool,
    shift: bool,
    alt: bool,
    editor: &mut EditorState,
    visible_lines: usize,
    visible_cols: usize,
) -> InputOutcome {
    match &event.logical_key {
        Key::Named(NamedKey::Escape) => {
            editor.search.close();
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Tab) => {
            if editor.search.replace_mode {
                editor.search.toggle_focus();
                return InputOutcome::Redraw;
            }
            return InputOutcome::Ignored;
        }
        Key::Named(NamedKey::Enter) => {
            if editor.search.replace_mode && (ctrl || alt) {
                editor.replace_all();
            } else if editor.search.replace_mode && editor.search.focus_replace {
                editor.replace_current();
            } else if shift {
                editor.search_prev();
            } else {
                editor.search_next();
            }
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Named(NamedKey::Backspace) => {
            if editor.search.replace_mode && editor.search.focus_replace {
                editor.replace_pop_char();
            } else {
                editor.search_pop_char();
            }
            editor.ensure_cursor_visible(visible_lines, visible_cols);
            return InputOutcome::Redraw;
        }
        Key::Character(c) if ctrl && !alt => match c.to_ascii_lowercase().as_str() {
            "p" => {
                editor.search.close();
                return InputOutcome::OpenFinder;
            }
            "s" => return InputOutcome::SaveRequested,
            "h" => {
                editor.open_replace();
                return InputOutcome::Redraw;
            }
            "f" => {
                editor.search.focus_replace = false;
                editor.search_next();
                editor.ensure_cursor_visible(visible_lines, visible_cols);
                return InputOutcome::Redraw;
            }
            "v" => {
                if let Some(txt) = editor.clipboard_text() {
                    for ch in txt.chars() {
                        if !ch.is_control() {
                            if editor.search.replace_mode && editor.search.focus_replace {
                                editor.replace_push_char(ch);
                            } else {
                                editor.search_push_char(ch);
                            }
                        }
                    }
                    editor.ensure_cursor_visible(visible_lines, visible_cols);
                    return InputOutcome::Redraw;
                }
                return InputOutcome::Ignored;
            }
            _ => return InputOutcome::Ignored,
        },
        _ => {
            if !ctrl
                && !alt
                && let Some(txt) = &event.text
            {
                let mut added = false;
                for ch in txt.chars() {
                    if !ch.is_control() {
                        if editor.search.replace_mode && editor.search.focus_replace {
                            editor.replace_push_char(ch);
                        } else {
                            editor.search_push_char(ch);
                        }
                        added = true;
                    }
                }
                if added {
                    editor.ensure_cursor_visible(visible_lines, visible_cols);
                    return InputOutcome::Redraw;
                }
            }
        }
    }
    InputOutcome::Ignored
}
