//! Explorador lateral en árbol de directorios y archivos del proyecto (`WorkspaceExplorer`).
//!
//! Construye de forma asíncrona una jerarquía real de carpetas y archivos respetando
//! `.gitignore` (ignorando `.git`, `node_modules` y `target`), sin escribir cachés en disco:
//! - Carpetas primero, luego archivos, ordenados alfabéticamente.
//! - Expansión y colapso interactivo por clic (`▾` / `▸`) con carga bajo demanda para
//!   directorios profundos.
//! - Conectores de árbol (`│ `, `├─`, `└─`) calculados en [`VisibleTreeRow`].

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use ignore::WalkBuilder;

/// Profundidad inicial escaneada en segundo plano al abrir un proyecto.
const INITIAL_SCAN_DEPTH: usize = 6;
/// Límite de nodos en el escaneo inicial para evitar latencia en monorepos masivos.
const INITIAL_SCAN_LIMIT: usize = 2500;

/// Nodo jerárquico del árbol del workspace (carpeta o archivo).
#[derive(Debug, Clone)]
pub struct TreeNode {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub expanded: bool,
    pub loaded: bool,
    pub children: Vec<TreeNode>,
}

/// Fila visible resultante de aplanar el árbol según el estado `expanded` de cada carpeta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleTreeRow {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub expanded: bool,
    pub depth: usize,
    pub is_last: bool,
    /// Para cada nivel ancestro `0..depth`, `true` si dicho ancestro tiene hermanos debajo.
    pub ancestor_continues: Vec<bool>,
}

/// Estado del explorador lateral de archivos en modo árbol.
pub struct WorkspaceExplorer {
    /// Directorio raíz del proyecto abierto actualmente.
    pub root: PathBuf,
    /// Nombre legible de la carpeta raíz para la cabecera del panel.
    pub root_name: String,
    /// Nodos de primer nivel bajo `root`.
    pub nodes: Vec<TreeNode>,
    /// Filas actualmente visibles (aplanadas respetando carpetas expandidas/colapsadas).
    pub rows: Vec<VisibleTreeRow>,
    /// Totales descubiertos en el árbol cargado.
    pub total_files: usize,
    pub total_dirs: usize,
    /// `true` mientras corre el escaneo inicial en segundo plano.
    pub scanning: bool,
    /// Primera fila visible (índice de scroll vertical).
    pub scroll: usize,
    /// Ruta pendiente de revelar en cuanto termine el escaneo inicial.
    pending_reveal: Option<PathBuf>,
    /// Canal de recepción del árbol escaneado en segundo plano.
    rx: Option<Receiver<Vec<TreeNode>>>,
}

impl WorkspaceExplorer {
    /// Crea un explorador en árbol para `root` y lanza el escaneo en un hilo nativo.
    ///
    /// El callback `wake` se invoca al terminar para notificar al event loop principal.
    pub fn new<F>(root: PathBuf, wake: F) -> Self
    where
        F: Fn() + Send + 'static,
    {
        let root_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| root.to_string_lossy().into_owned());

        let (tx, rx) = mpsc::channel();
        let root_bg = root.clone();

        thread::spawn(move || {
            let tree = scan_workspace_tree(&root_bg);
            let _ = tx.send(tree);
            wake();
        });

        Self {
            root,
            root_name,
            nodes: Vec::new(),
            rows: Vec::new(),
            total_files: 0,
            total_dirs: 0,
            scanning: true,
            scroll: 0,
            pending_reveal: None,
            rx: Some(rx),
        }
    }

    /// Revisa sin bloquear si el hilo de escaneo terminó. Devuelve `true` si hubo cambios.
    pub fn poll(&mut self) -> bool {
        if let Some(rx) = &self.rx {
            if let Ok(mut tree) = rx.try_recv() {
                apply_smart_initial_expansion(&mut tree);
                self.nodes = tree;
                self.rx = None;
                self.scanning = false;
                if let Some(path) = self.pending_reveal.take() {
                    expand_ancestors_in_nodes(&mut self.nodes, &self.root, &path);
                }
                self.rebuild_visible_rows();
                return true;
            }
        }
        false
    }

    /// Alterna expandir/colapsar si la fila `visible_idx` es una carpeta, o devuelve la ruta si es archivo.
    pub fn toggle_row(&mut self, visible_idx: usize) -> Option<PathBuf> {
        let row = self.rows.get(visible_idx)?.clone();
        if !row.is_dir {
            return Some(row.path);
        }

        if toggle_dir_by_path(&mut self.nodes, &row.path) {
            self.rebuild_visible_rows();
        }
        None
    }

    /// Expande las carpetas ancestro de `target` para hacerlo visible dentro del árbol.
    pub fn reveal_path(&mut self, target: &Path) -> bool {
        if self.scanning {
            self.pending_reveal = Some(target.to_path_buf());
            return false;
        }
        if !target.starts_with(&self.root) {
            return false;
        }
        let changed = expand_ancestors_in_nodes(&mut self.nodes, &self.root, target);
        if changed {
            self.rebuild_visible_rows();
        }
        changed
    }

    /// Indica si al menos una carpeta del árbol está actualmente expandida.
    pub fn any_expanded(&self) -> bool {
        nodes_any_expanded(&self.nodes)
    }

    /// Colapsa todas las carpetas si hay alguna abierta, o expande los primeros niveles si todas están cerradas.
    pub fn toggle_expand_collapse_all(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        if self.any_expanded() {
            set_all_expanded(&mut self.nodes, false, 0, usize::MAX);
        } else {
            set_all_expanded(&mut self.nodes, true, 0, 2);
        }
        self.rebuild_visible_rows();
    }

    /// Desplaza la vista del árbol `delta` filas (positivo hacia abajo, negativo hacia arriba).
    pub fn scroll_by(&mut self, delta: isize, visible_rows: usize) {
        let max_scroll = self.rows.len().saturating_sub(visible_rows);
        if delta < 0 {
            self.scroll = self.scroll.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll = (self.scroll + delta as usize).min(max_scroll);
        }
    }

    /// Recalcula `rows`, `total_files`, `total_dirs` y acota `scroll`.
    pub fn rebuild_visible_rows(&mut self) {
        self.rows.clear();
        self.total_files = 0;
        self.total_dirs = 0;
        count_totals(&self.nodes, &mut self.total_dirs, &mut self.total_files);
        let mut ancestors = Vec::new();
        flatten_nodes(&self.nodes, 0, &mut ancestors, &mut self.rows);
        if self.scroll >= self.rows.len() {
            self.scroll = self.rows.len().saturating_sub(1);
        }
    }
}

// ─── Escaneo y Construcción del Árbol ────────────────────────────────────────

fn scan_workspace_tree(root: &Path) -> Vec<TreeNode> {
    let mut children_map: HashMap<PathBuf, Vec<TreeNode>> = HashMap::new();
    let mut count = 0usize;

    let walker = WalkBuilder::new(root)
        .max_depth(Some(INITIAL_SCAN_DEPTH))
        .hidden(false)
        .git_ignore(true)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            name != ".git" && name != "node_modules" && name != "target"
        })
        .build();

    for dent in walker.flatten() {
        let depth = dent.depth();
        if depth == 0 {
            continue;
        }
        let Some(ft) = dent.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir();
        if !is_dir && !ft.is_file() {
            continue;
        }
        let abs = dent.into_path();
        let Some(parent) = abs.parent().map(Path::to_path_buf) else {
            continue;
        };
        let name = abs
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }

        children_map.entry(parent).or_default().push(TreeNode {
            name,
            path: abs,
            is_dir,
            expanded: false,
            loaded: !is_dir || depth < INITIAL_SCAN_DEPTH,
            children: Vec::new(),
        });

        count += 1;
        if count >= INITIAL_SCAN_LIMIT {
            break;
        }
    }

    build_subtree(root, &mut children_map)
}

fn build_subtree(parent: &Path, map: &mut HashMap<PathBuf, Vec<TreeNode>>) -> Vec<TreeNode> {
    let mut nodes = map.remove(parent).unwrap_or_default();
    for node in &mut nodes {
        if node.is_dir {
            node.children = build_subtree(&node.path, map);
        }
    }
    sort_tree_nodes(&mut nodes);
    nodes
}

/// Carga bajo demanda los hijos directos de una carpeta profunda que no se escaneó al inicio.
fn read_dir_children(dir: &Path) -> Vec<TreeNode> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" || name == "node_modules" || name == "target" {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir();
        if !is_dir && !ft.is_file() {
            continue;
        }
        out.push(TreeNode {
            name,
            path,
            is_dir,
            expanded: false,
            loaded: !is_dir,
            children: Vec::new(),
        });
    }
    sort_tree_nodes(&mut out);
    out
}

fn sort_tree_nodes(nodes: &mut [TreeNode]) {
    nodes.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name)),
    });
}

/// Expande inteligentemente las carpetas de primer nivel para que el árbol sea visible al abrir.
fn apply_smart_initial_expansion(nodes: &mut [TreeNode]) {
    let top_dirs = nodes.iter().filter(|n| n.is_dir).count();
    let estimated_after_lvl1: usize = nodes
        .iter()
        .map(|n| if n.is_dir { 1 + n.children.len() } else { 1 })
        .sum();

    if top_dirs <= 6 && estimated_after_lvl1 <= 45 {
        for node in nodes.iter_mut() {
            if node.is_dir && !node.children.is_empty() {
                node.expanded = true;
            }
        }
    } else {
        // En proyectos grandes, expandir automáticamente carpetas fuente típicas (`src`, `app`, `lib`).
        let mut expanded_any = false;
        for node in nodes.iter_mut() {
            if node.is_dir
                && matches!(
                    node.name.as_str(),
                    "src" | "app" | "lib" | "pkg" | "cmd" | "packages"
                )
            {
                node.expanded = true;
                expanded_any = true;
            }
        }
        if !expanded_any {
            if let Some(first_dir) = nodes.iter_mut().find(|n| n.is_dir && !n.children.is_empty()) {
                first_dir.expanded = true;
            }
        }
    }
}

fn toggle_dir_by_path(nodes: &mut [TreeNode], target: &Path) -> bool {
    for node in nodes.iter_mut() {
        if node.path == target && node.is_dir {
            if !node.loaded {
                node.children = read_dir_children(&node.path);
                node.loaded = true;
            }
            node.expanded = !node.expanded;
            return true;
        }
        if node.is_dir && target.starts_with(&node.path) {
            if toggle_dir_by_path(&mut node.children, target) {
                return true;
            }
        }
    }
    false
}

fn expand_ancestors_in_nodes(nodes: &mut [TreeNode], root: &Path, target: &Path) -> bool {
    if !target.starts_with(root) || target == root {
        return false;
    }
    let mut changed = false;
    for node in nodes.iter_mut() {
        if node.is_dir && target.starts_with(&node.path) && target != node.path {
            if !node.loaded {
                node.children = read_dir_children(&node.path);
                node.loaded = true;
                changed = true;
            }
            if !node.expanded {
                node.expanded = true;
                changed = true;
            }
            if expand_ancestors_in_nodes(&mut node.children, &node.path, target) {
                changed = true;
            }
            break;
        }
    }
    changed
}

fn nodes_any_expanded(nodes: &[TreeNode]) -> bool {
    for node in nodes {
        if node.is_dir && (node.expanded || nodes_any_expanded(&node.children)) {
            return true;
        }
    }
    false
}

fn set_all_expanded(nodes: &mut [TreeNode], expanded: bool, depth: usize, max_depth: usize) {
    for node in nodes.iter_mut() {
        if node.is_dir {
            if expanded {
                if depth < max_depth {
                    if !node.loaded {
                        node.children = read_dir_children(&node.path);
                        node.loaded = true;
                    }
                    node.expanded = !node.children.is_empty();
                    set_all_expanded(&mut node.children, true, depth + 1, max_depth);
                }
            } else {
                node.expanded = false;
                set_all_expanded(&mut node.children, false, depth + 1, max_depth);
            }
        }
    }
}

fn count_totals(nodes: &[TreeNode], dirs: &mut usize, files: &mut usize) {
    for node in nodes {
        if node.is_dir {
            *dirs += 1;
            count_totals(&node.children, dirs, files);
        } else {
            *files += 1;
        }
    }
}

fn flatten_nodes(
    nodes: &[TreeNode],
    depth: usize,
    ancestors: &mut Vec<bool>,
    out: &mut Vec<VisibleTreeRow>,
) {
    let total = nodes.len();
    for (idx, node) in nodes.iter().enumerate() {
        let is_last = idx + 1 == total;
        out.push(VisibleTreeRow {
            name: node.name.clone(),
            path: node.path.clone(),
            is_dir: node.is_dir,
            expanded: node.expanded,
            depth,
            is_last,
            ancestor_continues: ancestors.clone(),
        });

        if node.is_dir && node.expanded && !node.children.is_empty() {
            ancestors.push(!is_last);
            flatten_nodes(&node.children, depth + 1, ancestors, out);
            ancestors.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_explorer() -> WorkspaceExplorer {
        let root = PathBuf::from("/tmp/proyecto");
        let mut nodes = vec![
            TreeNode {
                name: "Cargo.toml".into(),
                path: root.join("Cargo.toml"),
                is_dir: false,
                expanded: false,
                loaded: true,
                children: vec![],
            },
            TreeNode {
                name: "src".into(),
                path: root.join("src"),
                is_dir: true,
                expanded: true,
                loaded: true,
                children: vec![
                    TreeNode {
                        name: "app".into(),
                        path: root.join("src/app"),
                        is_dir: true,
                        expanded: false,
                        loaded: true,
                        children: vec![TreeNode {
                            name: "mod.rs".into(),
                            path: root.join("src/app/mod.rs"),
                            is_dir: false,
                            expanded: false,
                            loaded: true,
                            children: vec![],
                        }],
                    },
                    TreeNode {
                        name: "main.rs".into(),
                        path: root.join("src/main.rs"),
                        is_dir: false,
                        expanded: false,
                        loaded: true,
                        children: vec![],
                    },
                ],
            },
        ];
        sort_tree_nodes(&mut nodes);

        let mut explorer = WorkspaceExplorer {
            root,
            root_name: "proyecto".into(),
            nodes,
            rows: Vec::new(),
            total_files: 0,
            total_dirs: 0,
            scanning: false,
            scroll: 0,
            pending_reveal: None,
            rx: None,
        };
        explorer.rebuild_visible_rows();
        explorer
    }

    #[test]
    fn sorts_directories_before_files_and_builds_tree_connectors() {
        let explorer = sample_explorer();
        // Orden esperado: src/ (depth 0), app/ (depth 1, collapsed), main.rs (depth 1), Cargo.toml (depth 0)
        assert_eq!(explorer.rows.len(), 4);
        assert_eq!(explorer.rows[0].name, "src");
        assert!(explorer.rows[0].is_dir);
        assert_eq!(explorer.rows[0].depth, 0);
        assert!(!explorer.rows[0].is_last);

        assert_eq!(explorer.rows[1].name, "app");
        assert_eq!(explorer.rows[1].depth, 1);
        assert_eq!(explorer.rows[1].ancestor_continues, vec![true]);
        assert!(!explorer.rows[1].is_last);

        assert_eq!(explorer.rows[2].name, "main.rs");
        assert_eq!(explorer.rows[2].depth, 1);
        assert!(explorer.rows[2].is_last);

        assert_eq!(explorer.rows[3].name, "Cargo.toml");
        assert_eq!(explorer.rows[3].depth, 0);
        assert!(explorer.rows[3].is_last);
    }

    #[test]
    fn toggle_row_expands_and_collapses_directories_and_opens_files() {
        let mut explorer = sample_explorer();
        // Fila 1 es `src/app` (colapsada): clic debe expandirla y devolver None
        assert_eq!(explorer.toggle_row(1), None);
        assert_eq!(explorer.rows.len(), 5);
        assert_eq!(explorer.rows[2].name, "mod.rs");
        assert_eq!(explorer.rows[2].depth, 2);

        // Clic en `mod.rs` devuelve su ruta
        assert_eq!(
            explorer.toggle_row(2),
            Some(PathBuf::from("/tmp/proyecto/src/app/mod.rs"))
        );

        // Colapsar todo oculta hijos y deja solo nivel 0
        explorer.toggle_expand_collapse_all();
        assert_eq!(explorer.rows.len(), 2);
        assert!(!explorer.any_expanded());
    }

    #[test]
    fn reveal_path_expands_all_parent_directories() {
        let mut explorer = sample_explorer();
        explorer.toggle_expand_collapse_all();
        assert_eq!(explorer.rows.len(), 2);

        let target = PathBuf::from("/tmp/proyecto/src/app/mod.rs");
        assert!(explorer.reveal_path(&target));
        assert!(explorer.rows.iter().any(|r| r.path == target));
    }
}
