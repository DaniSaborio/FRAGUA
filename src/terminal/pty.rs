
//! Subsistema POSIX PTY nativo para Linux (`pty`).
//!
//! Crea un pseudo-terminal real mediante `posix_openpt` + `grantpt` + `unlockpt` + `ptsname_r`,
//! lanza el shell interactivo del usuario en el directorio del proyecto y levanta un hilo
//! lector no bloqueante que despierta al event loop cada vez que llegan bytes.

use std::env;
use std::ffi::CStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;

/// Proceso de shell activo conectado a un pseudo-terminal POSIX.
pub struct PtyProcess {
    master_writer: File,
    master_fd: RawFd,
    child: Child,
    pub rx: Receiver<Vec<u8>>,
}

impl PtyProcess {
    /// Escribe bytes (teclas, texto pegado o comandos) al lado maestro del PTY.
    pub fn write_all(&mut self, bytes: &[u8]) {
        let _ = self.master_writer.write_all(bytes);
        let _ = self.master_writer.flush();
    }

    /// Notifica al kernel y al shell el nuevo tamaño en columnas y filas (`TIOCSWINSZ`).
    pub fn set_winsize(&self, cols: u16, rows: u16) {
        set_pty_winsize(self.master_fd, cols, rows);
    }
}

impl Drop for PtyProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Resuelve un nombre de shell (`"fish"`, `"bash"`) o ruta absoluta (`"/usr/bin/fish"`).
pub fn resolve_shell_candidate(spec: &str) -> Option<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }

    let direct = Path::new(trimmed);
    if trimmed.contains('/') {
        return is_executable_file(direct).then(|| trimmed.to_string());
    }

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(trimmed);
            if is_executable_file(&candidate) {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }

    for dir in ["/usr/bin", "/usr/local/bin", "/bin", "/opt/homebrew/bin"] {
        let candidate = Path::new(dir).join(trimmed);
        if is_executable_file(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }

    None
}

/// Detecta el shell principal a lanzar en la terminal PTY integrada.
///
/// Prioridad:
/// 1. Override explícito (`--shell <shell>`).
/// 2. Variable de entorno `FRAGUA_SHELL`.
/// 3. `fish` si está instalado en el sistema (shell principal preferido).
/// 4. Variable de entorno `$SHELL`.
/// 5. Fallbacks estándar de Linux (`zsh`, `bash`, `sh`).
pub fn detect_shell(preferred: Option<&str>) -> String {
    if let Some(spec) = preferred
        && let Some(resolved) = resolve_shell_candidate(spec)
    {
        return resolved;
    }

    if let Ok(sh) = env::var("FRAGUA_SHELL")
        && let Some(resolved) = resolve_shell_candidate(&sh)
    {
        return resolved;
    }

    if let Some(fish) = resolve_shell_candidate("fish") {
        return fish;
    }

    if let Ok(sh) = env::var("SHELL")
        && let Some(resolved) = resolve_shell_candidate(&sh)
    {
        return resolved;
    }

    for candidate in [
        "/usr/bin/zsh",
        "/bin/zsh",
        "/usr/bin/bash",
        "/bin/bash",
        "/bin/sh",
    ] {
        if is_executable_file(Path::new(candidate)) {
            return candidate.to_string();
        }
    }

    "/bin/sh".to_string()
}

/// Devuelve la lista deduplicada de shells instalados disponibles para alternar desde la UI.
pub fn detect_available_shells(active: &str) -> Vec<String> {
    let mut shells: Vec<String> = Vec::new();
    let mut seen_names: Vec<String> = Vec::new();

    let mut push_unique = |path_str: String| {
        let canonical = std::fs::canonicalize(&path_str).unwrap_or_else(|_| PathBuf::from(&path_str));
        let name = Path::new(&path_str)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&path_str)
            .to_ascii_lowercase();
        if shells
            .iter()
            .any(|existing| std::fs::canonicalize(existing).unwrap_or_else(|_| PathBuf::from(existing)) == canonical)
            || seen_names.contains(&name)
        {
            return;
        }
        seen_names.push(name);
        shells.push(path_str);
    };

    if is_executable_file(Path::new(active)) {
        push_unique(active.to_string());
    }
    if let Some(fish) = resolve_shell_candidate("fish") {
        push_unique(fish);
    }
    if let Ok(sh) = env::var("SHELL")
        && let Some(resolved) = resolve_shell_candidate(&sh)
    {
        push_unique(resolved);
    }
    for name in ["zsh", "bash", "sh"] {
        if let Some(resolved) = resolve_shell_candidate(name) {
            push_unique(resolved);
        }
    }

    if shells.is_empty() {
        shells.push("/bin/sh".to_string());
    }
    shells
}

/// Actualiza las dimensiones de un descriptor PTY mediante `ioctl(TIOCSWINSZ)`.
fn set_pty_winsize(fd: RawFd, cols: u16, rows: u16) {
    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe {
        libc::ioctl(fd, libc::TIOCSWINSZ, &ws);
    }
}

/// Abre un PTY POSIX, lanza `shell_path` en `cwd` y arranca el hilo lector asíncrono.
pub fn spawn_pty(
    shell_path: &str,
    cwd: &Path,
    cols: usize,
    rows: usize,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<PtyProcess> {
    unsafe {
        let master_fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if master_fd < 0 {
            return Err(std::io::Error::last_os_error());
        }

        if libc::grantpt(master_fd) != 0 || libc::unlockpt(master_fd) != 0 {
            let err = std::io::Error::last_os_error();
            libc::close(master_fd);
            return Err(err);
        }

        let mut name_buf = [0 as libc::c_char; 128];
        if libc::ptsname_r(master_fd, name_buf.as_mut_ptr(), name_buf.len()) != 0 {
            let err = std::io::Error::last_os_error();
            libc::close(master_fd);
            return Err(err);
        }
        let slave_name = CStr::from_ptr(name_buf.as_ptr());

        let slave_fd = libc::open(slave_name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
        if slave_fd < 0 {
            let err = std::io::Error::last_os_error();
            libc::close(master_fd);
            return Err(err);
        }

        set_pty_winsize(master_fd, cols as u16, rows as u16);

        let slave_in = libc::dup(slave_fd);
        let slave_out = libc::dup(slave_fd);
        let slave_err = libc::dup(slave_fd);
        libc::close(slave_fd);

        if slave_in < 0 || slave_out < 0 || slave_err < 0 {
            let err = std::io::Error::last_os_error();
            if slave_in >= 0 {
                libc::close(slave_in);
            }
            if slave_out >= 0 {
                libc::close(slave_out);
            }
            if slave_err >= 0 {
                libc::close(slave_err);
            }
            libc::close(master_fd);
            return Err(err);
        }

        let mut cmd = Command::new(shell_path);
        cmd.current_dir(cwd)
            .env("SHELL", shell_path)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("FRAGUA_TERMINAL", "1")
            .stdin(Stdio::from_raw_fd(slave_in))
            .stdout(Stdio::from_raw_fd(slave_out))
            .stderr(Stdio::from_raw_fd(slave_err));

        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });

        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                libc::close(master_fd);
                return Err(e);
            }
        };

        // Duplicar descriptor maestro para lectura dedicada en segundo plano.
        let reader_fd = libc::fcntl(master_fd, libc::F_DUPFD_CLOEXEC, 0);
        if reader_fd < 0 {
            let err = std::io::Error::last_os_error();
            libc::close(master_fd);
            return Err(err);
        }

        let master_writer = File::from_raw_fd(master_fd);
        let raw_master = master_writer.as_raw_fd();
        let mut reader_file = File::from_raw_fd(reader_fd);

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader_file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                        wake();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            wake();
        });

        Ok(PtyProcess {
            master_writer,
            master_fd: raw_master,
            child,
            rx,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_explicit_override_and_detects_fish_when_installed() {
        let explicit = detect_shell(Some("/bin/sh"));
        assert_eq!(explicit, "/bin/sh");

        if resolve_shell_candidate("fish").is_some() && env::var("FRAGUA_SHELL").is_err() {
            let detected = detect_shell(None);
            let name = Path::new(&detected)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            assert_eq!(name, "fish");
        }

        let shells = detect_available_shells("/bin/sh");
        assert!(!shells.is_empty());
        assert_eq!(shells[0], "/bin/sh");
    }
}
