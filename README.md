# Vektor

**Fast cross-platform file explorer and instant filename search engine built with Rust and pure Assembly (SIMD).**

[English](#english) | [Русский](#русский)

---

## English

Vektor is a lightweight desktop replacement for bloated system file managers (Finder on macOS, File Explorer on Windows, and default Linux file managers). It combines a clean, distraction-free UI with an exact, millisecond-speed filename search powered by a parallel indexer and hand-written SIMD Assembly kernels.

### Key Features

- **Pure Assembly SIMD Search Core**
  - **AArch64 NEON** (`src/asm/aarch64_match.s`) for Apple Silicon Macs and ARM64 systems.
  - **x86_64 SSE2** (`src/asm/x86_64_match.s`) for Windows, Linux, and Intel Macs (supports both SysV and Win64 ABIs).
  - **Rust scalar fallback** on other architectures, plus transparent UTF-8 Unicode matching for non-ASCII filenames (e.g. Cyrillic).
- **Exact Name Search (Zero Content Spam)**
  - Searches **only filenames and folder names** — never crawls file contents or returns unrelated "fuzzy" guesses.
  - Includes **hidden files and hidden folders** (`.git`, `.config`, `.minecraft`, `~/Library`, `AppData`, etc.) by default.
  - Ranked results: `Exact match -> Starts with query -> Starts after leading dot -> Word boundary -> Substring`.
  - Query syntax:
    - `minec` — matches `minecraft`, `.minecraft`, `mineceller`, `mineclitor`
    - `^minec` — strict prefix match (must start with `minec`)
    - `*.zip` or `minec*.jar` — wildcard / extension glob matching
  - Instant scope toggle: search across **All indexed drives** or **Current folder**, and filter by **All / Files / Folders**.
- **Fast Indexer + Live OS File Watcher**
  - Multi-threaded breadth-first scanner (`rayon`) with interned parent paths to keep memory low across large drives.
  - Persistent binary cache (`index.bin`) so subsequent startups load in milliseconds.
  - Real-time filesystem updates via `notify` (`FSEvents` on macOS, `ReadDirectoryChangesW` on Windows, `inotify` on Linux).
- **Practical Desktop UI (`eframe` / `egui`)**
  - Tabs, Split View (`Ctrl/Cmd + \`), Quick Preview (`Space` for images up to 40 MB and text/logs up to 64 KB with background cancellation), breadcrumb/editable address bar (`~/` expansion), sidebar with localized standard folders, Pinned folders, and Drives with live capacity bars.
  - Direct toolbar toggles for **Hidden items**, **File extensions**, **Folders first**, **List / Tiles** view, **Split**, **Preview**, and sorting (**Name / Size / Date / Type**).
  - Asynchronous non-blocking file operations with progress & cancellation: Copy, Cut, Paste, Rename (`Ctrl/Cmd + Z` safe undo), New Folder, New File, Move to Trash, Permanent Delete, Copy Path, Open in Terminal, and Properties.
  - Native OS titlebar theme sync (Light & Dark themes), compact toolbar option, Russian and English UI switchable in Settings.

### Measured Performance (Apple Silicon / `AArch64 NEON Assembly`)

Run `./target/release/vektor --bench` to reproduce on your hardware:

| Benchmark | Result |
|---|---|
| Exact name search (`minec`) across 1,000,000 entries | `4.32 ms` (`4324 us`) |
| Full parallel scan of home directory (`774,035` entries) | `1.93 s` (`1932 ms`) |

### Download / Prebuilt Releases

Prebuilt installers and archives are published on the [GitHub Releases](https://github.com/Quorx0028/vektor/releases) page:
- **macOS (Apple Silicon):** download `vektor-v*-macos-arm64.dmg` (or `.zip`), open it, and drag `Vektor.app` to `Applications`.
- **Windows (x86_64):** download `vektor-v*-windows-x86_64-setup.exe` (or the portable `.zip`).
- **Linux (x86_64):** download `vektor-v*-linux-x86_64.tar.gz` and run `./install_default.sh`.

### Build from Source

Prerequisites: Rust toolchain (`rustc` / `cargo`, edition 2024).

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo test
cargo build --release
```

On Linux, install X11/Wayland/GTK development libraries before building:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

### OS Integration

- **macOS:** `./integrations/macos/bundle_app.sh` builds `target/release/Vektor.app` (`NSHighResolutionCapable`).
- **Linux:** `./integrations/linux/install_default.sh` installs `vektor` to `~/.local/bin` and registers it as the default `inode/directory` handler via `xdg-mime`.
- **Windows:** `integrations/windows/register_context.reg` adds an "Open in Vektor" entry to Windows Explorer folder context menus.

### Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Space` | Toggle Quick Preview (images, text/code, folders) |
| `Ctrl/Cmd + \` | Toggle Split View (two panes) |
| `Arrow Up / Down` | Move file selection (updates Quick Preview) |
| `Ctrl/Cmd + Z` | Undo last rename (collision-checked) |
| `Ctrl/Cmd + F` | Focus search bar |
| `Ctrl/Cmd + L` | Edit path manually (supports `~/...`) |
| `Ctrl/Cmd + T` / `Ctrl/Cmd + W` | New tab / Close tab |
| `Ctrl/Cmd + H` or `Ctrl/Cmd + .` | Toggle hidden files and folders |
| `Ctrl/Cmd + C` / `X` / `V` | Copy / Cut / Paste |
| `Ctrl/Cmd + Shift + N` | New folder |
| `F2` | Rename selected item |
| `Backspace` | Go to parent folder |
| `Delete` / `Shift + Delete` | Move to Trash / Delete permanently |
| `F5` or `Ctrl/Cmd + R` | Refresh current folder |
| `Escape` | Clear search / Close dialog |

### Project Architecture

```text
src/
  asm/
    aarch64_match.s   # Pure AArch64 NEON 16-byte SIMD substring matcher
    x86_64_match.s    # Pure x86_64 SSE2 16-byte SIMD substring matcher (SysV + Win64)
    mod.rs            # FFI bindings, scalar fallback, oracle tests
  drives.rs           # Cross-platform volume detection and space usage
  fs_ops.rs           # Directory listing, hidden flags, file operations, trash, terminal
  indexer.rs          # Parallel BFS indexer, binary cache (VKTRIDX1), live notify watcher
  search.rs           # Query parser (^prefix, glob, exact/substring) and ranking
  settings.rs         # Persistent JSON configuration (theme, language, roots, pinned)
  ui/
    app.rs            # Main desktop UI (tabs, sidebar, home, virtualized list/tiles, modals)
    icons.rs          # Procedural vector icons via egui::Painter
    theme.rs          # Light and Dark neutral palettes
```

---

## Русский

**Vektor** — лёгкий кроссплатформенный файловый менеджер и сверхбыстрый поисковик по именам файлов на **Rust + чистом Assembly (SIMD)** для macOS, Windows и Linux.

Создан как быстрая и предсказуемая альтернатива Finder и стандартному Проводнику: ничего не прячет, показывает скрытые папки, не тормозит на больших дисках и ищет строго то, что вы ввели, а не всё подряд.

### Основные возможности

- **Поиск на чистом Assembly (SIMD)**
  - **AArch64 NEON** ([aarch64_match.s](src/asm/aarch64_match.s)) для Apple Silicon и ARM64.
  - **x86_64 SSE2** ([x86_64_match.s](src/asm/x86_64_match.s)) для Windows, Linux и Intel Mac (поддержка SysV и Win64 ABI).
  - Автоматический скалярный fallback на Rust и полноценный регистронезависимый поиск для UTF-8 / кириллицы.
- **Точный поиск по имени без лишнего мусора**
  - Проверяет **только имена файлов и папок** — не сканирует содержимое и не подмешивает случайные «похожие» слова.
  - По умолчанию проверяет **всё, включая скрытые файлы и папки** (`.git`, `.config`, `.minecraft`, `Library`, `AppData` и др.).
  - Умное ранжирование: точное совпадение -> начало имени -> начало после точки -> граница слова -> подстрока.
  - Режимы строки поиска:
    - `minec` — находит `minecraft`, `.minecraft`, `mineceller`, `mineclitor`
    - `^minec` — строгое совпадение с начала имени
    - `*.zip` или `minec*.jar` — поиск по маске / расширению
  - Быстрое переключение области (`Везде` по индексу / `В папке`) и типа (`Все` / `Файлы` / `Папки`).
- **Индексатор и живое обновление через ОС**
  - Многопоточное сканирование (`rayon`) с интернированием путей папок для минимального расхода памяти.
  - Бинарный кэш на диске (`index.bin`) для мгновенного старта при следующих запусках.
  - Фоновое обновление индекса при создании, удалении или переименовании файлов (`FSEvents` / `ReadDirectoryChangesW` / `inotify`).
- **Чистый рабочий интерфейс (`eframe` / `egui`)**
  - Вкладки сверху, двухпанельный режим (`Ctrl/Cmd + \`), быстрый предпросмотр по `Пробелу` (картинки и первые 64 КБ текста/логов в фоне с отменой), адресная строка с кликабельными сегментами и ручным вводом (`~/`), боковая панель (`Главная`, локализованные стандартные папки, диски с полосками заполненности).
  - Переключатели прямо на панели: `Скрытые`, `Расширения`, `Папки сверху`, `Список / Плитка`, `2 панели`, `Превью`, сортировка (`Имя / Размер / Дата / Тип`).
  - Неблокирующие фоновые операции с прогрессом и отменой: копирование, вырезание, вставка, переименование (с безопасной отменой `Ctrl/Cmd + Z`), создание папок и файлов, корзина и безвозвратное удаление, копирование пути, открытие в терминале, свойства.
  - Светлая и тёмная темы с синхронизацией системного тайтлбара, компактный режим верхних панелей, русский и английский язык интерфейса в настройках.

### Замеры скорости (`AArch64 NEON Assembly`)

Проверить на своём устройстве можно командой `./target/release/vektor --bench`:

| Тест | Результат |
|---|---|
| Поиск по имени (`minec`) среди 1,000,000 записей | `4.32 мс` (`4324 мкс`) |
| Полная параллельная индексация домашней папки (`774,035` объектов) | `1.93 с` (`1932 мс`) |

### Готовые сборки

Готовые установщики и архивы публикуются в разделе [GitHub Releases](https://github.com/Quorx0028/vektor/releases):
- **macOS (Apple Silicon):** скачайте `vektor-v*-macos-arm64.dmg` (или `.zip`) и перетащите `Vektor.app` в `Applications`.
- **Windows (x86_64):** скачайте установщик `vektor-v*-windows-x86_64-setup.exe` (или портативный `.zip`).
- **Linux (x86_64):** скачайте `vektor-v*-linux-x86_64.tar.gz` и запустите `./install_default.sh`.

### Сборка из исходников

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo test
cargo build --release
```

### Интеграция в систему

- **macOS:** `./integrations/macos/bundle_app.sh` собирает автономный `target/release/Vektor.app`.
- **Linux:** `./integrations/linux/install_default.sh` устанавливает бинарник и назначает Vektor файловым менеджером по умолчанию через `xdg-mime`.
- **Windows:** `integrations/windows/register_context.reg` добавляет пункт «Open in Vektor» в контекстное меню папок.

### Горячие клавиши

| Клавиши | Действие |
|---|---|
| `Пробел` | Быстрый предпросмотр (картинки, текст/логи, папки) |
| `Ctrl/Cmd + \` | Двухпанельный режим (Split View) |
| `Стрелка Вверх / Вниз` | Перемещение выделения по списку |
| `Ctrl/Cmd + Z` | Отменить последнее переименование |
| `Ctrl/Cmd + F` | Фокус на поиск |
| `Ctrl/Cmd + L` | Ручной ввод пути (поддерживает `~/...`) |
| `Ctrl/Cmd + T` / `Ctrl/Cmd + W` | Новая / закрыть вкладку |
| `Ctrl/Cmd + H` или `Ctrl/Cmd + .` | Показать / скрыть скрытые файлы |
| `Ctrl/Cmd + C` / `X` / `V` | Копировать / вырезать / вставить |
| `Ctrl/Cmd + Shift + N` | Создать папку |
| `F2` | Переименовать |
| `Backspace` | На уровень вверх |
| `Delete` / `Shift + Delete` | В корзину / удалить навсегда |
| `F5` или `Ctrl/Cmd + R` | Обновить текущую папку |
| `Escape` | Очистить поиск / закрыть окно |
