//! Buscador global de texto en el proyecto (`Ctrl+Shift+F`).
//!
//! Escanea los archivos del workspace en segundo plano respetando `.gitignore`
//! (`ignore::WalkBuilder`), omitiendo binarios y archivos grandes, sin escribir
//! ninguna caché en disco. Cancelación inmediata al cambiar la consulta o cerrar el modal.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use ignore::WalkBuilder;

const MAX_GLOBAL_MATCHES: usize = 400;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Coincidencia individual encontrada en un archivo del workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalSearchMatch {
    pub path: PathBuf,
    pub display_path: String,
    /// Línea 0-based en el archivo.
    pub line: usize,
    /// Columna 0-based en caracteres dentro de la línea.
    pub col: usize,
    /// Extracto recortado de la línea para mostrar en el modal.
    pub preview: String,
}

/// Estado efímero del modal de búsqueda global en proyecto (`Ctrl+Shift+F`).
pub struct GlobalSearch {
    pub root: PathBuf,
    pub query: String,
    pub matches: Vec<GlobalSearchMatch>,
    pub selected: usize,
    pub scanning: bool,
    pub truncated: bool,
    rx: Option<Receiver<Vec<GlobalSearchMatch>>>,
    cancel: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl GlobalSearch {
    /// Abre el buscador global sobre `root`, lanzando búsqueda si `initial_query` no está vacío.
    pub fn open<F>(root: PathBuf, initial_query: Option<String>, wake: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut gs = Self {
            root,
            query: String::new(),
            matches: Vec::new(),
            selected: 0,
            scanning: false,
            truncated: false,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            wake: Arc::new(wake),
        };
        if let Some(q) = initial_query {
            let clean: String = q.chars().filter(|c| !c.is_control()).collect();
            if !clean.is_empty() {
                gs.query = clean;
                gs.restart_search();
            }
        }
        gs
    }

    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.restart_search();
    }

    pub fn push_str(&mut self, s: &str) {
        let mut added = false;
        for ch in s.chars() {
            if !ch.is_control() {
                self.query.push(ch);
                added = true;
            }
        }
        if added {
            self.restart_search();
        }
    }

    pub fn pop_char(&mut self) {
        if self.query.pop().is_some() {
            self.restart_search();
        }
    }

    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn move_down(&mut self) {
        if self.selected + 1 < self.matches.len() {
            self.selected += 1;
        }
    }

    pub fn selected_match(&self) -> Option<&GlobalSearchMatch> {
        self.matches.get(self.selected)
    }

    pub fn visible_matches(&self, max_items: usize) -> &[GlobalSearchMatch] {
        let max_items = max_items.max(1);
        let start = if self.selected >= max_items {
            self.selected + 1 - max_items
        } else {
            0
        };
        let end = (start + max_items).min(self.matches.len());
        &self.matches[start..end]
    }

    pub fn visible_selected_offset(&self, max_items: usize) -> usize {
        let max_items = max_items.max(1);
        if self.selected >= max_items {
            max_items - 1
        } else {
            self.selected
        }
    }

    pub fn distinct_file_count(&self) -> usize {
        let set: HashSet<&Path> = self.matches.iter().map(|m| m.path.as_path()).collect();
        set.len()
    }

    /// Drena resultados pendientes del hilo de búsqueda sin bloquear.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut disconnected = false;

        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(mut batch) => {
                        let remaining = MAX_GLOBAL_MATCHES.saturating_sub(self.matches.len());
                        if batch.len() > remaining {
                            batch.truncate(remaining);
                            self.truncated = true;
                        }
                        self.matches.append(&mut batch);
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

        if self.selected >= self.matches.len() {
            self.selected = self.matches.len().saturating_sub(1);
        }
        changed
    }

    fn restart_search(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.matches.clear();
        self.selected = 0;
        self.truncated = false;
        self.rx = None;

        let needle = self.query.trim().to_lowercase();
        if needle.is_empty() {
            self.scanning = false;
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.scanning = true;

        let root = self.root.clone();
        let wake = Arc::clone(&self.wake);

        thread::spawn(move || {
            let mut total_found = 0usize;
            let mut batch: Vec<GlobalSearchMatch> = Vec::with_capacity(32);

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

            for dent in walker.flatten() {
                if cancel.load(Ordering::Relaxed) || total_found >= MAX_GLOBAL_MATCHES {
                    break;
                }
                if !dent.file_type().is_some_and(|ft| ft.is_file()) {
                    continue;
                }
                let path = dent.into_path();
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if meta.len() == 0 || meta.len() > MAX_FILE_BYTES {
                    continue;
                }
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                if bytes.iter().take(512).any(|&b| b == 0) {
                    continue;
                }
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    continue;
                };

                let display_path = path
                    .strip_prefix(&root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();

                for (line_idx, raw_line) in text.lines().enumerate() {
                    if total_found >= MAX_GLOBAL_MATCHES || cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let lower = raw_line.to_lowercase();
                    if let Some(byte_pos) = lower.find(&needle) {
                        let col = lower[..byte_pos].chars().count();
                        let trimmed = raw_line.trim();
                        let preview: String = trimmed.chars().take(120).collect();
                        batch.push(GlobalSearchMatch {
                            path: path.clone(),
                            display_path: display_path.clone(),
                            line: line_idx,
                            col,
                            preview,
                        });
                        total_found += 1;

                        if batch.len() >= 24 {
                            let send_batch = std::mem::take(&mut batch);
                            if tx.send(send_batch).is_err() {
                                return;
                            }
                            wake();
                        }
                    }
                }
            }

            if !batch.is_empty() {
                let _ = tx.send(batch);
            }
            wake();
        });
    }
}

impl Drop for GlobalSearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn finds_matches_across_workspace_files_and_skips_binaries() {
        let dir = std::env::temp_dir().join(format!(
            "fragua_global_search_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/a.rs"), "fn alpha() {\n    let target_sym = 1;\n}\n").unwrap();
        fs::write(dir.join("src/b.rs"), "// TARGET_SYM en comentario\n").unwrap();
        fs::write(dir.join("src/bin.dat"), b"\x00\x01target_sym\x00").unwrap();

        let mut gs = GlobalSearch::open(dir.clone(), Some("target_sym".into()), || {});
        let deadline = Instant::now() + Duration::from_secs(3);
        while gs.scanning && Instant::now() < deadline {
            gs.poll();
            thread::sleep(Duration::from_millis(15));
        }
        gs.poll();

        assert_eq!(gs.matches.len(), 2);
        assert_eq!(gs.distinct_file_count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
