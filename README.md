<div align="center">

<img src="VektorLogo.png" alt="Vektor" width="104" height="104" />

# Vektor `v0.4.0`

**Fast, quiet cross-platform file manager powered by pure Assembly SIMD search.**  
*Быстрый кроссплатформенный файловый менеджер с поиском на чистом Assembly SIMD.*

[![Release v0.4.0](https://img.shields.io/badge/release-v0.4.0-3b82f6?style=for-the-badge)](https://github.com/Quorx0028/vektor/releases/tag/v0.4.0)
[![Platforms](https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-475569?style=for-the-badge)](https://github.com/Quorx0028/vektor/releases/tag/v0.4.0)
[![Rust](https://img.shields.io/badge/Rust-2024-ea580c?style=for-the-badge)](https://www.rust-lang.org/)
[![Tests](https://img.shields.io/badge/tests-281%20passed-16a34a?style=for-the-badge)](#build-from-source)
[![i18n](https://img.shields.io/badge/i18n-25%20languages-8b5cf6?style=for-the-badge)](#english)
[![License: MIT](https://img.shields.io/badge/license-MIT-22c55e?style=for-the-badge)](LICENSE)

<br/>

**[English](#english)** &nbsp;·&nbsp; **[Русский](#%D1%80%D1%83%D1%81%D1%81%D0%BA%D0%B8%D0%B9)** &nbsp;·&nbsp; **[Download v0.4.0](https://github.com/Quorx0028/vektor/releases/tag/v0.4.0)**

</div>

---

## English

### Download v0.4.0

| Platform | Installer / Package | Portable / Notes |
|---|---|---|
| **macOS** (Apple Silicon) | [`vektor-v0.4.0-macos-arm64.dmg`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-macos-arm64.dmg) | [`vektor-v0.4.0-macos-arm64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-macos-arm64.zip) |
| **Windows** (`x86_64`) | [`vektor-v0.4.0-windows-x86_64-setup.exe`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-windows-x86_64-setup.exe) | [`vektor-v0.4.0-windows-x86_64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-windows-x86_64.zip) |
| **Linux** (`x86_64`) | [`vektor-v0.4.0-linux-x86_64.tar.gz`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-linux-x86_64.tar.gz) | Run `./install_default.sh` after extracting |

> [!TIP]
> The built-in updater verifies **HTTPS origin + SHA-256** before staging releases. Dev pre-releases are off by default and can be toggled in **Settings -> Updates**.

### What's New in v0.4.0

- **Password-protected archives (AES-256):** right-click any file or folder for **Compress to ZIP with password** — archives are encrypted with WinZIP AES-256. Opening or extracting an encrypted archive asks for the password (verified against the archive before anything is written); a wrong password rolls back cleanly. Locked archives can't be peeked at: double-click and spacebar preview report them as protected until you unlock them. Unlocked passwords stay in memory for the session only.
- **No more UI freezes on big archives:** previewing or quick-opening an entry inside a tar/tar.gz now stages on a background thread instead of walking the whole archive on the UI thread.
- **Safer extraction rollback:** a failed or cancelled extraction now only deletes the folders it actually created — pre-existing data in the destination folder is never touched.
- **Honest delete reporting:** batch delete/trash no longer stops at the first error — it continues and reports "Deleted X of Y; first error: …".
- **Copy path in Properties:** the path row has an explicit **Copy** button right next to it.
- **Polish:** folder/file icons in the ZIP preview list, draggable (and still centered) dialogs, and a fix so a second paste after a failed cut can't duplicate files.
- **Hardening from a fresh audit:** hostile tar.gz headers are capped while browsing, encrypted entries are size-cross-checked against the archive's own records, and symlink guards are re-checked right before writing.

### What Vektor Does

Vektor is a dual-pane file manager for macOS, Windows, and Linux. Everything below ships in v0.4.0.

#### Workspace & Navigation

- Two independent panes side by side (split view), plus multiple tabs with per-tab navigation history.
- Sidebar with drives, standard folders (Documents, Downloads, …), and pin-able Favorites; folder colors survive moves and renames.
- List and Tiles view modes: row density, icon sizes 24–72 px, name truncation 12–64 characters, hidden-file toggle.
- Breadcrumbs and an editable address bar; sorting by name/size/type/date with a folders-first option.
- Selection: click, Ctrl/Cmd-click, Shift ranges, rubber-band marquee, select all.
- Background folder-size scanning and on-demand properties, with cancellable progress.

#### File Operations

- Copy, move (cut & paste), duplicate, and delete (Trash or permanent), with native OS clipboard interop on all three platforms.
- Batch rename with `{name}` / `{n}` patterns, case transforms, live preview, and Ctrl/Cmd+Z undo.
- New folder / new file from the empty-space context menu; Properties dialogs for files and disks (path with one-click **Copy**, type, size, timestamps, permissions; drive capacity, filesystem, eject).
- Open with the system default app, a chosen app, or an app picker; open a terminal at the current folder; reveal any file in the system file manager.
- Every long or destructive operation runs as a cancellable background job with progress, per-item error reporting, and automatic rollback where it matters.

#### Instant Search (Assembly SIMD)

- A compact `VKTRIDX2` binary index built by a parallel scanner and kept fresh by a live filesystem watcher.
- Matching kernels written in AArch64 NEON and x86_64 SSE2 Assembly — case-insensitive substring search runs at memory speed.
- Query DSL: plain substrings (ranked exact → prefix → contains), `^prefix`, `*.glob`, `ext:jpg,png`, `size:>50mb`, `date:today|7d|24h|YYYY-MM-DD`, and `in:"text"` full-text search with matching-line snippets.
- The index survives crashes (flags are restored on load), and watcher events arriving mid-rescan are buffered and re-applied.

#### Quick Preview (Space)

- PDF: Book, continuous Scroll, and extracted Text modes with zoom, rendered on worker threads (CoreGraphics on macOS, pdftoppm elsewhere).
- Office documents: `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`/`.tsv`.
- Code & text: syntax highlighting, Markdown rendering, hex dump.
- Images, audio, and video with opt-in asynchronous thumbnails (LRU + bounded GPU texture cache) and paused media playback (AVFoundation / Win32 MCI / mpv).
- Folders preview as content lists; ZIP archives preview as entry lists with real file-type icons; password-protected archives show a "protected" notice until unlocked.

#### Archives

- Browse `.zip` (including Zip64), `.tar`, and `.tar.gz`/`.tgz` like ordinary folders; extract single entries or whole archives, to a subfolder or in place.
- Compress to ZIP with Deflate, optionally password-protected with WinZIP AES-256. Encrypted archives ask for the password before opening or extracting; the password is verified against the archive, never stored on disk, and kept in memory only for the session.
- Hardened extraction: zip-slip path sanitization, symlink refusal, CRC-32 verification, per-entry (256 GB) and total (2 TB) size caps, entry-count limits, destination disk-space budgets, TAR-bomb streaming checks, clobber avoidance, and rollback that deletes only what the run created.
- Hostile archives are neutralized: unsafe-path entries count toward browse limits, tar.gz headers are capped, and corrupted data surfaces as errors instead of plausible-but-wrong content.

#### Drives & Volumes

- Drive list with capacity bars, filesystem types, and eject support that runs off the UI thread (`diskutil` on macOS, `eject`/`umount` on Linux, a shell verb with a real completion check on Windows).
- Ejecting a volume that is open in a pane recovers gracefully: drives refresh and the view falls back to Home or the nearest available parent.

#### Drop Shelf

- A persistent side shelf for staging files: drag items in, pack them to `.zip` in one click, and the shelf survives restarts and reboots (atomic writes with backup recovery).

#### Customization & Interface

- Light/dark/system themes, accent color presets, static two-color gradients and smooth RGB accents with an HSV/Hex picker and automatic text-contrast clamping.
- Native OS file-type icons (128 px, mipmapped cache) plus a built-in vector icon set; draggable dialogs that open centered.
- Full keyboard control (shortcut table below), notification toasts, and cancellable progress everywhere.

#### Languages & Privacy

- 25 interface languages via Fluent (`.ftl`) with CLDR plural rules and automatic CJK font fallback; a parity test guarantees no key is ever missing in any language.
- Zero telemetry, zero ads, zero cloud upsells. Private `0o700` temp directories, non-blocking `O_NONBLOCK` opens, and protected-system-path guards are built in.

#### Auto-update

- GitHub Releases-based updates over HTTPS with SHA-256 verification of the whole staged bundle before install, a last-known-good settings backup, and a stable/dev channel switch (dev off by default).

### Architecture

```mermaid
flowchart LR
    UI["egui UI (app.rs / theme.rs / icons.rs)"] --> Nav["FS, Archives & Drives (fs_ops / archive / drives)"]
    UI --> Search["Instant Search (search.rs)"]
    Search --> Index["VKTRIDX2 Index + FS Watcher (indexer.rs)"]
    Index --> SIMD["Assembly SIMD: AArch64 NEON / x86_64 SSE2"]
    UI --> Preview["Quick Preview (preview / pdf / docs / syntax / media / thumbs)"]
    UI --> State["Persistent State (settings.rs + Drop Shelf)"]
    UI --> Updater["HTTPS + SHA-256 Updater (updater.rs)"]
```

<details>
<summary><b>Search Filters</b> &nbsp;·&nbsp; <b>Keyboard Shortcuts</b> &nbsp;·&nbsp; <b>Project Layout</b> &nbsp;·&nbsp; <b>Build from Source</b></summary>

#### Search Filters

| Query | Behavior |
|---|---|
| `report` | Substring match ranked by exact -> prefix -> contains |
| `^report` | Filename starts strictly with `report` |
| `*.pdf` or `ext:jpg,png` | Glob pattern or extension list |
| `size:>50mb` / `size:<10kb` | File size filter (`b`, `kb`, `mb`, `gb`, `tb`) |
| `date:today` / `date:7d` / `date:24h` | Modified within timeframe (or `YYYY-MM-DD`) |
| `in:"TODO"` | Full-text content search with matching line snippet |

#### Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| <kbd>Space</kbd> | Toggle Quick Preview |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>\</kbd> | Toggle Split View |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>T</kbd> / <kbd>W</kbd> | New tab / Close tab |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>F</kbd> / <kbd>L</kbd> | Focus search / Edit path |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>C</kbd> / <kbd>X</kbd> / <kbd>V</kbd> | Copy / Cut / Paste |
| <kbd>F2</kbd> / <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Single or batch rename / Undo rename |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>Shift</kbd> + <kbd>N</kbd> | New folder |
| <kbd>Delete</kbd> / <kbd>Shift</kbd>+<kbd>Delete</kbd> | Move to Trash / Delete permanently |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>H</kbd> or <kbd>.</kbd> | Show / hide hidden files |

#### Project Layout

```text
src/
├── asm/          # AArch64 NEON & x86_64 SSE2 kernels (find_ascii_ci, has_non_ascii, has_nul, BGRA->RGBA)
├── ui/           # App shell (app.rs), vector icons (icons.rs), theme & gradient engine (theme.rs)
├── archive.rs    # ZIP / Zip64 / TAR / TAR.GZ browsing, extraction, compression, AES-256 passwords
├── dnd.rs        # Native macOS / Windows COM / Linux drag-and-drop & clipboard
├── docs.rs       # DOCX, ODT, PPTX, ODP, RTF, XLSX, ODS, CSV/TSV & PDF text extraction
├── drives.rs     # Cross-platform volume discovery, byte formatting, disk space checks
├── fs_ops.rs     # Directory reading, batch rename/undo, copy/move/trash, O_NONBLOCK opens
├── i18n.rs       # Fluent (.ftl) parser, CLDR plural rules, 25 languages
├── indexer.rs    # Parallel filesystem scanner, VKTRIDX2 cache, notify watcher
├── jobs.rs       # Background copy/move/delete/compress/extract & folder size workers
├── media.rs      # AVFoundation / Win32 MCI / Linux mpv audio & video playback
├── os_icons.rs   # Native OS file-type icon fetcher with bounded GPU texture cache
├── pdf.rs        # Multi-threaded PDF page renderer (CoreGraphics / pdftoppm)
├── preview.rs    # Quick Preview orchestration & bounded RGBA texture decoding
├── search.rs     # Query DSL parser, incremental candidate narrowing, content search
├── settings.rs   # JSON settings, Drop Shelf persistence, folder colors, channel preferences
├── syntax.rs     # Tokenizer, Markdown renderer, hex dump formatter
├── thumbs.rs     # Opt-in async photo/video thumbnail worker with LRU cache
└── updater.rs    # GitHub Releases updater with HTTPS + SHA-256 verification
```

#### Build from Source

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Debian/Ubuntu dependencies:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

</details>

---

## Русский

### Скачать v0.4.0

| Платформа | Установщик / Архив | Портативная версия |
|---|---|---|
| **macOS** (Apple Silicon) | [`vektor-v0.4.0-macos-arm64.dmg`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-macos-arm64.dmg) | [`vektor-v0.4.0-macos-arm64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-macos-arm64.zip) |
| **Windows** (`x86_64`) | [`vektor-v0.4.0-windows-x86_64-setup.exe`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-windows-x86_64-setup.exe) | [`vektor-v0.4.0-windows-x86_64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-windows-x86_64.zip) |
| **Linux** (`x86_64`) | [`vektor-v0.4.0-linux-x86_64.tar.gz`](https://github.com/Quorx0028/vektor/releases/download/v0.4.0/vektor-v0.4.0-linux-x86_64.tar.gz) | `./install_default.sh` внутри архива |

> [!TIP]
> Встроенный апдейтер проверяет **домен HTTPS + SHA-256** перед установкой обновлений. Экспериментальный канал `-dev` выключен по умолчанию и включается в **Настройки -> Обновления**.

### Что нового в v0.4.0

- **Архивы с паролем (AES-256):** ПКМ по любому файлу или папке — **Сжать в ZIP с паролем...**, архивы шифруются WinZIP AES-256. Открытие и извлечение запароленного архива запрашивают пароль (проверяется по архиву до записи на диск); при неверном пароле всё откатывается. Заглянуть в запароленный архив без пароля не получится: двойной клик и превью пробелом показывают, что архив защищён, пока не введён пароль. Пароль хранится только в памяти до закрытия приложения.
- **UI больше не зависает на больших архивах:** превью и быстрое открытие записи внутри tar/tar.gz выполняется в фоновом потоке, а не обходом всего архива в UI-потоке.
- **Безопасный откат извлечения:** сбой или отмена извлечения удаляет только те папки, которые были созданы этим извлечением — уже существовавшие данные в папке назначения не трогаются.
- **Честное сообщение об удалении:** пакетное удаление/корзина не останавливается на первой ошибке — продолжает и пишет «Удалено X из Y; первая ошибка: …».
- **Копировать путь в свойствах:** рядом с путём появилась явная кнопка **Копировать**.
- **Мелочи:** иконки папок/файлов в списке ZIP-превью, перетаскиваемые (и по-прежнему по центру) диалоги, фикс: второй Cmd+V после неудачного вырезания больше не дублирует файлы.
- **Усиление из свежего аудита:** лимит на враждебные заголовки tar.gz при просмотре, сверка размера зашифрованных записей с данными архива, повторная проверка symlink прямо перед записью.

### Что умеет Vektor

Vektor — двухпанельный файловый менеджер для macOS, Windows и Linux. Всё перечисленное входит в v0.4.0.

#### Рабочая область и навигация

- Две независимые панели рядом (split view) и несколько вкладок с собственной историей навигации.
- Сайдбар с дисками, стандартными папками (Документы, Загрузки, …) и закрепляемыми папками «Избранное»; цвета папок сохраняются при переносе и переименовании.
- Режимы списка и плиток: плотность строк, размер иконок 24–72 px, усечение имён 12–64 символа, переключатель скрытых файлов.
- Хлебные крошки и редактируемая строка пути; сортировка по имени/размеру/типу/дате с опцией «папки выше».
- Выделение: клик, клик с Ctrl/Cmd, диапазоны по Shift, выделение рамкой, «выделить всё».
- Фоновый подсчёт размеров папок и свойства по запросу — с отменяемым прогрессом.

#### Файловые операции

- Копирование, перемещение (вырезать/вставить), дублирование и удаление (в корзину или безвозвратно) с нативным буфером обмена ОС на всех трёх платформах.
- Пакетное переименование с шаблонами `{name}` / `{n}`, преобразованием регистра, живым предпросмотром и отменой Ctrl/Cmd+Z.
- «Новая папка» / «Новый файл» из контекстного меню по пустому месту; диалоги свойств файла и диска (путь с кнопкой **Копировать** в один клик, тип, размер, даты, права; объём диска, файловая система, извлечение).
- Открытие системным приложением, выбранным приложением или через выбор приложения; терминал в текущей папке; показать файл в системном файловом менеджере.
- Каждая длительная или опасная операция — фоновая задача с прогрессом, отменой, отчётом по каждому элементу и откатом там, где это важно.

#### Мгновенный поиск (Assembly SIMD)

- Компактный бинарный индекс `VKTRIDX2`, который строит параллельный сканер и поддерживает в актуальном состоянии живой наблюдатель за файловой системой.
- Ядра сопоставления на Assembly AArch64 NEON и x86_64 SSE2 — регистронезависимый поиск подстрок идёт на скорости памяти.
- Язык запросов: обычные подстроки (ранжирование точное → префикс → вхождение), `^префикс`, `*.маска`, `ext:jpg,png`, `size:>50mb`, `date:today|7d|24h|YYYY-MM-DD` и `in:"текст"` — поиск внутри файлов со сниппетами найденных строк.
- Индекс переживает сбои (флаги восстанавливаются при загрузке), а события наблюдателя, пришедшие во время пересканирования, буферизуются и применяются после него.

#### Быстрый просмотр (Пробел)

- PDF: режимы книги, непрерывной ленты и извлечённого текста с зумом; рендер на рабочих потоках (CoreGraphics на macOS, pdftoppm на остальных).
- Офисные документы: `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`/`.tsv`.
- Код и текст: подсветка синтаксиса, рендер Markdown, hex-дамп.
- Изображения, аудио и видео с опциональными асинхронными миниатюрами (LRU-кэш и ограниченный GPU-кэш текстур) и паузой воспроизведения (AVFoundation / Win32 MCI / mpv).
- Папки превью показывает списком содержимое; ZIP-архивы — список записей с настоящими иконками типов файлов; запароленные архивы показывают отметку «защищён паролем», пока не разблокированы.

#### Архивы

- Просмотр `.zip` (включая Zip64), `.tar` и `.tar.gz`/`.tgz` как обычных папок; извлечение отдельных записей и архивов целиком — в подпапку или на место.
- Сжатие в ZIP с Deflate и опциональной защитой паролем WinZIP AES-256. Зашифрованный архив запрашивает пароль перед открытием или извлечением; пароль проверяется по самому архиву, никогда не сохраняется на диск и живёт в памяти только до конца сессии.
- Усиленное извлечение: санитизация путей от zip-slip, отказ от symlink, проверка CRC-32, лимиты на запись (256 ГБ) и на весь архив (2 ТБ), лимиты числа записей, бюджет свободного места на диске назначения, потоковая проверка TAR-бомб, отсутствие перезаписи существующих имён и откат, удаляющий только то, что создал сам запуск.
- Враждебные архивы нейтрализуются: записи с небезопасными путями учитываются в лимитах просмотра, заголовки tar.gz ограничены, а повреждённые данные показывают ошибку вместо правдоподобного, но неверного содержимого.

#### Диски и тома

- Список дисков с полосами заполнения, типами файловых систем и извлечением вне UI-потока (`diskutil` на macOS, `eject`/`umount` на Linux, верб оболочки с проверкой завершения на Windows).
- Если извлечь том, открытый в панели, Vektor спокойно восстанавливается: список дисков обновляется, а вид возвращается на «Главную» или в ближайшую доступную папку.

#### Полка Drop Shelf

- Постоянная боковая полка для «припарковки» файлов: перетащи элементы, упакуй в `.zip` одним кликом — и полка переживает перезапуски и перезагрузки (атомарная запись с резервной копией).

#### Настройка и интерфейс

- Светлая/тёмная/системная темы, пресеты акцентов, статичные двухцветные градиенты и плавные RGB-акценты с HSV/Hex-палитрой и автоматическим контролем контраста текста.
- Нативные иконки типов файлов ОС (128 px, mipmapped-кэш) плюс встроенный набор векторных иконок; перетаскиваемые диалоги, открытые по центру.
- Полное управление с клавиатуры (таблица ниже), уведомления и отменяемый прогресс для всех длительных задач.

#### Языки и приватность

- 25 языков интерфейса на Fluent (`.ftl`) с правилами CLDR и автоматическим подбором CJK-шрифтов; parity-тест гарантирует, что ни один ключ не потеряется ни в одном языке.
- Ноль телеметрии, ноль рекламы, ноль облачных подписок. Приватные temp-каталоги `0o700`, неблокирующие открытия `O_NONBLOCK` и защита системных путей — встроены.

#### Автообновление

- Обновления через GitHub Releases по HTTPS с проверкой SHA-256 всего staged-бандла перед установкой, резервной копией последних рабочих настроек и переключателем каналов stable/dev (dev выключен по умолчанию).

### Архитектура

```mermaid
flowchart LR
    UI["egui UI (app.rs / theme.rs / icons.rs)"] --> Nav["ФС, архивы и диски (fs_ops / archive / drives)"]
    UI --> Search["Мгновенный поиск (search.rs)"]
    Search --> Index["Индекс VKTRIDX2 + FS Watcher (indexer.rs)"]
    Index --> SIMD["Assembly SIMD: AArch64 NEON / x86_64 SSE2"]
    UI --> Preview["Превью (preview / pdf / docs / syntax / media / thumbs)"]
    UI --> State["Постоянное состояние (settings.rs + Drop Shelf)"]
    UI --> Updater["Апдейтер HTTPS + SHA-256 (updater.rs)"]
```

<details>
<summary><b>Фильтры поиска</b> &nbsp;·&nbsp; <b>Горячие клавиши</b> &nbsp;·&nbsp; <b>Структура проекта</b> &nbsp;·&nbsp; <b>Сборка из исходников</b></summary>

#### Фильтры поиска

| Запрос | Что делает |
|---|---|
| `report` | Поиск по подстроке (ранжирование: точное -> префикс -> вхождение) |
| `^report` | Имя начинается строго с `report` |
| `*.pdf` или `ext:jpg,png` | Маска или список расширений |
| `size:>50mb` / `size:<10kb` | Размер файла (`b`, `kb`, `mb`, `gb`, `tb`) |
| `date:today` / `date:7d` / `date:24h` | Дата изменения (или `YYYY-MM-DD`) |
| `in:"TODO"` | Поиск текста внутри файлов с предпросмотром строки |

#### Горячие клавиши

| Клавиши | Действие |
|---|---|
| <kbd>Пробел</kbd> | Открыть / закрыть быстрый просмотр |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>\</kbd> | Включить / выключить две панели рядом |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>T</kbd> / <kbd>W</kbd> | Новая вкладка / закрыть вкладку |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>F</kbd> / <kbd>L</kbd> | Поиск / ввод пути |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>C</kbd> / <kbd>X</kbd> / <kbd>V</kbd> | Копировать / вырезать / вставить |
| <kbd>F2</kbd> / <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Переименовать (один или группу) / отменить |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>Shift</kbd> + <kbd>N</kbd> | Новая папка |
| <kbd>Delete</kbd> / <kbd>Shift</kbd>+<kbd>Delete</kbd> | В корзину / удалить навсегда |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd> + <kbd>H</kbd> или <kbd>.</kbd> | Показать / скрыть скрытые файлы |

#### Структура проекта

```text
src/
├── asm/          # Ядра AArch64 NEON и x86_64 SSE2 (find_ascii_ci, has_non_ascii, has_nul, BGRA->RGBA)
├── ui/           # Оболочка приложения (app.rs), векторные иконки (icons.rs), темы и градиенты (theme.rs)
├── archive.rs    # Просмотр, извлечение и создание ZIP / Zip64 / TAR / TAR.GZ, пароли AES-256
├── dnd.rs        # Нативный Drag-and-Drop и буфер обмена (macOS / Windows COM / Linux)
├── docs.rs       # Парсинг DOCX, ODT, PPTX, ODP, RTF, XLSX, ODS, CSV/TSV и текста PDF
├── drives.rs     # Список дисков, форматирование размеров, проверка свободного места
├── fs_ops.rs     # Чтение каталогов, пакетное переименование/откат, копирование, O_NONBLOCK
├── i18n.rs       # Парсер Fluent (.ftl), правила CLDR и 25 языков
├── indexer.rs    # Параллельный сканер ФС, бинарный кэш VKTRIDX2 и FS watcher
├── jobs.rs       # Фоновые задачи копирования, переноса, удаления, сжатия и размеров папок
├── media.rs      # Воспроизведение аудио/видео (AVFoundation / Win32 MCI / Linux mpv)
├── os_icons.rs   # Системные иконки типов файлов с ограниченным GPU-кэшем
├── pdf.rs        # Многопоточный рендерер страниц PDF (CoreGraphics / pdftoppm)
├── preview.rs    # Оркестрация быстрого просмотра и безопасная загрузка текстур
├── search.rs     # Парсер поисковых фильтров, сужение кандидатов и поиск внутри файлов
├── settings.rs   # Настройки JSON, сохранение Drop Shelf, цвета папок и канал обновлений
├── syntax.rs     # Подсветка синтаксиса, рендер Markdown и hex-дамп
├── thumbs.rs     # Опциональные миниатюры фото/видео с LRU-кэшем
└── updater.rs    # Обновление через GitHub Releases с проверкой HTTPS и SHA-256
```

#### Сборка из исходников

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Зависимости для Debian/Ubuntu:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

</details>

---

<div align="center">

MIT License — see [LICENSE](LICENSE)

</div>
