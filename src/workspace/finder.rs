//! Buscador fuzzy efímero de archivos (`Ctrl+P`).
//!
//! Se construye bajo demanda cuando el usuario pulsa `Ctrl+P`, escanea el proyecto
//! en lotes desde un hilo nativo usando `ignore::WalkBuilder`, filtra las rutas con
//! `nucleo-matcher` y libera toda su memoria al cerrarse (`Drop` cancela el hilo).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use ignore::WalkBuilder;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::workspace::FileEntry;

/// Estado del modal de apertura rápida de archivos (`Ctrl+P`).
pub struct FuzzyFinder {
    pub query: String,
    pub selected: usize,
    pub scanning: bool,
    entries: Vec<FileEntry>,
    /// Pares `(indice_en_entries, puntuacion_nucleo)` ordenados por relevancia.
    filtered: Vec<(usize, u32)>,
    matcher: Matcher,
    rx: Option<Receiver<Vec<FileEntry>>>,
    cancel: Arc<AtomicBool>,
}

impl FuzzyFinder {
    /// Abre el buscador fuzzy sobre `root` y comienza el escaneo asíncrono en segundo plano.
    pub fn open<F>(root: PathBuf, wake: F) -> Self
    where
        F: Fn() + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();

        thread::spawn(move || {
            let mut batch = Vec::with_capacity(128);
            let walker = WalkBuilder::new(&root)
                .hidden(false)
                .git_ignore(true)
                .git_global(true)
                .git_exclude(true)
                .filter_entry(|entry| {
                    let name = entry.file_name().to_string_lossy();
                    name != ".git" && name != "node_modules" && name != "target"
                })
                .build();

            for result in walker {
                if cancel_bg.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(dent) = result else { continue };
                if !dent.file_type().is_some_and(|ft| ft.is_file()) {
                    continue;
                }
                let abs = dent.into_path();
                let display = abs
                    .strip_prefix(&root)
                    .unwrap_or(&abs)
                    .to_string_lossy()
                    .into_owned();
                batch.push(FileEntry { display, path: abs });

                if batch.len() >= 128 {
                    let send_batch = std::mem::take(&mut batch);
                    if tx.send(send_batch).is_err() {
                        return;
                    }
                    wake();
                }
            }

            if !batch.is_empty() {
                let _ = tx.send(batch);
            }
            wake();
        });

        Self {
            query: String::new(),
            selected: 0,
            scanning: true,
            entries: Vec::new(),
            filtered: Vec::new(),
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            rx: Some(rx),
            cancel,
        }
    }

    /// Drena resultados pendientes del hilo de escaneo sin bloquear.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut disconnected = false;

        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(mut batch) => {
                        self.entries.append(&mut batch);
                        changed = true;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }

        if disconnected {
            self.rx = None;
            if self.scanning {
                self.scanning = false;
                changed = true;
            }
        }

        if changed {
            self.refilter();
        }
        changed
    }

    /// Añade un carácter a la consulta y recalcula el ranking fuzzy.
    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.refilter();
    }

    /// Borra el último carácter de la consulta y recalcula el ranking fuzzy.
    pub fn pop_char(&mut self) {
        if self.query.pop().is_some() {
            self.selected = 0;
            self.refilter();
        }
    }

    /// Mueve la selección una fila hacia arriba.
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// Mueve la selección una fila hacia abajo.
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.filtered.len() {
            self.selected += 1;
        }
    }

    /// Devuelve la ruta absoluta del elemento actualmente seleccionado.
    pub fn selected_path(&self) -> Option<PathBuf> {
        self.filtered
            .get(self.selected)
            .and_then(|&(idx, _)| self.entries.get(idx))
            .map(|e| e.path.clone())
    }

    /// Número total de archivos descubiertos hasta el momento.
    pub fn total_entries(&self) -> usize {
        self.entries.len()
    }

    /// Devuelve el subconjunto visible de coincidencias ajustado a `max_items`.
    pub fn visible_matches(&self, max_items: usize) -> Vec<&FileEntry> {
        let start = if self.selected >= max_items {
            self.selected + 1 - max_items
        } else {
            0
        };
        self.filtered
            .iter()
            .skip(start)
            .take(max_items)
            .filter_map(|&(idx, _)| self.entries.get(idx))
            .collect()
    }

    /// Índice visual (`0..max_items`) de la fila seleccionada dentro de la ventana visible.
    pub fn visible_selected_offset(&self, max_items: usize) -> usize {
        if self.selected >= max_items {
            max_items.saturating_sub(1)
        } else {
            self.selected
        }
    }

    /// Cantidad de archivos que coinciden con la consulta actual.
    pub fn match_count(&self) -> usize {
        self.filtered.len()
    }

    /// Recalcula `filtered` evaluando `query` sobre todas las entradas descubiertas.
    fn refilter(&mut self) {
        self.filtered.clear();
        if self.query.is_empty() {
            for idx in 0..self.entries.len() {
                self.filtered.push((idx, 0));
            }
        } else {
            let pattern = Pattern::parse(&self.query, CaseMatching::Smart, Normalization::Smart);
            let mut buf = Vec::new();
            for (idx, entry) in self.entries.iter().enumerate() {
                buf.clear();
                let haystack = Utf32Str::new(&entry.display, &mut buf);
                if let Some(score) = pattern.score(haystack, &mut self.matcher) {
                    self.filtered.push((idx, score));
                }
            }
            self.filtered
                .sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        }

        if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len().saturating_sub(1);
        }
    }
}

impl Drop for FuzzyFinder {
    fn drop(&mut self) {
        // Detener el hilo de escaneo tan pronto como se cierre el modal.
        self.cancel.store(true, Ordering::Relaxed);
    }
}
