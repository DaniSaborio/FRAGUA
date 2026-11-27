//! Historial de edición en memoria (`Undo` / `Redo`) para el buffer del editor.
//!
//! Mantiene dos pilas acotadas (`MAX_UNDO_HISTORY`) con la información mínima
//! necesaria para revertir o rehacer cada modificación sobre `ropey::Rope`.

const MAX_UNDO_HISTORY: usize = 512;

/// Registro atómico de una operación de texto (reemplazo de rango por texto nuevo).
#[derive(Debug, Clone)]
pub struct EditRecord {
    /// Posición de carácter donde inició la edición.
    pub pos: usize,
    /// Texto eliminado (vacío en inserciones puras).
    pub removed: String,
    /// Texto insertado (vacío en borrados puros).
    pub inserted: String,
    /// Posición del cursor antes de la edición.
    pub cursor_before: usize,
    /// Ancla de selección antes de la edición, si existía.
    pub anchor_before: Option<usize>,
    /// Posición del cursor después de la edición.
    pub cursor_after: usize,
}

/// Pila acotada de deshacer (`undo`) y rehacer (`redo`).
#[derive(Debug, Default)]
pub struct EditHistory {
    undo_stack: Vec<EditRecord>,
    redo_stack: Vec<EditRecord>,
}

impl EditHistory {
    /// Registra una nueva edición y limpia la rama de rehacer.
    pub fn push(&mut self, record: EditRecord) {
        self.redo_stack.clear();
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(record);
    }

    /// Extrae el último registro para deshacer.
    pub fn pop_undo(&mut self) -> Option<EditRecord> {
        self.undo_stack.pop()
    }

    /// Guarda un registro recién deshecho en la pila de rehacer.
    pub fn push_redo(&mut self, record: EditRecord) {
        self.redo_stack.push(record);
    }

    /// Extrae el último registro para rehacer.
    pub fn pop_redo(&mut self) -> Option<EditRecord> {
        self.redo_stack.pop()
    }

    /// Reintroduce un registro recién rehecho en la pila de deshacer.
    pub fn push_undo(&mut self, record: EditRecord) {
        self.undo_stack.push(record);
    }

    /// Vacía completamente ambas pilas (al abrir o crear un archivo).
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}
