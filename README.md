<div align="center">

<img src="VektorLogo.png" alt="Vektor Logo" width="96" height="96" />

# Vektor

**A fast, quiet, cross-platform desktop file manager with pure Assembly SIMD search.**

[![Release](https://img.shields.io/github/v/release/Quorx0028/vektor?style=flat-square&color=3b82f6)](https://github.com/Quorx0028/vektor/releases)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-64748b?style=flat-square)](https://github.com/Quorx0028/vektor/releases)
[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-ea580c?style=flat-square)](https://www.rust-lang.org/)
[![Tests](https://img.shields.io/badge/tests-269%20passing-16a34a?style=flat-square)](#%D1%81%D0%B1%D0%BE%D1%80%D0%BA%D0%B0-%D0%B8%D0%B7-%D0%B8%D1%81%D1%85%D0%BE%D0%B4%D0%BD%D0%B8%D0%BA%D0%BE%D0%B2)
[![Languages](https://img.shields.io/badge/i18n-25%20languages-8b5cf6?style=flat-square)](#%D0%BA%D0%B0%D1%81%D1%82%D0%BE%D0%BC%D0%B8%D0%B7%D0%B0%D1%86%D0%B8%D1%8F-%D0%B8-%D0%BA%D0%BE%D0%BC%D1%84%D0%BE%D1%80%D1%82)
[![License: MIT](https://img.shields.io/badge/license-MIT-22c55e?style=flat-square)](LICENSE)

[Русский](#%D1%80%D1%83%D1%81%D1%81%D0%BA%D0%B8%D0%B9) · [English](#english)

</div>

---

## Русский

- [Зачем создан Vektor](#%D0%B7%D0%B0%D1%87%D0%B5%D0%BC-%D1%81%D0%BE%D0%B7%D0%B4%D0%B0%D0%BD-vektor)
- [Ключевые возможности](#%D0%BA%D0%BB%D1%8E%D1%87%D0%B5%D0%B2%D1%8B%D0%B5-%D0%B2%D0%BE%D0%B7%D0%BC%D0%BE%D0%B6%D0%BD%D0%BE%D1%81%D1%82%D0%B8)
- [Кастомизация и комфорт](#%D0%BA%D0%B0%D1%81%D1%82%D0%BE%D0%BC%D0%B8%D0%B7%D0%B0%D1%86%D0%B8%D1%8F-%D0%B8-%D0%BA%D0%BE%D0%BC%D1%84%D0%BE%D1%80%D1%82)
- [Фильтры поиска](#%D1%84%D0%B8%D0%BB%D1%8C%D1%82%D1%80%D1%8B-%D0%BF%D0%BE%D0%B8%D1%81%D0%BA%D0%B0)
- [Горячие клавиши](#%D0%B3%D0%BE%D1%80%D1%8F%D1%87%D0%B8%D0%B5-%D0%BA%D0%BB%D0%B0%D0%B2%D0%B8%D1%88%D0%B8)
- [Архитектура и безопасность](#%D0%B0%D1%80%D1%85%D0%B8%D1%82%D0%B5%D0%BA%D1%82%D1%83%D1%80%D0%B0-%D0%B8-%D0%B1%D0%B5%D0%B7%D0%BE%D0%BF%D0%B0%D1%81%D0%BD%D0%BE%D1%81%D1%82%D1%8C)
- [Установка и обновления](#%D1%83%D1%81%D1%82%D0%B0%D0%BD%D0%BE%D0%B2%D0%BA%D0%B0-%D0%B8-%D0%BE%D0%B1%D0%BD%D0%BE%D0%B2%D0%BB%D0%B5%D0%BD%D0%B8%D1%8F)
- [Сборка из исходников](#%D1%81%D0%B1%D0%BE%D1%80%D0%BA%D0%B0-%D0%B8%D0%B7-%D0%B8%D1%81%D1%85%D0%BE%D0%B4%D0%BD%D0%B8%D0%BA%D0%BE%D0%B2)

### Зачем создан Vektor

Стандартные файловые менеджеры на macOS, Windows и Linux часто либо медленно ищут по диску, либо перегружены лишними экранами, либо не умеют базовых вещей без сторонних утилит: открыть архив как папку, быстро пролистать PDF или Excel, удобно сравнить две директории рядом, собрать файлы из пяти папок и отправить одной пачкой.

**Цель проекта** — быстрый, спокойный и предсказуемый файловый менеджер на каждый день: без рекламы, телеметрии, облачных навязываний и тормозов.

### Ключевые возможности

- **Мгновенный поиск с Assembly SIMD.** Vektor строит компактный бинарный индекс (`VKTRIDX2`), хранит имена в единой арене и обновляет дерево в фоне через FS watcher. Регистронезависимый поиск использует SIMD-ядра на AArch64 NEON и x86_64 SSE2 (`find_ascii_ci`), находя совпадения среди сотен тысяч файлов за миллисекунды.
- **Две панели, вкладки и умная навигация.** Сплит-режим (`Ctrl/Cmd + \`), вкладки, история переходов `Назад`/`Вперёд` (включая боковые кнопки мыши), избранные папки и живой список дисков в сайдбаре. При извлечении флешки, внешнего диска или `.dmg` Vektor не оставляет «мёртвый» экран с ошибкой, а аккуратно возвращает на Главную (или в ближайшую доступную папку).
- **Постоянная боковая полка (Drop Shelf).** Выезжает при перетаскивании к правому краю или открывается с панели. Туда можно сбрасывать файлы из разных папок, перетаскивать пачкой в другие приложения, копировать/перемещать в текущую директорию или сразу паковать в `.zip`. **Содержимое полки сохраняется на диске** и переживает перезапуск программы и перезагрузку ОС.
- **Цветные папки.** Назначайте палитры или произвольный цвет выбранным папкам через контекстное меню — цвет отображается в списке, плитках, поиске и избранном и сохраняется при перемещении и переименовании.
- **Быстрый просмотр по `Пробелу`:**
  - **PDF:** режим книги (постранично), непрерывная лента или извлечённый текст с поиском и масштабом;
  - **Документы и таблицы:** `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`, `.tsv`;
  - **Код, логи и бинарники:** подсветка синтаксиса (Rust, Python, JS/TS, C/C++/Go/Java, JSON, TOML, YAML, Shell, HTML/XML, CSS, SQL, Markdown) и hex-дамп;
  - **Аудио и видео:** всегда открываются на паузе, с перемоткой и громкостью;
  - **Изображения:** встроенный просмотр с масштабированием и опциональными миниатюрами в списке/плитках.
- **Архивы как обычные папки.** Просмотр `.zip`, `.tar`, `.tar.gz`/`.tgz` прямо внутри вкладки, точечное или полное извлечение, а также создание `.zip` с поддержкой Zip64.
- **Пакетные операции и расчёт размеров.** Многофайловое переименование (`{name}`, `{n}`, замена, регистр) с двухфазным откатом циклических замен по `Ctrl/Cmd + Z`, фоновый подсчёт размеров подпапок, нативный Drag-and-Drop и буфер обмена с ОС.

### Кастомизация и комфорт

- **Темы и акценты:** светлая/тёмная тема, предустановленные цвета, HSV/Hex-палитра, плавный **двухцветный градиент** или анимированный **RGB-режим** с автоматической контрастностью текста.
- **Тонкая настройка сетки и иконок:** плотность строк (`Компактно` / `Обычно` / `Просторно`), компактная верхняя панель, размер иконок в плитках (`24–72 px`), длина отображаемых имён (`12–64` символов) и чёткие системные иконки типов файлов (`128 px` кэш с мипмапами).
- **25 языков интерфейса:** полноценные переводы на Fluent (`.ftl`) с корректными правилами множественных чисел CLDR и автоматическим подбором системных CJK/Unicode шрифтов.

### Фильтры поиска

| Запрос | Что делает |
|---|---|
| `report` | Поиск по подстроке в имени (ранжирование: точное совпадение -> префикс -> вхождение) |
| `^report` | Имя строго начинается с `report` |
| `*.pdf` или `ext:jpg,png` | Фильтр по шаблону или списку расширений |
| `size:>50mb` / `size:<10kb` | Фильтр по размеру файла (`b`, `kb`, `mb`, `gb`, `tb`) |
| `date:today` / `date:7d` / `date:24h` | Файлы, изменённые за указанный период (или `YYYY-MM-DD`) |
| `in:"TODO"` | Поиск текста внутри файлов с предпросмотром строки |

### Горячие клавиши

| Клавиши | Действие |
|---|---|
| `Пробел` | Открыть / закрыть быстрый просмотр |
| `Ctrl/Cmd + \` | Включить / выключить две панели рядом |
| `Ctrl/Cmd + T` / `W` | Новая вкладка / закрыть вкладку |
| `Ctrl/Cmd + F` | Фокус в строку поиска |
| `Ctrl/Cmd + L` | Выделить или ввести путь вручную |
| `Ctrl/Cmd + C` / `X` / `V` | Копировать / вырезать / вставить |
| `F2` | Переименовать (один файл или пакетно) |
| `Ctrl/Cmd + Z` | Отменить последнее переименование |
| `Ctrl/Cmd + Shift + N` | Создать новую папку |
| `Delete` / `Shift + Delete` | В корзину / удалить навсегда |
| `Ctrl/Cmd + H` или `Ctrl/Cmd + .` | Показать / скрыть скрытые файлы |

### Архитектура и безопасность

- **Zero-blocking I/O:** чтение файлов для поиска по содержимому, превью и копирования выполняется с `O_NONBLOCK` (+ `O_NOFOLLOW` там, где не нужны симлинки) и проверкой типа по дескриптору (`fstat`), чтобы named pipes (FIFO) или спецфайлы устройств не вешали поток.
- **Изолированные временные каталоги:** превью QuickLook/FFmpeg/pdftoppm работают во внутренних каталогах `0o700` без уязвимых гонок в общем `/tmp`.
- **Защита архивов и обновлений:** строгая санитизация путей против Zip Slip и `..`-обходов, отбрасывание симлинков при распаковке и архивации, защита от TAR-бомб и ZIP-бомб (проверка реального числа байт и CRC32), проверка переполнения свободного места диска перед записью, а также проверка домена/HTTPS/SHA-256 перед установкой обновлений.
- **Опциональный dev-канал:** стабильные релизы (`latest`) отделены от `-dev` сборок — подписка на экспериментальные dev-версии выключена по умолчанию и включается в «Настройках -> Обновления».

### Установка и обновления

Скачайте готовую сборку со страницы [GitHub Releases](https://github.com/Quorx0028/vektor/releases):
- **macOS (Apple Silicon):** `.dmg` — откройте образ и перетащите `Vektor.app` в `Applications`.
- **Windows (`x86_64`):** установщик `*-setup.exe` или портативный `.zip`.
- **Linux (`x86_64`):** архив `.tar.gz` — распакуйте и запустите `./install_default.sh`.

### Сборка из исходников

Требуется [Rust](https://rustup.rs/):

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Для Linux (Debian/Ubuntu) предварительно установите dev-пакеты XCB/GTK:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

---

## English

- [Why Vektor](#why-vektor)
- [Key Features](#key-features)
- [Customization & Ergonomics](#customization--ergonomics)
- [Search Query Filters](#search-query-filters)
- [Keyboard Shortcuts](#keyboard-shortcuts)
- [Architecture & Security](#architecture--security)
- [Project Layout](#project-layout)
- [Download & Install](#download--install)
- [Build from Source](#build-from-source)

### Why Vektor

Default OS file managers (macOS Finder, Windows File Explorer, Linux file managers) often struggle with everyday speed and workflow friction: disk-wide search lags, archives cannot be browsed in place, side-by-side folder work feels bolted on, and quick document/media inspection forces heavy external apps to launch.

**Vektor** is built to be fast, quiet, and dependable — zero ads, zero telemetry, zero cloud upsells.

### Key Features

- **Instant Assembly SIMD Search.** Vektor builds a compact binary index (`VKTRIDX2`) with an arena string table and keeps it synchronized in the background via a filesystem watcher. Case-insensitive matching runs on AArch64 NEON and x86_64 SSE2 assembly kernels (`find_ascii_ci`), searching hundreds of thousands of entries in milliseconds.
- **Tabs, Split View, & Resilient Navigation.** Side-by-side Split View (`Ctrl/Cmd + \`), multi-tab browsing, history navigation (`Back`/`Forward` + mouse side buttons), pinned Favorites, and live Drive monitoring. When a USB flash drive, external disk, or `.dmg` is ejected while open (including inside an archive or background tab), Vektor refreshes drives and smoothly falls back to Home or the nearest available parent instead of leaving an OS error screen.
- **Persistent Drop Shelf.** Pop it out from the toolbar or drag files to the right window edge to collect items across folders, drag them out as a single batch into external apps, copy/move to the active folder, or pack straight into `.zip`. **Shelf contents and open state persist across app restarts and OS reboots.**
- **Colored Folders.** Tag single or multiple folders with preset or custom colors from the context menu; colors carry across moves/renames and render in list view, tiles, search hits, and Favorites.
- **Built-in Quick Preview (`Space`):**
  - **PDF:** Book (page-by-page), continuous Scroll, or extracted Text modes with search and zoom;
  - **Documents & Spreadsheets:** `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`, `.tsv`;
  - **Code, Logs & Hex:** Syntax highlighting (Rust, Python, JS/TS, C/C++/Go/Java, JSON, TOML, YAML, Shell, HTML/XML, CSS, SQL, Markdown) and hex dump inspection;
  - **Audio & Video:** Always opens paused with scrub bar and volume controls;
  - **Images:** Built-in preview with optional opt-in thumbnails across list, tiles, and search.
- **Browse Archives Like Folders.** Navigate `.zip`, `.tar`, and `.tar.gz`/`.tgz` directly inside any pane, extract single entries or full archives, and create Zip64-capable `.zip` archives.
- **Batch Rename & Folder Sizes.** Multi-file renaming (`{name}`, `{n}`, find/replace, case transforms) with two-phase cyclic swap support and `Ctrl/Cmd + Z` undo, plus background subfolder size calculation.

### Customization & Ergonomics

- **Themes & Accents:** Light/Dark themes, curated presets, HSV/Hex picker, static **two-color Gradient**, or smooth **RGB** accent mode with automatic foreground contrast clamping.
- **Granular Layout Controls:** Row density (`Compact` / `Normal` / `Comfortable`), compact toolbar toggle, configurable tile icon size (`24–72 px`), display name truncation (`12–64 chars`), and crisp native OS file-type icons (`128 px` mipmapped cache).
- **25 Languages:** Full Fluent (`.ftl`) localization with CLDR plural rules and automatic CJK/Unicode system font fallback.

### Search Query Filters

| Query | Meaning |
|---|---|
| `report` | Substring match ranked by exact -> prefix -> contains |
| `^report` | Filename starts strictly with `report` |
| `*.pdf` or `ext:jpg,png` | Glob pattern or extension list |
| `size:>50mb` / `size:<10kb` | File size filter (`b`, `kb`, `mb`, `gb`, `tb`) |
| `date:today` / `date:7d` / `date:24h` | Modified within timeframe (or `YYYY-MM-DD`) |
| `in:"TODO"` | Full-text content search with matching line snippet |

### Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Space` | Toggle Quick Preview |
| `Ctrl/Cmd + \` | Toggle Split View |
| `Ctrl/Cmd + T` / `W` | New tab / Close tab |
| `Ctrl/Cmd + F` | Focus search |
| `Ctrl/Cmd + L` | Select / edit path |
| `Ctrl/Cmd + C` / `X` / `V` | Copy / Cut / Paste |
| `F2` | Rename (single or batch) |
| `Ctrl/Cmd + Z` | Undo last rename |
| `Ctrl/Cmd + Shift + N` | New folder |
| `Delete` / `Shift + Delete` | Move to Trash / Delete permanently |
| `Ctrl/Cmd + H` or `Ctrl/Cmd + .` | Show / hide hidden files |

### Architecture & Security

- **Non-blocking Regular File I/O:** Content search, previews, and recursive copies open files via `O_RDONLY | O_NONBLOCK` (+ `O_NOFOLLOW` where symlinks are disallowed) with `fstat` regular-file verification, preventing hangs on FIFOs/device nodes.
- **Private Temp Isolation:** Thumbnail and PDF/QuickLook helpers use private `0o700` subdirectories under `app_data_dir()/tmp` rather than shared `/tmp`.
- **Archive & Updater Hardening:** Path traversal (`Zip Slip`) sanitization, symlink skipping on archive extraction/compression, TAR/ZIP size-bomb guards and CRC32 checks, disk-space preflight checks, and strict HTTPS origin + SHA-256 verification for self-updates.
- **Stable vs. Dev Channel:** Stable releases (`latest`) are separated from `-dev` builds; opting into dev pre-releases is off by default under **Settings -> Updates**.

### Project Layout

```text
src/
├── asm/          # AArch64 NEON & x86_64 SSE2 kernels (find_ascii_ci, has_non_ascii, has_nul, BGRA->RGBA)
├── ui/           # App shell (app.rs), vector icons (icons.rs), theme & gradient engine (theme.rs)
├── archive.rs    # ZIP / Zip64 / TAR / TAR.GZ browsing, extraction, compression
├── dnd.rs        # Native macOS / Windows COM / Linux drag-and-drop & clipboard integration
├── docs.rs       # DOCX, ODT, PPTX, ODP, RTF, XLSX, ODS, CSV/TSV & PDF text extraction
├── drives.rs     # Cross-platform volume discovery, byte formatting, disk space checks
├── fs_ops.rs     # Directory reading, batch rename/undo, copy/move/trash, safe file opening
├── i18n.rs       # Fluent (.ftl) parser, CLDR plural rules, 25 locales
├── indexer.rs    # Parallel filesystem scanner, VKTRIDX2 binary cache, FS watcher
├── jobs.rs       # Background copy/move/delete/compress/extract & folder size workers
├── media.rs      # Native AVFoundation / Win32 MCI / Linux mpv audio & video playback
├── os_icons.rs   # Native OS file-type icon fetcher with bounded GPU texture cache
├── pdf.rs        # Multi-threaded PDF page renderer (CoreGraphics / pdftoppm)
├── preview.rs    # Quick Preview orchestration & bounded RGBA texture decoding
├── search.rs     # Query DSL parser, incremental candidate narrowing, content search
├── settings.rs   # JSON settings, Drop Shelf persistence, folder colors, channel preferences
├── syntax.rs     # Tokenizer, Markdown renderer, hex dump formatter
├── thumbs.rs     # Opt-in async photo/video thumbnail worker with LRU eviction
└── updater.rs    # GitHub Releases updater with HTTPS validation & SHA-256 verification
```

### Download & Install

Grab prebuilt binaries from [GitHub Releases](https://github.com/Quorx0028/vektor/releases):
- **macOS (Apple Silicon):** download `.dmg` and drag `Vektor.app` into `Applications`.
- **Windows (`x86_64`):** run `*-setup.exe` or extract the portable `.zip`.
- **Linux (`x86_64`):** extract `.tar.gz` and run `./install_default.sh`.

### Build from Source

Requires [Rust](https://rustup.rs/):

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

On Debian/Ubuntu Linux, install the required XCB/GTK headers first:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

### License

MIT — see [LICENSE](LICENSE).
