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

<br/>

<img src="assets/showcase-workspace.svg" alt="Vektor v0.4.0 Workspace Preview" width="880" />

<br/>

<img src="assets/showcase-themes.svg" alt="Vektor v0.4.0 Customization and Hardening" width="880" />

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
- **Polish:** folder/file icons in the ZIP preview list, draggable (and still centered) modals, and a fix so a second paste after a failed cut can't duplicate files.
- **Hardening from a fresh audit:** hostile tar.gz headers are capped while browsing, encrypted entries are size-cross-checked against the archive's own records, and symlink guards are re-checked right before writing.

### What's New in v0.3.9

- **Eject & inspect disks:** right-click any drive (sidebar or Home) for **Eject** or **Properties** — name, mount point, filesystem, capacity, used/free space, removable. Eject now runs on a background thread, so the UI never freezes (`diskutil` on macOS, `eject`/`umount` on Linux, a shell verb with a real completion check on Windows).
- **No more frozen panes:** a corrupt archive that crashed the listing parser no longer leaves a panel stuck on "Loading…" forever — the panic guard now wraps every directory and archive read.
- **TAR-bomb protection:** tar/tar.gz extraction checks free disk space while it streams (stopping before the disk fills) and rolls back partial files on any failure.
- **Security hardening:** protected system paths are matched case-insensitively (no `/USERS` bypass on macOS), Windows "Open with" refuses to fall back to the current directory (closing a binary-planting vector), and a rename race no longer turns into silent duplicates.
- **Updater reliability:** installing an update can no longer be raced by a concurrent check that wipes the staged payload mid-install.
- **Leaks & hangs fixed:** macOS app icons no longer leak their bitmap on every fetch, PDF rendering survives a document-open panic, the file index recovers its flags after a crash, and Linux clipboard reads can't hang the UI on a stuck clipboard owner.

### What's New in v0.3.7

- **Fix empty-space right-click menu:** the "New folder / New file" menu now actually opens when you right-click empty space in a folder — below the file list, between tiles, in the gaps between rows, and inside empty folders. The v0.3.6 implementation allocated the click-catcher behind the scroll area, off-screen, so nothing was ever hit.
- **Hardened auto-update:** the staged update payload is re-verified (SHA-256 over the whole bundle, including its internals) right before install, and the updater state lock now survives poisoned locks instead of silently disabling future update checks.
- **Archive hardening:** ZIP/TAR browsing is DoS-resistant (rejected unsafe-path entries now count toward the browse limit), duplicate names are de-duplicated in O(1) instead of O(n²), and entry CRC-32 checksums are verified — corrupted archives surface as errors instead of plausible-but-wrong content.
- **Safer cut & paste:** Cut moves are pre-validated up front (protected system paths, folder-pasted-into-itself), so a move can no longer abort halfway; batch rename previews the exact trimmed name that will be written to disk.
- **Indexer reliability:** watcher events arriving during a rescan are buffered and re-applied after the index swap, eliminating phantom search hits and missing files.
- **UI fixes:** toggling split view no longer leaves a stuck marquee selection; arrow keys leave a multi-selection from its edge instead of bouncing inside it; folder previews inside archives stage entries before reading.

### What's New in v0.3.6

- **Create folder/file from empty space:** right-click on empty space in any folder view and choose "New folder" or "New file" from the context menu — works in both List and Tiles view modes.
- **Fix auto-update archive extraction (macOS):** the downloaded update file is named `update.part` with no extension, but the extractor tried to detect the format from the file extension, so it always failed on macOS. The format is now detected from the download URL instead, so auto-update can actually unpack and install updates.
- **Fix data loss on shelf Cut moves:** items are no longer removed from the Drop Shelf before the asynchronous move completes.
- **Fix settings loss on Windows:** the old `settings.json` is moved aside (`settings.json.old`) before the new file is put in place.
- **Fix macOS `.dmg` auto-update extraction:** failures are now reported loudly instead of being silently swallowed.

### What's New in v0.3.3

- **Drop Shelf durability:** Settings are now written atomically with `fsync` + parent-dir sync, and a `settings.json.bak` last-known-good copy is kept so the shelf (and all settings) survive hard crashes, force-quits, and OS reboots.
- **Sidebar context menu:** Right-click any standard folder (Documents, Downloads, etc.) in the sidebar and pin/unpin it to Favorites without opening it first.
- **Folder preview contents:** Previewing a folder now lists its contents (names, sizes, icons, up to 300 items).
- **Settings hardening:** Durable atomic settings writes with backup recovery across all platforms.
- **Auto-update extractor fix (macOS):** `.zip` extracted with `ditto` plus `unzip` fallback; `.dmg` mounted via `hdiutil`.

### What's New in v0.3.0

- **Persistent Drop Shelf:** Shelf items and open state save atomically on every edit and exit — surviving app restarts and OS reboots.
- **Graceful Ejected Drive Recovery:** Ejecting a USB stick, external volume, or `.dmg` (including open archives and background tabs) refreshes drives and falls back cleanly to **Home** or the nearest available parent instead of showing a raw OS error.
- **Gradient & RGB Accents:** Static two-color **Gradient** and smooth **RGB** accents with HSV/Hex color picker and automatic text contrast clamping.
- **Security Audit & 269 Tests:** Hardened against FIFO blocking (`O_NONBLOCK`), `/tmp` races (`0o700` private temp dirs), Zip Slip / TAR bombs / UTF-8 panics, and cyclic rename swaps.

### Core Capabilities

<table>
<tr>
<td width="50%" valign="top">

#### Assembly SIMD Search
- Compact `VKTRIDX2` binary index + live FS watcher
- AArch64 NEON & x86_64 SSE2 kernels (`find_ascii_ci`)
- Filename, glob, filter DSL, and full-text content search

</td>
<td width="50%" valign="top">

#### Dual-Pane Workspace
- Tabs & side-by-side Split View (<kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>\</kbd>)
- Persistent side **Drop Shelf** with 1-click `.zip` packing
- Colored folders preserved across moves and renames

</td>
</tr>
<tr>
<td width="50%" valign="top">

#### Quick Preview (<kbd>Space</kbd>)
- **PDF:** Book, continuous Scroll, and Text modes with zoom
- **Docs:** `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`
- **Code & Media:** syntax highlighting, hex dump, paused audio/video

</td>
<td width="50%" valign="top">

#### Archives & Batch Tools
- Browse `.zip`, `.tar`, `.tar.gz`/`.tgz` like folders + Zip64
- Batch rename (`{name}`, `{n}`) with <kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Z</kbd> undo
- Background folder size scanner & native OS drag-and-drop

</td>
</tr>
<tr>
<td width="50%" valign="top">

#### UI & Ergonomics
- Tile icons `24–72 px`, name truncation `12–64 chars`
- Row density, compact toolbar, `128 px` mipmapped OS icons
- Opt-in async photo & video thumbnails

</td>
<td width="50%" valign="top">

#### 25 Languages & Privacy
- Fluent (`.ftl`) with CLDR plurals + CJK system font fallback
- Non-blocking `O_NONBLOCK` I/O & isolated temp directories
- Zero telemetry, zero ads, zero cloud upsells

</td>
</tr>
</table>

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
├── archive.rs    # ZIP / Zip64 / TAR / TAR.GZ browsing, extraction, compression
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
- **Мелочи:** иконки папок/файлов в списке ZIP-превью, перетаскиваемые (и по-прежнему по центру) модалки, фикс: второй Cmd+V после неудачного вырезания больше не дублирует файлы.
- **Усиление из свежего аудита:** лимит на враждебные заголовки tar.gz при просмотре, сверка размера зашифрованных записей с данными архива, повторная проверка symlink прямо перед записью.

### Что нового в v0.3.9

- **Извлечение и свойства дисков:** ПКМ по любому диску (в сайдбаре или в «Главная») — **Извлечь** или **Свойства**: имя, точка монтирования, файловая система, объём, занято/свободно, съёмный. Извлечение теперь идёт в фоновом потоке — UI не зависает (`diskutil` на macOS, `eject`/`umount` на Linux, верб оболочки с проверкой результата на Windows).
- **Панели больше не виснут:** повреждённый архив, ронявший парсер списка, больше не оставляет панель в бесконечном «Loading…» — защита от паник теперь оборачивает все чтения каталогов и архивов.
- **Защита от TAR-bomb:** распаковка tar/tar.gz проверяет свободное место на лету (останавливается, прежде чем диск заполнится) и откатывает частичные файлы при любой ошибке.
- **Усиление безопасности:** защищённые системные пути сверяются без учёта регистра (обхода через `/USERS` на macOS больше нет), Windows «Open with» отказывается падать в текущую директорию (закрыт вектор подмены бинарника), а гонка rename больше не плодит тихие дубликаты.
- **Надёжность апдейтера:** установку обновления больше не может сорвать параллельная проверка, стирающая staged-payload посреди установки.
- **Фиксы утечек и зависаний:** macOS-иконки приложений больше не утекают bitmap при каждой загрузке, рендер PDF переживает панику открытия документа, файловый индекс восстанавливает флаги после краша, а чтение буфера обмена на Linux не вешает UI при зависшем владельце.

### Что нового в v0.3.7

- **Исправлено ПКМ по пустому месту:** меню «Создать папку / Создать файл» теперь реально открывается по правому клику по пустому месту в папке — под списком файлов, между плитками, в зазорах между строками и внутри пустых папок. В v0.3.6 обработчик кликов.allocировался за пределами видимой области, поэтому мимо него никогда ничего не попадало.
- **Усилено автообновление:** пакет обновления перепроверяется (SHA-256 по всему бандлу, включая внутренности) прямо перед установкой, а блокировка состояния апдейтера переживает «отравленные» блокировки вместо тихой отключения всех проверок обновлений.
- **Защита архивов:** просмотр ZIP/TAR устойчив к DoS (отклонённые записи с небезопасными путями теперь учитываются в лимите просмотра), дубликаты имён проверяются за O(1) вместо O(n²), контрольные суммы CRC-32 записей проверяются — повреждённые архивы показывают ошибку вместо правдоподобного, но неверного содержимого.
- **Безопасные вырезание и вставка:** Cut-операции проверяются заранее (защищённые системные пути, папка в саму себя), поэтому перемещение больше не может оборваться на середине; пакетное переименование показывает точное обрезанное имя, которое будет записано на диск.
- **Надёжный индексатор:** события файлового наблюдателя, пришедшие во время пересканирования, буферизуются и применяются после подмены индекса — фантомные результаты поиска и пропавшие файлы исчезли.
- **Исправления UI:** переключение split-вида больше не оставляет «залипшее» выделение рамкой; стрелки выходят из мультивыделения с его края, а не прыгают внутри него; превью папок внутри архивов сначала извлекает записи.

### Что нового в v0.3.6

- **Создание папки/файла из пустого места:** правый клик на пустом месте в любой папке — контекстное меню "Новая папка" / "Новый файл" — работает в режимах списка и плиток.
- **Исправление извлечения архива автообновления (macOS):** загруженный файл обновления называется `update.part` без расширения, а экстрактор пытался определить формат по расширению файла, поэтому всегда падал на macOS. Формат теперь определяется по URL скачивания, поэтому автообновление может распаковать и установить обновление.
- **Исправление потери данных при перемещении с полки:** элементы больше не удаляются с полки до завершения асинхронного перемещения.
- **Исправление потери настроек на Windows:** старый `settings.json` перемещается в `settings.json.old` перед записью нового файла.
- **Исправление извлечения `.dmg` при автообновлении на macOS:** ошибки теперь сообщаются явно.

### Что нового в v0.3.3

- **Надёжность полки:** настройки пишутся атомарно с `fsync`, плюс резервная копия `settings.json.bak` — переживает аварийный выход и перезагрузку ОС.
- **Контекстное меню сайдбара:** ПКМ на стандартную папку (Документы, Загрузки и др.) — закрепить/открепить в Избранном.
- **Превью папок:** список содержимого (имена, размеры, иконки, до 300 элементов).
- **Исправление автообновления (macOS):** `.zip` с GitHub Releases теперь распаковывается через `ditto` без `-k`, плюс fallback на `unzip`. `.dmg` монтируется через `hdiutil`.

### Что нового в v0.3.0

- **Постоянная полка (Drop Shelf):** список файлов на полке и её состояние атомарно сохраняются на диск при каждом изменении и при выходе — всё остаётся на месте после перезапуска и перезагрузки ОС.
- **Умный выход с извлечённых дисков:** при извлечении флешки, внешнего диска или `.dmg` (включая открытые архивы и фоновые вкладки) Vektor обновляет список дисков и спокойно возвращает на **Главную** или в ближайшую доступную папку вместо пустого экрана с ошибкой ОС.
- **Градиентные и RGB-акценты:** добавлены статичный **двухцветный градиент** и плавный **RGB-режим** с HSV/Hex-палитрой и автоматической контрастностью текста.
- **Аудит и 270 тестов:** защита от зависаний на FIFO (`O_NONBLOCK`), гонок в `/tmp` (приватные `0o700` temp-каталоги), Zip Slip / TAR-бомб / UTF-8 паник и потерь при циклических переименованиях.

### Основные возможности

<table>
<tr>
<td width="50%" valign="top">

#### Поиск на Assembly SIMD
- Компактный бинарный индекс `VKTRIDX2` + фоновый FS watcher
- Ядра AArch64 NEON и x86_64 SSE2 (`find_ascii_ci`)
- Поиск по имени, маскам, фильтрам и тексту внутри файлов

</td>
<td width="50%" valign="top">

#### Двухпанельное пространство
- Вкладки и две панели рядом (<kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>\</kbd>)
- Постоянная боковая **полка Drop Shelf** со сжатием в `.zip`
- Цветные папки, сохраняющие цвет при переносе и переименовании

</td>
</tr>
<tr>
<td width="50%" valign="top">

#### Быстрый просмотр (<kbd>Пробел</kbd>)
- **PDF:** режим книги, лента или извлечённый текст с зумом
- **Офис:** `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`
- **Код и медиа:** подсветка синтаксиса, hex-дамп, аудио/видео на паузе

</td>
<td width="50%" valign="top">

#### Архивы и пакетные инструменты
- Просмотр `.zip`, `.tar`, `.tar.gz`/`.tgz` как папок + Zip64
- Пакетное переименование (`{name}`, `{n}`) с отменой <kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Z</kbd>
- Фоновый расчёт размеров папок и нативный Drag-and-Drop

</td>
</tr>
<tr>
<td width="50%" valign="top">

#### Интерфейс и эргономика
- Размер иконок в плитках `24–72 px`, длина имён `12–64` символов
- Плотность строк, компактная панель, чёткие OS-иконки `128 px`
- Опциональные асинхронные миниатюры для фото и видео

</td>
<td width="50%" valign="top">

#### 25 языков и приватность
- Fluent (`.ftl`) с правилами CLDR + автоподбор CJK-шрифтов
- Неблокирующее чтение `O_NONBLOCK` и изолированные temp-папки
- Ноль телеметрии, ноль рекламы, ноль облачных подписок

</td>
</tr>
</table>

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
├── archive.rs    # Просмотр, извлечение и создание ZIP / Zip64 / TAR / TAR.GZ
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
