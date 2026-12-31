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
  - **Terminal a altura completa**: PTY Linux nativo (`posix_openpt` + `TIOCSWINSZ`), soporte completo para **Fish** como shell principal (priorizando `fish` si está instalado, configurable con `--shell` / `FRAGUA_SHELL` y botón `[Shell ⇄]` en vivo), colores ANSI 16/256/Truecolor, pantalla alterna (`?1049h`), UTF-8 en streaming, scrollback de 2000 líneas, logotipo de arranque **ForgeSH** y botón `[Limpiar]`.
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
│   ├── mod.rs                 # `TerminalState`: rejilla, scrollback, teclado y ciclo del shell
│   ├── ansi.rs                # Parser VT100/ANSI (CSI, OSC, SGR, UTF-8) y paleta ANSI
│   ├── banner.rs              # Logotipo pixel art de arranque ForgeSH
│   └── pty.rs                 # Subsistema POSIX PTY nativo Linux (`posix_openpt`, `TIOCSWINSZ`)
└── renderer/
    ├── mod.rs                 # Dispositivo WGPU (Vulkan + WGSL), superficie y render pass principal
    ├── rects.rs               # Pipeline instanciado de tarjetas rectangulares (bordes rectos 90°) y gradientes
    ├── rect.wgsl              # Shader instanciado de rectángulos rectos y bordes hairline
    ├── scene.rs               # Geometría GPU de la vista del editor (paneles, botones, cursores, modales)
    ├── welcome_scene.rs       # Geometría GPU de la pantalla de bienvenida
    └── text/
        ├── mod.rs             # `TextLayer`: fuentes embebidas, atlas, métricas DPI y renderizado `glyphon`
        ├── editor_ui.rs       # Preparación y posicionamiento de textos de la vista del editor
        ├── welcome_ui.rs      # Preparación y posicionamiento de textos de la pantalla de bienvenida
        └── helpers.rs         # Fuentes embebidas (`CozetteVector`), tabs, columnas visuales y utilidades
```

### Guía rápida: ¿qué archivo editar según lo que quieras cambiar?

| Si quieres modificar… | Dónde está exactamente |
| :--- | :--- |
| **Colores, paleta, tamaños de fuente o bordes** | `src/ui/theme.rs` y `src/ui/color.rs` |
| **Posición o tamaño de paneles, barras o modales** | `src/ui/layout.rs` (`compute_editor_layout` / `compute_welcome_layout`) |
| **Cómo se dibujan cajas, bordes, cursores o barras** | `src/renderer/scene.rs` (editor), `src/renderer/welcome_scene.rs` (inicio), `src/renderer/rect.wgsl` |
| **Qué textos/etiquetas aparecen en la UI** | `src/renderer/text/editor_ui.rs` (editor), `src/renderer/text/welcome_ui.rs` (inicio), `src/renderer/text/mod.rs` (buffers) |
| **Fuentes embebidas o fallback tipográfico** | `src/renderer/text/helpers.rs` y `assets/fonts/` |
| **Clics, hover, selección o rueda del ratón** | `src/app/mouse.rs` (`HoverTarget`, `compute_editor_hover`, `handle_mouse_press`) |
| **Atajos de teclado y foco** | `src/input/editor.rs` (editor/terminal), `src/input/welcome.rs` (inicio), `src/input/mod.rs` |
| **Ciclo de eventos, título de ventana o cambio de pantalla** | `src/app/mod.rs` y `src/app/welcome.rs` |
| **Edición de texto, cursor, selección, Undo/Redo o `Ctrl+F`** | `src/editor/mod.rs`, `src/editor/history.rs`, `src/editor/search.rs` |
| **Árbol de archivos o buscador fuzzy `Ctrl+P`** | `src/workspace/explorer.rs`, `src/workspace/finder.rs` |
| **Resaltado sintáctico o Error Advice sin LSP** | `src/syntax.rs` y `src/diagnostics.rs` |
| **Servidores LSP, autocompletado, hover o modal `Ctrl+L`** | `src/lsp/mod.rs`, `src/lsp/client.rs`, `src/lsp/protocol.rs`, `src/lsp/manager_ui.rs` |
| **Terminal PTY, secuencias ANSI o banner de inicio** | `src/terminal/mod.rs`, `src/terminal/pty.rs`, `src/terminal/ansi.rs`, `src/terminal/banner.rs` |
| **Dependencias, backends GPU o perfil de tamaño release** | `Cargo.toml` |

## Descarga e Instalación (`v1.1.0`)

Puedes descargar el binario nativo precompilado para **Linux `x86_64`** (sin dependencias de runtime extra, solo driver GPU Vulkan) desde la sección de Releases del repositorio:

- **Última versión:** [GitHub Releases (`v1.1.0`)](https://github.com/DaniSaborio/FRAGUA/releases/latest)

```bash
# Descargar y extraer la release v1.1.0 (Linux x86_64)
curl -LO https://github.com/DaniSaborio/FRAGUA/releases/download/v1.1.0/fragua-v1.1.0-linux-x86_64.tar.xz
tar -xf fragua-v1.1.0-linux-x86_64.tar.xz
cd fragua-v1.1.0-linux-x86_64
./fragua

# (Opcional) Instalarlo en tu PATH local
install -Dm755 fragua ~/.local/bin/fragua
```

> También se incluyen archivos `.tar.gz` y `SHA256SUMS.txt` para verificar la integridad de la descarga.

## Uso (compilando desde fuente)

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

# Elegir un shell explícito para la terminal integrada (por defecto prioriza fish si está instalado)
./target/release/fragua --shell fish
./target/release/fragua --shell bash
FRAGUA_SHELL=/usr/bin/fish ./target/release/fragua
```

## Atajos de Teclado

| Atajo | Acción |
| --- | --- |
| `Ctrl+Shift+O` | Abrir la pantalla de bienvenida (o clic en `[Inicio]`) |
| `Ctrl+F` / `Ctrl+H` | Buscar / Buscar y Reemplazar en archivo (`Tab` alternar campo, `Enter` siguiente/reemplazar, `Ctrl+Enter` reemplazar todo) |
| `Ctrl+Shift+F` | Búsqueda global de texto en todo el proyecto (sin caché en disco) |
| `Ctrl+P` | Buscador *fuzzy* de archivos del proyecto (`ignore` + `nucleo-matcher`) |
| `Alt+Z` | Activar / desactivar **Word Wrap** (ajuste de líneas largas) |
| `Ctrl+\`` o `Alt+←` / `Alt+→` | Cambiar foco entre el **Editor** y la **Terminal** |
| `Ctrl+B` / `Ctrl+Shift+B` | Mostrar / ocultar el panel izquierdo de archivos |
| `Ctrl+Shift+T` | Mostrar / ocultar el panel derecho de terminal |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Acercar, alejar o restaurar el zoom global de la GUI |
| `Ctrl+S` | Guardar archivo en disco (formatea antes si *Format-on-Save* está activo) |
| `Alt+Shift+F` / `Alt+Shift+S` | Formatear documento vía LSP / alternar **Format-on-Save** |
| `Ctrl+Z` / `Ctrl+Y` | Deshacer / Rehacer (también `Ctrl+Shift+Z`) |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copiar / Cortar / Pegar (`Ctrl+Shift+C` copia selección en terminal, `Ctrl+Shift+V` pega, `Ctrl+Clic` abre `archivo:linea:col` desde la terminal) |
| `Shift+PgUp` / `Shift+PgDn` | Navegar historial de la terminal (o rueda del ratón sobre la terminal) |
| `Ctrl+A` | Seleccionar todo en el editor |
| `Ctrl+Space` / `Ctrl+Shift+Space` | Autocompletado LSP / **Signature Help** (también automático al escribir `(` o `,`) |
| `Ctrl+.` / `F2` | **Code Actions** (quick fixes LSP) / **Renombrar símbolo** en proyecto |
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
