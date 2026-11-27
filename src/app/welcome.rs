//! Estado y lógica de la pantalla de bienvenida (`welcome`).
//!
//! Permite al usuario iniciar rápidamente abriendo un proyecto o archivo:
//! - Escanea en segundo plano carpetas de proyectos cercanas (`cwd`, hermanos de `cwd`,
//!   `~/Projects`, `~/Proyectos`, `~/dev`, `~/code`, `~/workspace`, `~/src`).
//! - Soporta abrir una ruta manual (con expansión de `~` y pegado desde portapapeles).
//! - Lanza selectores nativos de carpeta/archivo (`zenity` / `kdialog`) en un hilo aparte
//!   para nunca bloquear la interfaz GPU.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;

/// Tipo de proyecto inferido por archivos marcadores en la raíz de la carpeta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectKind {
    Rust,
    Node,
    Php,
    Python,
    Go,
    Cpp,
    Git,
    Folder,
}

impl ProjectKind {
    /// Etiqueta corta para el badge visual del proyecto.
    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "RUST",
            Self::Node => "NODE",
            Self::Php => "PHP",
            Self::Python => "PYTHON",
            Self::Go => "GO",
            Self::Cpp => "C/C++",
            Self::Git => "GIT",
            Self::Folder => "CARPETA",
        }
    }

    /// Prioridad de ordenamiento (los proyectos de código aparecen antes que carpetas genéricas).
    fn sort_rank(self) -> u8 {
        match self {
            Self::Rust | Self::Node | Self::Php | Self::Python | Self::Go | Self::Cpp => 0,
            Self::Git => 1,
            Self::Folder => 2,
        }
    }
}

/// Entrada de proyecto o directorio listada en la pantalla de bienvenida.
#[derive(Debug, Clone)]
pub struct ProjectEntry {
    pub name: String,
    pub display_path: String,
    pub path: PathBuf,
    pub kind: ProjectKind,
    pub is_cwd: bool,
}

/// Elemento enfocado dentro de la pantalla de bienvenida.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeFocus {
    /// Navegación con flechas `↑`/`↓` y `Enter` sobre la lista de proyectos.
    ProjectList,
    /// Escritura directa de una ruta de carpeta o archivo.
    PathInput,
}

/// Estado interactivo de la pantalla de bienvenida.
pub struct WelcomeState {
    pub cwd: PathBuf,
    pub path_input: String,
    pub focus: WelcomeFocus,
    pub projects: Vec<ProjectEntry>,
    pub selected: usize,
    pub scroll: usize,
    pub scanning: bool,
    pub status_message: Option<String>,
    pub dialog_pending: bool,
    rx: Option<Receiver<Vec<ProjectEntry>>>,
}

impl WelcomeState {
    /// Crea el estado inicial y lanza el escaneo asíncrono de proyectos locales.
    pub fn new<F>(cwd: PathBuf, wake: F) -> Self
    where
        F: Fn() + Send + 'static,
    {
        let mut state = Self {
            cwd: cwd.clone(),
            path_input: String::new(),
            focus: WelcomeFocus::ProjectList,
            projects: Vec::new(),
            selected: 0,
            scroll: 0,
            scanning: true,
            status_message: None,
            dialog_pending: false,
            rx: None,
        };
        state.start_discovery(cwd, wake);
        state
    }

    /// Relanza el escaneo de proyectos locales en un hilo secundario.
    pub fn start_discovery<F>(&mut self, cwd: PathBuf, wake: F)
    where
        F: Fn() + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        self.cwd = cwd.clone();
        self.scanning = true;
        self.rx = Some(rx);

        thread::spawn(move || {
            let discovered = discover_projects(&cwd);
            let _ = tx.send(discovered);
            wake();
        });
    }

    /// Comprueba sin bloquear si el escaneo de proyectos finalizó.
    pub fn poll(&mut self) -> bool {
        if let Some(rx) = &self.rx {
            if let Ok(items) = rx.try_recv() {
                self.projects = items;
                self.scanning = false;
                self.rx = None;
                self.selected = self.selected.min(self.projects.len().saturating_sub(1));
                self.scroll = self.scroll.min(self.projects.len().saturating_sub(1));
                return true;
            }
        }
        false
    }

    /// Mueve la selección hacia arriba en la lista de proyectos.
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
            if self.selected < self.scroll {
                self.scroll = self.selected;
            }
        }
    }

    /// Mueve la selección hacia abajo y mantiene visible la fila elegida.
    pub fn move_down(&mut self, visible_rows: usize) {
        if self.selected + 1 < self.projects.len() {
            self.selected += 1;
            let visible = visible_rows.max(1);
            if self.selected >= self.scroll + visible {
                self.scroll = self.selected + 1 - visible;
            }
        }
    }

    /// Desplaza la lista de proyectos con la rueda del ratón.
    pub fn scroll_by(&mut self, delta: isize, visible_rows: usize) {
        let max_scroll = self.projects.len().saturating_sub(visible_rows.max(1));
        if delta < 0 {
            self.scroll = self.scroll.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll = (self.scroll + delta as usize).min(max_scroll);
        }
    }

    /// Devuelve la ruta del proyecto actualmente seleccionado.
    pub fn selected_project_path(&self) -> Option<PathBuf> {
        self.projects.get(self.selected).map(|p| p.path.clone())
    }

    /// Resuelve la ruta escrita en `path_input` (expandiendo `~` y rutas relativas a `cwd`).
    pub fn resolve_typed_path(&self) -> Result<PathBuf, String> {
        let raw = self.path_input.trim().trim_matches('"').trim_matches('\'');
        if raw.is_empty() {
            return Err("Escribe una ruta de carpeta o archivo para abrir.".into());
        }
        let expanded = expand_user_path(raw, &self.cwd);
        if expanded.exists() {
            Ok(fs::canonicalize(&expanded).unwrap_or(expanded))
        } else if expanded.parent().is_some_and(Path::exists) && !raw.ends_with('/') {
            // Permitir abrir/crear un archivo nuevo dentro de una carpeta existente.
            Ok(expanded)
        } else {
            Err(format!("No se encontró la ruta: {}", shorten_home(&expanded)))
        }
    }

    /// Lanza el selector gráfico del sistema (`zenity` o `kdialog`) en un hilo de fondo.
    ///
    /// Devuelve `true` si se pudo iniciar el hilo de diálogo, o `false` si ya había uno abierto.
    pub fn spawn_native_dialog<F>(&mut self, pick_directory: bool, on_done: F) -> bool
    where
        F: FnOnce(Option<PathBuf>) + Send + 'static,
    {
        if self.dialog_pending {
            return false;
        }
        self.dialog_pending = true;
        self.status_message = Some(if pick_directory {
            "Abriendo selector de carpetas...".into()
        } else {
            "Abriendo selector de archivos...".into()
        });

        let start_dir = self.cwd.clone();
        thread::spawn(move || {
            let result = run_native_dialog(&start_dir, pick_directory);
            on_done(result);
        });
        true
    }
}

/// Detecta el tipo de proyecto buscando archivos de manifiesto conocidos en `dir`.
pub fn detect_project_kind(dir: &Path) -> ProjectKind {
    if dir.join("Cargo.toml").exists() {
        ProjectKind::Rust
    } else if dir.join("package.json").exists() {
        ProjectKind::Node
    } else if dir.join("composer.json").exists() {
        ProjectKind::Php
    } else if dir.join("pyproject.toml").exists()
        || dir.join("requirements.txt").exists()
        || dir.join("setup.py").exists()
    {
        ProjectKind::Python
    } else if dir.join("go.mod").exists() {
        ProjectKind::Go
    } else if dir.join("CMakeLists.txt").exists() || dir.join("Makefile").exists() {
        ProjectKind::Cpp
    } else if dir.join(".git").exists() {
        ProjectKind::Git
    } else {
        ProjectKind::Folder
    }
}

/// Expande prefijos `~` y resuelve rutas relativas respecto a `cwd`.
pub fn expand_user_path(raw: &str, cwd: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }

    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        p
    } else {
        cwd.join(p)
    }
}

/// Acorta el prefijo `$HOME` a `~` para una presentación más limpia en la UI.
pub fn shorten_home(path: &Path) -> String {
    if let Ok(home) = env::var("HOME") {
        let home_path = Path::new(&home);
        if let Ok(rel) = path.strip_prefix(home_path) {
            if rel.as_os_str().is_empty() {
                return "~".into();
            }
            return format!("~/{}", rel.to_string_lossy());
        }
    }
    path.to_string_lossy().into_owned()
}

/// Descubre proyectos locales en `cwd`, carpetas hermanas y directorios habituales de desarrollo.
fn discover_projects(cwd: &Path) -> Vec<ProjectEntry> {
    let cwd_canon = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut entries: Vec<ProjectEntry> = Vec::new();

    let push_dir =
        |entries: &mut Vec<ProjectEntry>, seen: &mut HashSet<PathBuf>, path: PathBuf, is_cwd: bool| {
            if !path.is_dir() {
                return;
            }
            let canon = fs::canonicalize(&path).unwrap_or(path);
            if !seen.insert(canon.clone()) {
                return;
            }
            let name = canon
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| canon.to_string_lossy().into_owned());
            let display_path = shorten_home(&canon);
            let kind = detect_project_kind(&canon);
            entries.push(ProjectEntry {
                name,
                display_path,
                path: canon,
                kind,
                is_cwd,
            });
        };

    // 1. Directorio actual siempre primero.
    push_dir(&mut entries, &mut seen, cwd_canon.clone(), true);

    // 2. Directorios hermanos del directorio actual (muy útil al lanzar desde ~/Projects/App).
    let mut scan_roots: Vec<PathBuf> = Vec::new();
    if let Some(parent) = cwd_canon.parent() {
        scan_roots.push(parent.to_path_buf());
    }

    // 3. Carpetas comunes de proyectos dentro de $HOME.
    if let Ok(home) = env::var("HOME") {
        let home_dir = PathBuf::from(home);
        for sub in [
            "Projects",
            "Proyectos",
            "projects",
            "dev",
            "Dev",
            "code",
            "Code",
            "workspace",
            "src",
            "Documents",
        ] {
            let candidate = home_dir.join(sub);
            if candidate.is_dir() {
                scan_roots.push(candidate);
            }
        }
    }

    for root in scan_roots {
        let Ok(read_dir) = fs::read_dir(&root) else {
            continue;
        };
        for item in read_dir.flatten() {
            let path = item.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            push_dir(&mut entries, &mut seen, path, false);
            if entries.len() >= 80 {
                break;
            }
        }
        if entries.len() >= 80 {
            break;
        }
    }

    // Ordenar: primero `cwd`, luego proyectos detectados (Rust/Node/Python/Go/C++/Git), luego alfabético.
    entries.sort_by(|a, b| {
        b.is_cwd
            .cmp(&a.is_cwd)
            .then_with(|| a.kind.sort_rank().cmp(&b.kind.sort_rank()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    entries
}

/// Intenta abrir un diálogo nativo de Linux (`zenity` o `kdialog`) para elegir carpeta o archivo.
fn run_native_dialog(start_dir: &Path, pick_directory: bool) -> Option<PathBuf> {
    let start_arg = format!("{}/", start_dir.to_string_lossy());

    // 1. Intentar con `zenity` (GNOME / GTK)
    let mut zenity = Command::new("zenity");
    zenity.arg("--file-selection");
    if pick_directory {
        zenity
            .arg("--directory")
            .arg("--title=Abrir proyecto o carpeta");
    } else {
        zenity.arg("--title=Abrir archivo");
    }
    zenity.arg(format!("--filename={start_arg}"));

    if let Ok(output) = zenity.output() {
        if output.status.success() {
            let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !chosen.is_empty() {
                return Some(PathBuf::from(chosen));
            }
        }
        return None;
    }

    // 2. Fallback a `kdialog` (KDE Plasma)
    let mut kdialog = Command::new("kdialog");
    if pick_directory {
        kdialog.arg("--getexistingdirectory").arg(&start_arg);
    } else {
        kdialog.arg("--getopenfilename").arg(&start_arg);
    }

    if let Ok(output) = kdialog.output() {
        if output.status.success() {
            let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !chosen.is_empty() {
                return Some(PathBuf::from(chosen));
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_relative_and_home_paths() {
        let cwd = Path::new("/tmp/workspace");
        assert_eq!(
            expand_user_path("src/main.rs", cwd),
            PathBuf::from("/tmp/workspace/src/main.rs")
        );
        assert_eq!(
            expand_user_path("/etc/hosts", cwd),
            PathBuf::from("/etc/hosts")
        );
    }

    #[test]
    fn detects_rust_project_in_repo_root() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(detect_project_kind(&manifest_dir), ProjectKind::Rust);
    }
}
