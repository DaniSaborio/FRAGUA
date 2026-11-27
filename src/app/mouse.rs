//! Interacción con ratón y hit-testing (`app::mouse`).
//!
//! Centraliza toda la lógica de puntero separada por pantalla:
//! - Detección de hover ([`HoverTarget`]) para redibujar solo cuando el cursor cambia de control.
//! - Manejo de clics izquierdos tanto en la pantalla de bienvenida como en el editor.
//! - Rueda del ratón dirigida al panel bajo el puntero (lista de proyectos, explorador,
//!   terminal o editor de código).
//! - Conversión exacta de coordenadas de píxel a `(línea, columna)` para posicionar el cursor.

use crate::app::{App, AppScreen};
use crate::app::welcome::WelcomeFocus;
use crate::input::FocusTarget;
use crate::lsp::client::LspServerKind;
use crate::renderer::scene::{completion_popup_rect, lsp_modal_row_height};
use crate::renderer::text::helpers::char_col_for_visual_col;
use crate::renderer::welcome_scene::{project_row_height, welcome_visible_project_rows};
use crate::ui::layout::{FINDER_HEADER_H, SIDEBAR_HEADER_H};

/// Elemento interactivo actualmente bajo el cursor del ratón.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverTarget {
    None,
    // Vista del editor
    SearchBar,
    BtnSearchPrev,
    BtnSearchNext,
    BtnSearchClear,
    BtnHome,
    StatusFocus,
    BtnLsp,
    BtnOpen,
    BtnSave,
    BtnSide,
    BtnTerm,
    BtnRestart,
    BtnClear,
    BtnTreeCollapse,
    BtnDiagPrev,
    BtnDiagNext,
    ErrorBanner,
    QuickCmd(usize),
    SidebarRow(usize),
    // Modal Gestor de Servidores LSP
    LspModalRescan,
    LspModalClose,
    LspModalRow(usize),
    LspModalCmdInput,
    LspModalAction(usize),
    // Pantalla de bienvenida
    WelcomeBack,
    WelcomePathInput,
    WelcomeOpenPath,
    WelcomeBrowseDir,
    WelcomeBrowseFile,
    WelcomeOpenCwd,
    WelcomeNewFile,
    WelcomeProjectRow(usize),
}

impl App {
    /// Determina qué elemento interactivo está bajo `(px, py)` en la pantalla activa.
    pub fn compute_hover_target(&self, px: f32, py: f32) -> HoverTarget {
        match self.screen {
            AppScreen::Welcome => self.compute_welcome_hover(px, py),
            AppScreen::Editor => self.compute_editor_hover(px, py),
        }
    }

    fn compute_welcome_hover(&self, px: f32, py: f32) -> HoverTarget {
        let Some(renderer) = &self.renderer else {
            return HoverTarget::None;
        };
        let layout = renderer.welcome_layout(&self.theme, self.has_editor_session);

        if layout.btn_back_editor.contains(px, py) {
            return HoverTarget::WelcomeBack;
        }
        if layout.path_input.contains(px, py) {
            return HoverTarget::WelcomePathInput;
        }
        if layout.btn_open_path.contains(px, py) {
            return HoverTarget::WelcomeOpenPath;
        }
        if layout.btn_browse_dir.contains(px, py) {
            return HoverTarget::WelcomeBrowseDir;
        }
        if layout.btn_browse_file.contains(px, py) {
            return HoverTarget::WelcomeBrowseFile;
        }
        if layout.btn_open_cwd.contains(px, py) {
            return HoverTarget::WelcomeOpenCwd;
        }
        if layout.btn_new_file.contains(px, py) {
            return HoverTarget::WelcomeNewFile;
        }
        if layout.projects_list.contains(px, py) {
            let row_h = project_row_height(layout.scale);
            let row = ((py - layout.projects_list.y) / row_h).floor() as usize;
            if self.welcome.scroll + row < self.welcome.projects.len() {
                return HoverTarget::WelcomeProjectRow(row);
            }
        }
        HoverTarget::None
    }

    fn compute_editor_hover(&self, px: f32, py: f32) -> HoverTarget {
        if self.finder.is_some() {
            return HoverTarget::None;
        }
        let Some(renderer) = &self.renderer else {
            return HoverTarget::None;
        };
        let layout = renderer.editor_layout(&self.theme, &self.editor);

        if self.lsp_modal.is_some() {
            if layout.lsp_modal_btn_rescan.contains(px, py) {
                return HoverTarget::LspModalRescan;
            }
            if layout.lsp_modal_btn_close.contains(px, py) {
                return HoverTarget::LspModalClose;
            }
            if layout.lsp_modal_cmd_input.contains(px, py) {
                return HoverTarget::LspModalCmdInput;
            }
            for (i, rect) in layout.lsp_modal_actions.iter().enumerate() {
                if rect.contains(px, py) {
                    return HoverTarget::LspModalAction(i);
                }
            }
            if layout.lsp_modal_list.contains(px, py) {
                let row_h = lsp_modal_row_height(layout.scale);
                let row = ((py - layout.lsp_modal_list.y) / row_h).floor() as usize;
                if row < LspServerKind::ALL.len() {
                    return HoverTarget::LspModalRow(row);
                }
            }
            return HoverTarget::None;
        }

        if layout.btn_search_prev.contains(px, py) {
            return HoverTarget::BtnSearchPrev;
        }
        if layout.btn_search_next.contains(px, py) {
            return HoverTarget::BtnSearchNext;
        }
        if layout.btn_search_clear.contains(px, py) {
            return HoverTarget::BtnSearchClear;
        }
        if layout.search_bar.contains(px, py) {
            return HoverTarget::SearchBar;
        }
        if layout.btn_home.contains(px, py) {
            return HoverTarget::BtnHome;
        }
        if layout.status_focus.contains(px, py) {
            return HoverTarget::StatusFocus;
        }
        if layout.btn_lsp.contains(px, py) {
            return HoverTarget::BtnLsp;
        }
        if layout.btn_open.contains(px, py) {
            return HoverTarget::BtnOpen;
        }
        if layout.btn_save.contains(px, py) {
            return HoverTarget::BtnSave;
        }
        if layout.btn_toggle_sidebar.contains(px, py) {
            return HoverTarget::BtnSide;
        }
        if layout.btn_toggle_terminal.contains(px, py) {
            return HoverTarget::BtnTerm;
        }
        if layout.btn_restart_term.contains(px, py) {
            return HoverTarget::BtnRestart;
        }
        if layout.btn_clear_term.contains(px, py) {
            return HoverTarget::BtnClear;
        }
        if layout.btn_tree_collapse.contains(px, py) {
            return HoverTarget::BtnTreeCollapse;
        }
        if layout.btn_diag_prev.contains(px, py) {
            return HoverTarget::BtnDiagPrev;
        }
        if layout.btn_diag_next.contains(px, py) {
            return HoverTarget::BtnDiagNext;
        }
        if let Some(banner) = layout.error_banner {
            if banner.contains(px, py) {
                return HoverTarget::ErrorBanner;
            }
        }
        for (i, rect) in layout.quick_cmd_buttons.iter().enumerate() {
            if rect.contains(px, py) {
                return HoverTarget::QuickCmd(i);
            }
        }
        if let Some(files_rect) = layout.sidebar_files {
            if files_rect.contains(px, py) {
                let list_top = files_rect.y + ((SIDEBAR_HEADER_H + 4.0) * layout.scale).round();
                if py >= list_top {
                    let row_h = (self.theme.ui_line_height * layout.scale).round().max(1.0);
                    let row = ((py - list_top) / row_h).floor() as usize;
                    if self.explorer.scroll + row < self.explorer.rows.len() {
                        return HoverTarget::SidebarRow(row);
                    }
                }
            }
        }
        HoverTarget::None
    }

    /// Procesa un clic izquierdo en `(px, py)`. Devuelve `true` si se debe repintar.
    pub fn handle_mouse_press(&mut self, px: f32, py: f32) -> bool {
        match self.screen {
            AppScreen::Welcome => self.handle_welcome_click(px, py),
            AppScreen::Editor => self.handle_editor_click(px, py),
        }
    }

    fn handle_welcome_click(&mut self, px: f32, py: f32) -> bool {
        let Some(renderer) = &self.renderer else {
            return false;
        };
        let layout = renderer.welcome_layout(&self.theme, self.has_editor_session);

        if layout.btn_back_editor.contains(px, py) && self.has_editor_session {
            self.return_to_editor();
            return true;
        }
        if layout.path_input.contains(px, py) {
            self.welcome.focus = WelcomeFocus::PathInput;
            self.welcome.status_message = None;
            return true;
        }
        if layout.btn_open_path.contains(px, py) {
            match self.welcome.resolve_typed_path() {
                Ok(path) => self.open_target(path),
                Err(msg) => {
                    self.welcome.focus = WelcomeFocus::PathInput;
                    self.welcome.status_message = Some(msg);
                }
            }
            return true;
        }
        if layout.btn_browse_dir.contains(px, py) {
            self.trigger_native_dialog(true);
            return true;
        }
        if layout.btn_browse_file.contains(px, py) {
            self.trigger_native_dialog(false);
            return true;
        }
        if layout.btn_open_cwd.contains(px, py) {
            let cwd = self.welcome.cwd.clone();
            self.open_target(cwd);
            return true;
        }
        if layout.btn_new_file.contains(px, py) {
            self.open_new_file();
            return true;
        }
        if layout.projects_list.contains(px, py) {
            let row_h = project_row_height(layout.scale);
            let row = ((py - layout.projects_list.y) / row_h).floor() as usize;
            let idx = self.welcome.scroll + row;
            if let Some(entry) = self.welcome.projects.get(idx) {
                let path = entry.path.clone();
                self.welcome.selected = idx;
                self.open_target(path);
                return true;
            }
        }

        false
    }

    fn handle_editor_click(&mut self, px: f32, py: f32) -> bool {
        let Some(renderer) = &self.renderer else {
            return false;
        };
        let layout = renderer.editor_layout(&self.theme, &self.editor);
        let vis_lines = renderer.text.visible_code_lines(&layout);
        let vis_cols = renderer.text.visible_code_cols(&layout);

        // 1. Modal Ctrl+P abierto
        if let Some(f) = &mut self.finder {
            if !layout.finder_modal.contains(px, py) {
                self.close_finder();
                return true;
            }
            let row_h = (self.theme.ui_line_height * layout.scale).round().max(1.0);
            let list_top = layout.finder_modal.y + ((FINDER_HEADER_H + 6.0) * layout.scale).round();
            if py >= list_top && py <= layout.finder_modal.bottom() {
                let list_h = (layout.finder_modal.h - (FINDER_HEADER_H + 14.0) * layout.scale).max(20.0);
                let max_items = ((list_h / row_h).floor() as usize).max(1);
                let clicked_idx = ((py - list_top) / row_h).floor() as usize;
                let matches = f.visible_matches(max_items);
                if let Some(entry) = matches.get(clicked_idx) {
                    let path = entry.path.clone();
                    self.close_finder();
                    self.editor.open_file(path.clone());
                    self.explorer.reveal_path(&path);
                    self.sync_lsp_open();
                    self.refresh_diagnostics();
                    self.focus = FocusTarget::Editor;
                    self.update_title();
                    return true;
                }
            }
            return false;
        }

        // 1A. Modal del Gestor de Servidores LSP (Ctrl+L)
        if self.lsp_modal.is_some() {
            if !layout.lsp_modal.contains(px, py) || layout.lsp_modal_btn_close.contains(px, py) {
                self.close_lsp_manager();
                return true;
            }
            if layout.lsp_modal_btn_rescan.contains(px, py) {
                self.lsp_manager_rescan();
                return true;
            }
            if layout.lsp_modal_cmd_input.contains(px, py) {
                if !self
                    .lsp_modal
                    .as_ref()
                    .is_some_and(|m| m.editing_command)
                {
                    self.lsp_manager_edit_command();
                }
                return true;
            }
            if layout.lsp_modal_list.contains(px, py) {
                let row_h = lsp_modal_row_height(layout.scale);
                let row = ((py - layout.lsp_modal_list.y) / row_h).floor() as usize;
                if row < LspServerKind::ALL.len() {
                    if let Some(modal) = &mut self.lsp_modal {
                        modal.select(row);
                    }
                    return true;
                }
            }
            for (i, rect) in layout.lsp_modal_actions.iter().enumerate() {
                if rect.contains(px, py) {
                    match i {
                        0 => self.lsp_manager_start_selected(),
                        1 => self.lsp_manager_stop_selected(),
                        2 => self.lsp_manager_toggle_selected(),
                        3 => {
                            let editing = self
                                .lsp_modal
                                .as_ref()
                                .is_some_and(|m| m.editing_command);
                            if editing {
                                self.lsp_manager_apply_command();
                            } else {
                                let has_multi = self
                                    .lsp_modal
                                    .as_ref()
                                    .and_then(|m| {
                                        self.lsp
                                            .server_rows(self.editor.language)
                                            .get(m.selected)
                                            .map(|r| r.detected_count > 1)
                                    })
                                    .unwrap_or(false);
                                if has_multi {
                                    self.lsp_manager_cycle_candidate();
                                } else {
                                    self.lsp_manager_edit_command();
                                }
                            }
                        }
                        4 => self.lsp_manager_install_selected(),
                        _ => {}
                    }
                    return true;
                }
            }
            return true;
        }

        // 1B. Popup flotante de autocompletado o hover LSP
        if let Some(popup) = &self.lsp.completion {
            if let Some(rect) =
                completion_popup_rect(&layout, &renderer.text, &self.theme, &self.editor, popup)
            {
                if rect.contains(px, py) {
                    let pad = (8.0 * layout.scale).round();
                    let row_h = (self.theme.small_line_height * layout.scale).round().max(1.0);
                    if py >= rect.y + pad {
                        let clicked_row = ((py - (rect.y + pad)) / row_h).floor() as usize;
                        if let Some(item) = popup.item_at_visible_row(clicked_row).cloned() {
                            let (prefix_len, _) = self.editor.word_prefix_at_cursor();
                            self.editor.apply_lsp_completion(&item, prefix_len);
                            self.lsp.dismiss_popups();
                            self.notify_lsp_change();
                            self.editor.ensure_cursor_visible(vis_lines, vis_cols);
                            self.update_title();
                            return true;
                        }
                    }
                    return true;
                }
            }
            self.lsp.dismiss_popups();
        } else if self.lsp.hover.is_some() {
            self.lsp.dismiss_popups();
        }

        // 2. Barra superior (exclusivamente buscador Ctrl+F)
        if layout.btn_search_prev.contains(px, py) {
            self.focus = FocusTarget::Editor;
            if !self.editor.search.query.is_empty() {
                if !self.editor.search.active || self.editor.search.matches.is_empty() {
                    self.editor.open_search();
                }
                self.editor.search_prev();
                self.editor.ensure_cursor_visible(vis_lines, vis_cols);
            } else {
                self.editor.open_search();
            }
            self.update_title();
            return true;
        }
        if layout.btn_search_next.contains(px, py) {
            self.focus = FocusTarget::Editor;
            if !self.editor.search.query.is_empty() {
                if !self.editor.search.active || self.editor.search.matches.is_empty() {
                    self.editor.open_search();
                }
                self.editor.search_next();
                self.editor.ensure_cursor_visible(vis_lines, vis_cols);
            } else {
                self.editor.open_search();
            }
            self.update_title();
            return true;
        }
        if layout.btn_search_clear.contains(px, py) {
            self.editor.search.clear_and_close();
            self.focus = FocusTarget::Editor;
            self.update_title();
            return true;
        }
        if layout.search_bar.contains(px, py) {
            self.focus = FocusTarget::Editor;
            self.editor.open_search();
            self.update_title();
            return true;
        }

        // 3. Barra inferior: [Inicio], foco, [Abrir], [Guardar], [Archivos], [Terminal], [↺]
        if layout.btn_home.contains(px, py) {
            self.show_welcome();
            return true;
        }
        if layout.status_focus.contains(px, py) {
            if self.focus == FocusTarget::Editor {
                if !self.editor.show_terminal {
                    self.editor.show_terminal = true;
                    self.sync_terminal_size();
                }
                self.editor.search.close();
                self.focus = FocusTarget::Terminal;
            } else {
                self.focus = FocusTarget::Editor;
            }
            self.update_title();
            return true;
        }
        if layout.btn_lsp.contains(px, py) {
            self.toggle_lsp_manager();
            return true;
        }
        if layout.btn_open.contains(px, py) {
            self.editor.search.close();
            self.open_finder();
            return true;
        }
        if layout.btn_save.contains(px, py) {
            self.editor.save();
            self.notify_lsp_save();
            self.update_title();
            return true;
        }
        if layout.btn_toggle_sidebar.contains(px, py) {
            self.editor.show_sidebar = !self.editor.show_sidebar;
            self.sync_terminal_size();
            return true;
        }
        if layout.btn_toggle_terminal.contains(px, py) {
            self.editor.show_terminal = !self.editor.show_terminal;
            if !self.editor.show_terminal && self.focus == FocusTarget::Terminal {
                self.focus = FocusTarget::Editor;
            } else if self.editor.show_terminal {
                self.editor.search.close();
                self.terminal.ensure_started();
                self.focus = FocusTarget::Terminal;
            }
            self.sync_terminal_size();
            self.update_title();
            return true;
        }
        if layout.btn_restart_term.contains(px, py) {
            if !self.editor.show_terminal {
                self.editor.show_terminal = true;
                self.sync_terminal_size();
            }
            self.editor.search.close();
            self.terminal.restart();
            self.focus = FocusTarget::Terminal;
            self.update_title();
            return true;
        }

        // 4. Panel derecho: Terminal PTY y Comandos rápidos
        if layout.btn_clear_term.contains(px, py) {
            self.editor.search.close();
            self.terminal.clear_view_and_prompt();
            self.focus = FocusTarget::Terminal;
            self.update_title();
            return true;
        }
        if let Some(t_card) = layout.terminal_card {
            if t_card.contains(px, py) {
                self.editor.search.close();
                self.focus = FocusTarget::Terminal;
                if !self.terminal.alive {
                    self.terminal.restart();
                }
                self.update_title();
                return true;
            }
        }
        for (i, rect) in layout.quick_cmd_buttons.iter().enumerate() {
            if rect.contains(px, py) {
                self.editor.search.close();
                let cmd = self.terminal.quick_commands[i].command.clone();
                self.terminal.run_command(&cmd);
                self.focus = FocusTarget::Terminal;
                self.update_title();
                return true;
            }
        }

        // 5. Panel izquierdo: Explorador en árbol de directorios y archivos
        if layout.btn_tree_collapse.contains(px, py) {
            self.explorer.toggle_expand_collapse_all();
            return true;
        }
        if let Some(files_rect) = layout.sidebar_files {
            if files_rect.contains(px, py) {
                let list_top = files_rect.y + ((SIDEBAR_HEADER_H + 4.0) * layout.scale).round();
                if py >= list_top {
                    let row_h = (self.theme.ui_line_height * layout.scale).round().max(1.0);
                    let row = ((py - list_top) / row_h).floor() as usize;
                    let idx = self.explorer.scroll + row;
                    if idx < self.explorer.rows.len() {
                        if let Some(path) = self.explorer.toggle_row(idx) {
                            self.editor.open_file(path);
                            self.sync_lsp_open();
                            self.refresh_diagnostics();
                            self.focus = FocusTarget::Editor;
                            self.update_title();
                        }
                        return true;
                    }
                }
                return false;
            }
        }

        // 5B. Banner contextual de Error Advice (botones ↑/↓ o clic para ir al siguiente error)
        if layout.btn_diag_prev.contains(px, py) {
            self.focus = FocusTarget::Editor;
            self.jump_to_adjacent_diagnostic(false);
            self.update_title();
            return true;
        }
        if layout.btn_diag_next.contains(px, py) {
            self.focus = FocusTarget::Editor;
            self.jump_to_adjacent_diagnostic(true);
            self.update_title();
            return true;
        }
        if let Some(banner) = layout.error_banner {
            if banner.contains(px, py) {
                self.focus = FocusTarget::Editor;
                self.jump_to_adjacent_diagnostic(true);
                self.update_title();
                return true;
            }
        }

        // 6. Centro: Editor de código (`Ctrl+Clic` = Ir a definición LSP)
        if layout.editor_card.contains(px, py) {
            self.focus = FocusTarget::Editor;
            if self.editor.search.active {
                self.editor.search.close();
            }
            if self.modifiers.control_key() && !self.modifiers.alt_key() {
                self.place_cursor_from_pixel(px, py, false);
                self.dragging_code = false;
                self.trigger_lsp_definition();
                self.update_title();
                return true;
            }
            self.place_cursor_from_pixel(px, py, self.modifiers.shift_key());
            self.dragging_code = true;
            self.update_title();
            return true;
        }

        false
    }

    /// Procesa la rueda del ratón en la pantalla activa.
    pub fn handle_mouse_wheel(&mut self, lines: isize) {
        if lines == 0 {
            return;
        }
        let px = self.mouse_pos.x as f32;
        let py = self.mouse_pos.y as f32;

        match self.screen {
            AppScreen::Welcome => {
                let visible_rows = self
                    .renderer
                    .as_ref()
                    .map(|r| {
                        let layout = r.welcome_layout(&self.theme, self.has_editor_session);
                        welcome_visible_project_rows(&layout)
                    })
                    .unwrap_or(8);
                self.welcome.scroll_by(lines, visible_rows);
            }
            AppScreen::Editor => {
                if let Some(modal) = &mut self.lsp_modal {
                    if !modal.editing_command {
                        if lines > 0 {
                            modal.move_down();
                        } else {
                            modal.move_up();
                        }
                    }
                    return;
                }
                enum ScrollTarget {
                    Sidebar(usize),
                    Terminal,
                    Editor,
                }

                let target = self
                    .renderer
                    .as_ref()
                    .map(|r| {
                        let layout = r.editor_layout(&self.theme, &self.editor);
                        if let Some(sf) = layout.sidebar_files {
                            if sf.contains(px, py) {
                                return ScrollTarget::Sidebar(
                                    r.text.sidebar_visible_rows(&layout, &self.theme),
                                );
                            }
                        }
                        if let Some(tc) = layout.terminal_card {
                            if tc.contains(px, py) {
                                return ScrollTarget::Terminal;
                            }
                        }
                        ScrollTarget::Editor
                    })
                    .unwrap_or(ScrollTarget::Editor);

                match target {
                    ScrollTarget::Sidebar(visible_rows) => {
                        self.explorer.scroll_by(lines, visible_rows);
                    }
                    ScrollTarget::Terminal => {
                        self.terminal.scroll_by(lines);
                    }
                    ScrollTarget::Editor => {
                        self.editor.scroll_lines(lines);
                    }
                }
            }
        }
    }

    /// Coloca el cursor del editor en la línea y columna correspondientes al píxel `(px, py)`.
    pub fn place_cursor_from_pixel(&mut self, px: f32, py: f32, extend: bool) {
        let Some(renderer) = &self.renderer else {
            return;
        };
        let layout = renderer.editor_layout(&self.theme, &self.editor);
        let line_h = renderer.text.code_line_height.max(1.0);
        let char_w = renderer.text.char_width.max(1.0);

        let rel_y = (py - layout.code_area.y).max(0.0);
        let row = (rel_y / line_h).floor() as usize;
        let target_line =
            (self.editor.scroll_y + row).min(self.editor.total_lines().saturating_sub(1));

        let rel_x = (px - layout.code_area.x).max(0.0);
        let vis_col = self.editor.scroll_x + (rel_x / char_w).round() as usize;
        let raw_line = self.editor.line_string(target_line);
        let char_col = char_col_for_visual_col(&raw_line, vis_col, self.theme.tab_width);

        self.editor
            .set_cursor_at_line_col(target_line, char_col, extend);
    }
}
