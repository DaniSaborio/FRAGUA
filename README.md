# Fragua

Editor de código nativo para Linux acelerado 100% por GPU (`Rust` + `winit` + `wgpu` + `glyphon`), con **cero caché en disco**, pantalla de bienvenida para abrir proyectos, buscador `Ctrl+F` dedicado en la parte superior y terminal PTY integrada.

## Interfaz y Flujo de Trabajo

### 1. Pantalla de Bienvenida (Inicio)
Al ejecutar `fragua` sin argumentos se abre la pantalla de bienvenida centrada:
- **Barra de ruta manual**: escribe o pega (`Ctrl+V`) cualquier ruta de proyecto o archivo (soporta `~` y rutas relativas) y pulsa `Enter`.
- **Acciones rápidas**: `[Abrir carpeta...]` y `[Abrir archivo...]` (usa `zenity` o `kdialog` sin bloquear la GPU), `[Carpeta actual]` y `[Archivo nuevo]`.
- **Proyectos detectados**: escanea en segundo plano el directorio actual, carpetas hermanas y carpetas habituales de código (`~/Projects`, `~/Proyectos`, `~/dev`, `~/code`, etc.), etiquetando proyectos Rust, Node, Python, Go, C/C++ y Git.
- **Volver al editor**: al entrar desde un proyecto abierto (`Ctrl+Shift+O` o botón `[Inicio]`), permite regresar sin perder el archivo abierto.

### 2. Vista del Editor
- **Barra superior**: exclusivamente el **buscador de código (`Ctrl+F`)** con contador de coincidencias y botones `[↑]`, `[↓]` y `[×]`.
- **Panel izquierdo (opcional, `Ctrl+B`)**:
  - **Árbol de directorios**: explorador jerárquico asíncrono (`ignore`) con carpetas desplegables (`▾` / `▸`), conectores de árbol (`│ `, `├─`, `└─`), botón `[−]` / `[+]` para colapsar/expandir todo, carga bajo demanda para niveles profundos, scrollbar y revelado automático del archivo abierto.
  - **Resumen**: líneas, tamaño, lenguaje, contador de errores/avisos en vivo, estado LSP y progreso en el documento.
- **Área central**:
  - Editor respaldado por `ropey::Rope`, *viewport culling* estricto, números de línea, selección GPU, resaltado de coincidencias y sintaxis al vuelo con `tree-sitter-highlight`.
  - **Error Advice en vivo**: detección instantánea de errores de sintaxis (`tree-sitter` en memoria para los 11 lenguajes, incluso sin servidor LSP instalado) combinada con diagnósticos LSP, subrayados, marcadores en gutter, texto inline al final de línea (*Error Lens*) y banner contextual de consejos con navegación `↑`/`↓` (`F8` / `Shift+F8`).
- **Panel derecho (opcional, `Ctrl+Shift+T`)**:
  - **Terminal**: PTY Linux nativo (`posix_openpt` + `TIOCSWINSZ`), colores ANSI 16/256/Truecolor, pantalla alterna (`?1049h`), UTF-8 en streaming, scrollback de 2000 líneas y botón `[Limpiar]`.
  - **Comandos rápidos**: cuadrícula 2×2 adaptada al tipo de proyecto (`cargo check`, `cargo test`, `npm test`, `git status`, `ls -la`, etc.).
- **Barra inferior** (concentra toda la información de estado y controles):
  - Izquierda: botón `[Inicio]` + indicador clicable de foco (`● Editor` ↔ `❯ Terminal`).
  - Centro: nombre de archivo, estado (`● Modificado` / `● Guardado`), lenguaje, ruta/avisos y botones `[LSP]`, `[Abrir]` y `[Guardar]`.
  - Derecha: coordenadas `Ln, Col · UTF-8` con indicador de progreso y controles `[Archivos]`, `[Terminal]` y `[↺]` (reiniciar shell).

## Estructura del Código (Dónde está cada cosa)

```text
src/
├── main.rs                    # Punto de entrada: CLI y arranque del EventLoop
├── app/
│   ├── mod.rs                 # Estado principal `App`, pantallas (Welcome/Editor) y ciclo `winit`
│   ├── mouse.rs               # Hit-testing (hover), clics, arrastre de selección y rueda del ratón
│   └── welcome.rs             # Pantalla de bienvenida, descubrimiento de proyectos y diálogos nativos
├── ui/
│   ├── mod.rs                 # Re-exportaciones de color, tema y layout
│   ├── color.rs               # Primitivas `Rgba8`, `Rect` y conversiones sRGB ↔ lineal / glyphon
│   ├── theme.rs               # Paleta oscura y métricas tipográficas/espaciado (`Theme`)
│   └── layout.rs              # Geometría responsiva (`EditorLayout` y `WelcomeLayout`)
├── editor/
│   ├── mod.rs                 # `EditorState`: buffer Rope, I/O, cursor, selección, portapapeles
│   ├── history.rs             # Historial acotado Undo / Redo (`EditHistory`)
│   └── search.rs              # Estado de búsqueda incremental en archivo (`Ctrl+F`)
├── input/
│   ├── mod.rs                 # `FocusTarget`, `InputOutcome` y re-exportaciones
│   ├── welcome.rs             # Atajos y escritura en la pantalla de bienvenida
│   └── editor.rs              # Atajos de `Ctrl+P`, globales, terminal, `Ctrl+F` y edición de código
├── workspace/
│   ├── mod.rs                 # `AppEvent` y `FileEntry`
│   ├── explorer.rs            # Árbol interactivo de directorios y archivos del proyecto
│   └── finder.rs              # Buscador fuzzy efímero (`Ctrl+P` con `ignore` + `nucleo-matcher`)
├── syntax.rs                  # Resaltado sintáctico al vuelo (`tree-sitter-highlight`)
├── diagnostics.rs             # Motor de Error Advice en vivo (`tree-sitter` + consejos LSP)
├── lsp/
│   ├── mod.rs                 # `LspManager`, popups de autocompletado/hover, gestión de servidores y diagnósticos
│   ├── manager_ui.rs          # Estado del modal interactivo Gestor de Servidores LSP (`Ctrl+L`)
│   ├── client.rs              # Detección de binarios y transporte JSON-RPC 2.0 sobre stdio
│   └── protocol.rs            # Framing `Content-Length`, URIs `file://`, UTF-16 y parsers LSP
├── terminal/
│   ├── mod.rs                 # `TerminalState`, rejilla, scrollback, comandos rápidos y teclado
│   ├── ansi.rs                # Parser VT100/ANSI (CSI, OSC, SGR, UTF-8) y paleta ANSI
│   └── pty.rs                 # Subsistema POSIX PTY nativo Linux (`posix_openpt`, `TIOCSWINSZ`)
└── renderer/
    ├── mod.rs                 # Dispositivo WGPU, superficie y render pass principal
    ├── rects.rs               # Pipeline instanciado de tarjetas rectangulares (bordes rectos 90°) y gradientes
    ├── rect.wgsl              # Shader instanciado de rectángulos rectos y bordes hairline
    ├── scene.rs               # Geometría GPU de la vista del editor
    ├── welcome_scene.rs       # Geometría GPU de la pantalla de bienvenida
    └── text/
        ├── mod.rs             # `TextLayer`: fuentes, atlas, métricas DPI y renderizado `glyphon`
        ├── editor_ui.rs       # Preparación de textos de la vista del editor
        ├── welcome_ui.rs      # Preparación de textos de la pantalla de bienvenida
        └── helpers.rs         # Expansión de tabs, columnas visuales y utilidades de texto
```

## Uso

```bash
# Compilar en modo release
cargo build --release

# Abrir la pantalla de bienvenida para elegir o abrir un proyecto
./target/release/fragua

# Abrir directamente un archivo o proyecto específico
./target/release/fragua src/main.rs
./target/release/fragua /ruta/al/proyecto

# Modo con transparencia opcional (compositores Wayland/X11 compatibles)
./target/release/fragua --transparent
```

## Atajos de Teclado

| Atajo | Acción |
| --- | --- |
| `Ctrl+Shift+O` | Abrir la pantalla de bienvenida (o clic en `[Inicio]`) |
| `Ctrl+F` | Enfocar el buscador de código superior (`Enter` siguiente, `Shift+Enter` anterior) |
| `Ctrl+P` | Buscador *fuzzy* de archivos del proyecto (`ignore` + `nucleo-matcher`) |
| `Ctrl+\`` o `Alt+←` / `Alt+→` | Cambiar foco entre el **Editor** y la **Terminal** |
| `Ctrl+B` / `Ctrl+Shift+B` | Mostrar / ocultar el panel izquierdo de archivos |
| `Ctrl+Shift+T` | Mostrar / ocultar el panel derecho de terminal |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Acercar, alejar o restaurar el zoom global de la GUI |
| `Ctrl+S` | Guardar archivo en disco |
| `Ctrl+Z` / `Ctrl+Y` | Deshacer / Rehacer (también `Ctrl+Shift+Z`) |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copiar / Cortar / Pegar (`Ctrl+Shift+V` pega en terminal; `Ctrl+C` en terminal envía `SIGINT`) |
| `Shift+PgUp` / `Shift+PgDn` | Navegar historial de la terminal (o rueda del ratón sobre la terminal) |
| `Ctrl+A` | Seleccionar todo en el editor |
| `Ctrl+Space` | Autocompletado LSP (`Enter`/`Tab` aceptar, `↑`/`↓` navegar, `Esc` cerrar) |
| `Ctrl+K` | Documentación flotante (*hover*) LSP bajo el cursor |
| `F12` o `Ctrl+Clic` | Ir a definición LSP (`Alt+Backspace` volver) |
| `F8` / `Shift+F8` | Saltar al siguiente / anterior diagnóstico LSP |
| `Ctrl+L` | Abrir / cerrar el **Gestor de Servidores LSP** (también botón `[LSP]` en la barra inferior) |
| `Ctrl+Shift+L` | Reiniciar servidor LSP del lenguaje actual |
| `Esc` | Cerrar buscador, popups/gestor LSP, limpiar selección o volver al editor desde bienvenida |
| `Ctrl+Q` / `Ctrl+Shift+Q` | Salir |

## Gestor y Soporte LSP Nativo (JSON-RPC 2.0 sobre `stdio`)

Pulsa `Ctrl+L` o haz clic en `[LSP]` en la barra inferior para abrir el **Gestor de Servidores LSP**:
- Muestra el estado en vivo de las 8 familias de lenguajes (`Activo` + PID, `Iniciando`, `Disponible`, `Deshabilitado`, `Error`, `No instalado`).
- Permite **Iniciar / Reiniciar** (`Enter`/`R`), **Detener** (`S`), **Habilitar / Deshabilitar** (`D`/`Espacio`), **Alternar binarios detectados** (`C`), definir un **comando personalizado** (`E`), lanzar la **instalación en la terminal integrada** (`I`) y **Reescanear** (`F5`).

| Lenguaje | Servidores soportados (en orden de prioridad) | Override de entorno |
| --- | --- | --- |
| **Rust** (`.rs`) | `rust-analyzer` | `FRAGUA_LSP_RUST` |
| **TypeScript / TSX / JavaScript / JSX** (`.ts`, `.tsx`, `.js`, `.jsx`, `.mjs`, `.cjs`, `.mts`, `.cts`) | `typescript-language-server --stdio`, `vtsls --stdio` | `FRAGUA_LSP_TS` |
| **PHP** (`.php`, `.phtml`, `.inc`, shebang/`<?php`) | `intelephense --stdio`, `phpactor language-server`, `php-language-server` | `FRAGUA_LSP_PHP` |
| **Bash / Shell** (`.sh`, `.bash`, `.zsh`, `.bashrc`, shebang) | `bash-language-server start` | `FRAGUA_LSP_BASH` |
| **Python** (`.py`, `.pyi`) | `pyright-langserver --stdio`, `basedpyright-langserver --stdio`, `pylsp`, `jedi-language-server` | `FRAGUA_LSP_PYTHON` |
| **JSON** (`.json`, `.jsonc`) | `vscode-json-language-server --stdio` | `FRAGUA_LSP_JSON` |
| **TOML** (`.toml`) | `taplo lsp stdio` | `FRAGUA_LSP_TOML` |
| **CSS** (`.css`) | `vscode-css-language-server --stdio` | `FRAGUA_LSP_CSS` |

## Lenguajes Soportados al Vuelo (`tree-sitter` + Markdown nativo)

Rust (`.rs`), Bash/Shell (`.sh`, `.bash`, `.zsh`, `.ksh`, dotfiles y shebang), TypeScript/TSX (`.ts`, `.mts`, `.cts`, `.tsx`), JavaScript/JSX (`.js`, `.mjs`, `.cjs`, `.jsx`), PHP (`.php`, `.phtml`, `.php3`-`.php5`, `.phps`, `.inc`), Python (`.py`), JSON (`.json`), TOML (`.toml`), CSS (`.css`) y Markdown (`.md`, `.markdown`, `.mdx` con encabezados, listas, tareas, citas/alertas, enlaces, tablas y bloques de código embebidos).
