//! Estado de búsqueda incremental dentro del archivo activo (`Ctrl+F`).
//!
//! Mantiene la consulta, la lista de coincidencias `(start_char, end_char)` en el `Rope`
//! y el índice de la coincidencia enfocada.

/// Estado de la barra superior de búsqueda de código (`Ctrl+F`).
#[derive(Debug, Default)]
pub struct SearchState {
    /// Indica si la barra de búsqueda está capturando el teclado.
    pub active: bool,
    /// Texto buscado actualmente (búsqueda insensible a mayúsculas/minúsculas).
    pub query: String,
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
        self.origin_cursor = origin_cursor;
        if let Some(q) = initial {
            if !q.is_empty() && !q.contains('\n') {
                self.query = q;
            }
        }
    }

    /// Desactiva la captura de teclado y limpia los resaltados de coincidencias.
    pub fn close(&mut self) {
        self.active = false;
        self.matches.clear();
        self.current = 0;
    }

    /// Limpia también la consulta escrita y cierra la búsqueda.
    pub fn clear_and_close(&mut self) {
        self.query.clear();
        self.close();
    }
}
