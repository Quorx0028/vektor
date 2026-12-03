# Vektor

**Cross-platform desktop file explorer and exact filename search tool written in Rust and Assembly (SIMD).**

[English](#english) | [Русский](#русский)

---

## English

Vektor is built as a direct everyday replacement for default OS file managers (macOS Finder, Windows File Explorer, and Linux desktop file managers) focused on responsiveness, clean layout, and fast navigation across large disks.

### How It Works

#### 1. Indexer and Live File Watcher (`src/indexer.rs`)
- **Initial scan:** A multi-threaded breadth-first scanner (`rayon`) walks configured drives/roots while interning parent directory paths so millions of entries stay compact in memory. OS virtual/pseudo trees (`/System/Volumes`, `/proc`, `/sys`, `/dev`, `/run`, `$Recycle.Bin`, etc.) are skipped automatically while real hidden files and folders (`.git`, `.config`, `AppData`, `~/Library`, etc.) remain indexed.
- **Binary disk cache:** Once scanned, the index is written atomically to `index.bin` (`VKTRIDX1` magic header with sanity bounds on restore) inside the local app data directory so subsequent launches open with search ready immediately.
- **Live filesystem sync:** After startup, `notify` watches indexed roots (`FSEvents` on macOS, `ReadDirectoryChangesW` on Windows, `inotify` on Linux) and incrementally inserts, updates, or removes paths in memory.

#### 2. Exact Filename Search and SIMD Assembly (`src/search.rs`, `src/asm/`)
- **Names only, no content fuzz:** Queries match only file and directory names — Vektor does not crawl file contents or mix unrelated fuzzy results.
- **SIMD Assembly matching:** ASCII case-insensitive substring checks run through hand-written 16-byte SIMD kernels:
  - **AArch64 NEON** (`src/asm/aarch64_match.s`) on Apple Silicon and ARM64.
  - **x86_64 SSE2** (`src/asm/x86_64_match.s`) on Windows (Win64 ABI wrapper), Linux, and Intel macOS (System V ABI).
  - **Scalar Rust fallback** handles other architectures and full Unicode / Cyrillic case-insensitive queries.
- **Ranking order:** `Exact match -> Starts with query -> Starts after leading dot -> Word boundary -> Substring`.
- **Query syntax:**
  - `report` — matches `report`, `report_2026.pdf`, `.report_cache`, `annual_report.xlsx`
  - `^report` — strict prefix match (name must start with `report`)
  - `*.pdf` or `notes_*.md` — wildcard / extension matching
- **Controls:** Switch scope between **All indexed** and **Current folder**, filter by **All / Files / Folders**, and configure in Settings whether hidden items appear in normal listings and/or search results.

#### 3. File Management and Dual-Pane Workspace (`src/ui/app.rs`, `src/fs_ops.rs`, `src/jobs.rs`)
- **Navigation:** Multiple tabs (`Ctrl/Cmd + T` / `W`), Split View (`Ctrl/Cmd + \`) with active-pane border indicator, breadcrumb bar with one-click copy and manual `Ctrl/Cmd + L` path entry (`~/` expansion), Home dashboard with Pinned folders, OS standard folders, and live disk usage bars.
- **Toolbar controls:** Direct toggles for Hidden items, File extensions, Folders first, List / Tiles view, Split View, Quick Preview, and clickable column headers (`Name`, `Size`, `Modified`, `Type`).
- **Background jobs:** Large Copy (`Ctrl/Cmd + C`), Cut (`Ctrl/Cmd + X`), Paste (`Ctrl/Cmd + V`), Move to Trash (`Delete`), and Permanent Delete (`Shift + Delete`) execute on background threads with progress and cancellation (cancelling a copy removes partial destination files cleanly).
- **Safety checks:** Single-segment name validation (blocks path separators, `..`, NUL, and Windows reserved device names), collision-checked rename undo (`Ctrl/Cmd + Z`), protected OS directory delete guards, and safe argument handling when opening files or terminals.

#### 4. Quick Preview (`Space` — `src/preview.rs`, `src/pdf.rs`, `src/docs.rs`, `src/media.rs`)
All decoding runs asynchronously with cancellation when moving selection quickly, and all subprocess/temp outputs use strict timeouts, memory caps, and immediate cleanup.

- **PDF Book Reader (`src/pdf.rs`):**
  - **Book mode:** Single-page paper sheet with `<` / `>` navigation at both top and bottom, editable page jump box (`Enter`), quick page slider, and `Left`/`Right`/`PageUp`/`PageDown` shortcuts.
  - **Scroll mode:** Continuous vertical stack of all pages so you can scroll up and down through the document naturally while the active page counter updates automatically.
  - **Text mode:** Pure-Rust text extractor supporting compressed streams and `ToUnicode` CMap tables (including Cyrillic).
  - **Zoom:** `55%` to `250%` via `-` / `100%` / `+` buttons or `Ctrl/Cmd + Mouse Wheel`.
  - **Platform rendering:** macOS uses native `CoreGraphics` (`CGPDFDocument`, zero temp files, bounded 16-page texture cache); Linux uses `pdftoppm` when installed; Windows opens in Text mode (plus `Open` button for system PDF viewer).
- **Documents, Spreadsheets, and Archives (`src/docs.rs`):**
  - **Text documents:** `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, plus legacy/Apple formats (`.doc`, `.ppt`, `.pages`, `.key`) with macOS QuickLook previews when available.
  - **Spreadsheets:** Multi-sheet interactive tables for `.xlsx`, `.xlsm`, `.ods`, `.csv`, and `.tsv` with sheet tabs and bounded row/column parsing.
  - **Archives:** Pure-Rust ZIP central-directory listing (file count, directory count, compressed/uncompressed sizes) with decompression limits.
- **Audio and Video Player (`src/media.rs`):**
  - Always loads **paused** (`Play/Pause`, `-10s` / `+10s`, seek bar, `Mute`, and `0..100%` volume slider).
  - **macOS:** Native `AVFoundation` playback with live inline video frame rendering.
  - **Linux:** `mpv` over JSON IPC when installed.
  - **Windows:** Native Win32 `winmm.dll` MCI audio playback (inline audio formats supported by Windows codecs, plus `Open` button for external video playback).
- **Images and Code/Text:** Images up to 40 MB (decoded and resized in background with dimension/allocation limits); text, code, and logs read up to 64 KB with NUL-byte binary rejection.

### Measured Performance (`AArch64 NEON Assembly`)

Run `./target/release/vektor --bench` on your hardware to benchmark locally:

| Benchmark | Result |
|---|---|
| Exact name search (`minec`) across 1,000,000 entries | `4.32 ms` (`4324 us`) |
| Full parallel scan of home directory (`774,035` entries) | `1.93 s` (`1932 ms`) |

### Download / Prebuilt Releases

Prebuilt packages are published on [GitHub Releases](https://github.com/Quorx0028/vektor/releases):
- **macOS (Apple Silicon):** download `vektor-v*-macos-arm64.dmg` (or `.zip`) and copy `Vektor.app` into `/Applications`.
- **Windows (x86_64):** download `vektor-v*-windows-x86_64-setup.exe` (or portable `.zip`).
- **Linux (x86_64):** download `vektor-v*-linux-x86_64.tar.gz` and run `./install_default.sh`.

### Build from Source

Prerequisites: Rust toolchain (`rustc` / `cargo`, edition 2024).

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo test
cargo build --release
```

Linux build dependencies (Debian/Ubuntu):

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

Optional runtime tools on Linux: `mpv` (inline audio playback controls) and `poppler-utils` (`pdftoppm` / `pdfinfo` for PDF page rendering).

### OS Integration

- **macOS:** `./integrations/macos/bundle_app.sh` packages `target/release/Vektor.app` and `vektor-v<version>-macos-arm64.dmg`.
- **Linux:** `./integrations/linux/install_default.sh` installs `vektor` to `~/.local/bin` and sets it as default handler for `inode/directory` via `xdg-mime`.
- **Windows:** `integrations/windows/register_context.reg` adds an **Open in Vektor** entry to Explorer folder context menus.

### Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Space` | Toggle Quick Preview |
| `Ctrl/Cmd + \` | Toggle Split View |
| `Arrow Up / Down` | Move file selection |
| `Arrow Left / Right`, `PageUp / PageDown` | Previous / Next PDF page (when PDF preview is open) |
| `Ctrl/Cmd + Wheel` | Zoom PDF page in Quick Preview |
| `Ctrl/Cmd + Z` | Undo last rename |
| `Ctrl/Cmd + F` | Focus search bar |
| `Ctrl/Cmd + L` | Edit path manually (`~/...`) |
| `Ctrl/Cmd + T` / `Ctrl/Cmd + W` | New tab / Close tab |
| `Ctrl/Cmd + H` or `Ctrl/Cmd + .` | Toggle hidden files and folders |
| `Ctrl/Cmd + C` / `X` / `V` | Copy / Cut / Paste |
| `Ctrl/Cmd + Shift + N` | New folder |
| `F2` | Rename selected item |
| `Backspace` | Go to parent folder |
| `Delete` / `Shift + Delete` | Move to Trash / Delete permanently |
| `F5` or `Ctrl/Cmd + R` | Refresh current folder |
| `Escape` | Clear search / Close preview or dialog |

### Project Structure

```text
src/
  asm/
    aarch64_match.s   # AArch64 NEON 16-byte SIMD ASCII CI matcher
    x86_64_match.s    # x86_64 SSE2 16-byte SIMD ASCII CI matcher (SysV + Win64)
    mod.rs            # FFI bindings, scalar fallback, oracle tests
  docs.rs             # Pure-Rust ZIP/Office/CSV/PDF text & ToUnicode CMap parser + QuickLook helper
  drives.rs           # Mounted volumes and OS standard folders
  fs_ops.rs           # Directory read, hidden metadata, trash/delete, recursive copy with depth guard
  indexer.rs          # Parallel BFS indexer, binary cache (VKTRIDX1), notify watcher
  jobs.rs             # Background async jobs (copy/move/delete/dir read/properties)
  media.rs            # Cross-platform paused media player (AVFoundation / mpv IPC / Windows MCI)
  pdf.rs              # Interactive PDF Book engine (CoreGraphics / pdftoppm / bounded page cache)
  preview.rs          # Preview orchestrator with cancellation, thread caps, and metadata inspection
  search.rs           # Query parser (^prefix, globs, exact/substring) and ranking
  settings.rs         # Persistent JSON settings (theme, language, roots, pinned folders)
  ui/
    app.rs            # Main egui interface (tabs, Split View, lists/tiles, Quick Preview, dialogs)
    icons.rs          # Procedural vector file/UI icons
    theme.rs          # Light and Dark color palettes
```

### License

MIT License — see [LICENSE](LICENSE).

---

## Русский

**Vektor** — лёгкий кроссплатформенный файловый менеджер на **Rust + Assembly (SIMD)** для macOS, Windows и Linux. Создан как прямая повседневная замена стандартным проводникам (Finder в macOS, Проводник в Windows, файловые менеджеры Linux) ради скорости работы, предсказуемого поиска по именам и удобного управления файлами.

### Как всё устроено

#### 1. Индексатор и слежение за изменениями (`src/indexer.rs`)
- **Многопоточное сканирование:** обход выбранных дисков в ширину на `rayon` с интернированием путей папок, чтобы миллион записей занимал минимум оперативной памяти. Системные псевдо-ФС (`/System/Volumes`, `/proc`, `/sys`, `/dev`, `/run`, `$Recycle.Bin` и т. д.) пропускаются, но реальные скрытые файлы и папки (`.git`, `.config`, `AppData`, `~/Library` и др.) индексируются.
- **Кэш на диске:** индекс сохраняется в `index.bin` (формат `VKTRIDX1` с проверкой заголовка и лимитов при чтении), поэтому повторные запуски стартуют с готовым индексом.
- **Живое обновление:** после запуска `notify` (`FSEvents` на macOS, `ReadDirectoryChangesW` на Windows, `inotify` на Linux) точечно добавляет, обновляет и удаляет пути в индексе при изменении файлов на диске.

#### 2. Точный поиск по имени на Assembly (SIMD) (`src/search.rs`, `src/asm/`)
- **Только по именам:** поиск проверяет имена файлов и папок — содержимое файлов не сканируется, посторонние «похожие» совпадения не подмешиваются.
- **Ядра SIMD:** регистронезависимый поиск подстроки выполняется блоками по 16 байт:
  - **AArch64 NEON** (`src/asm/aarch64_match.s`) на Apple Silicon и ARM64;
  - **x86_64 SSE2** (`src/asm/x86_64_match.s`) на Windows (Win64 ABI), Linux и Intel Mac (System V ABI);
  - **Скалярный fallback на Rust** для прочих архитектур и для Unicode / кириллицы.
- **Порядок ранжирования:** `Точное совпадение -> Начало имени -> Начало после точки -> Граница слова -> Подстрока`.
- **Синтаксис строки поиска:**
  - `report` — находит `report`, `report_2026.pdf`, `.report_cache`, `annual_report.xlsx`
  - `^report` — строгое совпадение с начала имени
  - `*.pdf` или `notes_*.md` — поиск по маске и расширению
- **Фильтры:** переключатель области (`Везде` по всему индексу / `В папке`) и типа (`Все` / `Файлы` / `Папки`), в настройках можно отдельно включать или скрывать скрытые файлы в списке и в поиске.

#### 3. Работа с файлами и интерфейс (`src/ui/app.rs`, `src/fs_ops.rs`, `src/jobs.rs`)
- **Навигация:** вкладки (`Ctrl/Cmd + T` / `W`), двухпанельный режим Split View (`Ctrl/Cmd + \`) с подсветкой активной панели, кликабельные «хлебные крошки» и ручной ввод пути (`Ctrl/Cmd + L`, поддерживается `~/`), экран `Главная` с закреплёнными папками, стандартными каталогами и полосками занятого места на дисках.
- **Панель инструментов:** переключатели `Скрытые`, `Расширения`, `Папки сверху`, `Список / Плитка`, `2 панели`, `Превью` и сортировка по клику на заголовки колонок (`Имя`, `Размер`, `Изменён`, `Тип`).
- **Фоновые операции:** копирование (`Ctrl/Cmd + C`), вырезание (`Ctrl/Cmd + X`), вставка (`Ctrl/Cmd + V`), удаление в корзину (`Delete`) и безвозвратное удаление (`Shift + Delete`) выполняются в фоне с прогрессом и отменой (при отмене копирования неполные файлы сразу удаляются).
- **Безопасность:** проверка имён при создании/переименовании (запрет разделителей пути, `..`, NUL и зарезервированных имён Windows), откат переименования (`Ctrl/Cmd + Z`), защита системных каталогов ОС от удаления, ограничение глубины рекурсии при копировании (`512` уровней).

#### 4. Быстрый предпросмотр по `Пробелу` (`src/preview.rs`, `src/pdf.rs`, `src/docs.rs`, `src/media.rs`)
Декодирование идёт в фоне с отменой при быстром перелистывании списка, лимитами памяти и очисткой временных файлов.

- **PDF-книга (`src/pdf.rs`):**
  - **Режим `Книга`:** постраничное чтение с кнопками `<` / `>` сверху и снизу под страницей, полем ввода номера страницы (`Enter`), ползунком перехода и клавишами `Left` / `Right` / `PageUp` / `PageDown`.
  - **Режим `Лента`:** все страницы выстроены вертикально — книгу можно листать вверх и вниз колесиком или тачпадом с автоматическим обновлением номера текущей страницы.
  - **Режим `Текст`:** извлечение текста средствами Rust с разбором `ToUnicode` CMap (включая кириллицу).
  - **Масштаб:** `55%–250%` кнопками `-` / `100%` / `+` или `Ctrl/Cmd + колесико`.
  - **Рендер по ОС:** на macOS — нативный `CoreGraphics` (в памяти, без мусора в `/tmp`, кэш до `16` страниц и потолок `2 000` страниц); на Linux — через `pdftoppm` (если установлен); на Windows — текстовый просмотр + кнопка системного открытия.
- **Офисные документы и архивы (`src/docs.rs`):**
  - Word (`.docx`, `.odt`), PowerPoint (`.pptx`, `.odp`), `.rtf`, интерактивные многостраничные таблицы Excel/Calc/CSV (`.xlsx`, `.xlsm`, `.ods`, `.csv`, `.tsv`), список содержимого `.zip` с подсчётом файлов/размеров без распаковки на диск, а также QuickLook-миниатюры на macOS для `.doc`, `.xls`, `.ppt`, `.pages`, `.numbers`, `.key`.
- **Аудио и видео (`src/media.rs`):**
  - Открывается **на паузе**; управление: `Play/Pause`, `-10s` / `+10s`, ползунок перемотки, `Mute` и ползунок громкости `0–100%`.
  - **macOS:** нативный `AVFoundation` (звук + видеокадры прямо в панели превью).
  - **Linux:** `mpv` по JSON IPC (если установлен в системе).
  - **Windows:** звук через Win32 `winmm.dll` MCI (поддерживаемые кодеками ОС форматы) + кнопка внешнего запуска `Open` для видео.
- **Картинки и текст:** изображения до 40 МБ (масштабируются в фоне), код/логи/текст до 64 КБ (бинарные файлы с нулевыми байтами отсекаются).

### Замеры скорости (`AArch64 NEON Assembly`)

Проверить производительность на своём устройстве можно командой `./target/release/vektor --bench`:

| Тест | Результат |
|---|---|
| Поиск по имени (`minec`) среди 1,000,000 записей | `4.32 мс` (`4324 мкс`) |
| Полная параллельная индексация домашней папки (`774,035` объектов) | `1.93 с` (`1932 мс`) |

### Готовые сборки

Готовые установщики и архивы публикуются в [GitHub Releases](https://github.com/Quorx0028/vektor/releases):
- **macOS (Apple Silicon):** `vektor-v*-macos-arm64.dmg` (или `.zip`) — перетащите `Vektor.app` в `Applications`.
- **Windows (x86_64):** установщик `vektor-v*-windows-x86_64-setup.exe` (или портативный `.zip`).
- **Linux (x86_64):** `vektor-v*-linux-x86_64.tar.gz` — установка через `./install_default.sh`.

### Сборка из исходников

Требуется установленный Rust (`rustc` / `cargo`, edition 2024):

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo test
cargo build --release
```

Зависимости сборки на Linux (Debian/Ubuntu):

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

Дополнительно для предпросмотра на Linux: `mpv` (управление аудио) и `poppler-utils` (`pdftoppm` / `pdfinfo` для рендера страниц PDF).

### Интеграция в систему

- **macOS:** `./integrations/macos/bundle_app.sh` собирает `target/release/Vektor.app` и `.dmg`.
- **Linux:** `./integrations/linux/install_default.sh` ставит бинарник в `~/.local/bin` и назначает обработчиком папок (`inode/directory`) через `xdg-mime`.
- **Windows:** `integrations/windows/register_context.reg` добавляет пункт «Open in Vektor» в контекстное меню папок Проводника.

### Горячие клавиши

| Клавиши | Действие |
|---|---|
| `Пробел` | Быстрый предпросмотр файла или папки |
| `Ctrl/Cmd + \` | Двухпанельный режим (Split View) |
| `Стрелка Вверх / Вниз` | Перемещение по списку (обновляет превью) |
| `Стрелка Влево / Вправо`, `PageUp / PageDown` | Листание страниц PDF назад / вперёд |
| `Ctrl/Cmd + колесико` | Масштаб страницы PDF |
| `Ctrl/Cmd + Z` | Отменить последнее переименование |
| `Ctrl/Cmd + F` | Перейти в строку поиска |
| `Ctrl/Cmd + L` | Ручной ввод пути (поддерживает `~/...`) |
| `Ctrl/Cmd + T` / `Ctrl/Cmd + W` | Открыть / закрыть вкладку |
| `Ctrl/Cmd + H` или `Ctrl/Cmd + .` | Показать / скрыть скрытые файлы |
| `Ctrl/Cmd + C` / `X` / `V` | Копировать / вырезать / вставить |
| `Ctrl/Cmd + Shift + N` | Создать папку |
| `F2` | Переименовать выбранный объект |
| `Backspace` | Перейти в родительскую папку |
| `Delete` / `Shift + Delete` | В корзину / удалить навсегда |
| `F5` или `Ctrl/Cmd + R` | Обновить текущую папку |
| `Escape` | Очистить поиск / закрыть превью или окно |

### Лицензия

MIT License — см. файл [LICENSE](LICENSE).
