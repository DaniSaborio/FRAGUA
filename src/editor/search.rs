//! Estado de búsqueda incremental dentro del archivo activo (`Ctrl+F`).
//!
//! Mantiene la consulta, la lista de coincidencias `(start_char, end_char)` en el `Rope`
//! y el índice de la coincidencia enfocada.

/// Estado de la barra superior de búsqueda y reemplazo (`Ctrl+F` / `Ctrl+H`).
#[derive(Debug, Default)]
pub struct SearchState {
    /// Indica si la barra de búsqueda está capturando el teclado.
    pub active: bool,
    /// Si `true`, muestra también el campo de reemplazo (`Ctrl+H`).
    pub replace_mode: bool,
    /// Si `true` y `replace_mode` está activo, el teclado escribe en el campo de reemplazo.
    pub focus_replace: bool,
    /// Texto buscado actualmente (búsqueda insensible a mayúsculas/minúsculas).
    pub query: String,
    /// Texto de reemplazo para `Ctrl+H`.
    pub replace_text: String,
    /// Pares `(start_char, end_char)` dentro del `Rope`.
    pub matches: Vec<(usize, usize)>,
    /// Índice dentro de `matches` de la coincidencia actualmente seleccionada.
    pub current: usize,
    /// Posición original del cursor al abrir la búsqueda para elegir la coincidencia más cercana.
    pub origin_cursor: usize,
}

impl SearchState {
    /// Activa la búsqueda; si había texto seleccionado en una sola línea, lo usa como consulta inicial.
    pub fn open(&mut self, initial: Option<String>, origin_cursor: usize) {
        self.active = true;
        self.focus_replace = false;
        self.origin_cursor = origin_cursor;
        if let Some(q) = initial
            && !q.is_empty()
            && !q.contains('\n')
        {
            self.query = q;
        }
    }

    /// Activa la barra en modo Buscar y Reemplazar (`Ctrl+H`).
    pub fn open_replace(&mut self, initial: Option<String>, origin_cursor: usize) {
        let already_has_query = !self.query.is_empty();
        self.open(initial, origin_cursor);
        self.replace_mode = true;
        // Si ya había una consulta previa y no se cambió, enfocar directamente el campo de reemplazo.
        if already_has_query && !self.query.is_empty() {
            self.focus_replace = true;
        }
    }

    /// Alterna el foco de escritura entre el campo Buscar y el campo Reemplazar (`Tab`).
    pub fn toggle_focus(&mut self) {
        if self.replace_mode {
            self.focus_replace = !self.focus_replace;
        }
    }

    /// Desactiva la captura de teclado y limpia los resaltados de coincidencias.
    pub fn close(&mut self) {
        self.active = false;
        self.replace_mode = false;
        self.focus_replace = false;
        self.matches.clear();
        self.current = 0;
    }

    /// Limpia también la consulta escrita y cierra la búsqueda.
    pub fn clear_and_close(&mut self) {
        self.query.clear();
        self.replace_text.clear();
        self.close();
    }
}
