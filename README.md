<div align="center">

<img src="VektorLogo.png" alt="Vektor" width="104" height="104" />

# Vektor `v0.3.0`

**Быстрый кроссплатформенный файловый менеджер с поиском на чистом Assembly SIMD.**  
*Fast cross-platform desktop file manager powered by pure Assembly SIMD search.*

[![Release v0.3.0](https://img.shields.io/badge/release-v0.3.0-3b82f6?style=for-the-badge)](https://github.com/Quorx0028/vektor/releases/tag/v0.3.0)
[![Platforms](https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-475569?style=for-the-badge)](https://github.com/Quorx0028/vektor/releases/tag/v0.3.0)
[![Tests](https://img.shields.io/badge/tests-269%20passed-16a34a?style=for-the-badge)](#%D1%81%D0%B1%D0%BE%D1%80%D0%BA%D0%B0-%D0%B8%D0%B7-%D0%B8%D1%81%D1%85%D0%BE%D0%B4%D0%BD%D0%B8%D0%BA%D0%BE%D0%B2)
[![Languages](https://img.shields.io/badge/i18n-25%20languages-8b5cf6?style=for-the-badge)](#%D1%80%D1%83%D1%81%D1%81%D0%BA%D0%B8%D0%B9)
[![MIT](https://img.shields.io/badge/license-MIT-22c55e?style=for-the-badge)](LICENSE)

[Скачать v0.3.0](#%D1%81%D0%BA%D0%B0%D1%87%D0%B0%D1%82%D1%8C-v030) · [Что нового](#%D1%87%D1%82%D0%BE-%D0%BD%D0%BE%D0%B2%D0%BE%D0%B3%D0%BE-%D0%B2-v030) · [Архитектура](#%D0%B0%D1%80%D1%85%D0%B8%D1%82%D0%B5%D0%BA%D1%82%D1%83%D1%80%D0%B0) · [English](#english)

</div>

---

## Русский

### Скачать v0.3.0

| Платформа | Установщик / Архив | Портативная версия |
|---|---|---|
| **macOS** (Apple Silicon) | [`vektor-v0.3.0-macos-arm64.dmg`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-macos-arm64.dmg) | [`vektor-v0.3.0-macos-arm64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-macos-arm64.zip) |
| **Windows** (`x86_64`) | [`vektor-v0.3.0-windows-x86_64-setup.exe`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-windows-x86_64-setup.exe) | [`vektor-v0.3.0-windows-x86_64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-windows-x86_64.zip) |
| **Linux** (`x86_64`) | [`vektor-v0.3.0-linux-x86_64.tar.gz`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-linux-x86_64.tar.gz) | `./install_default.sh` внутри архива |

> Встроенный апдейтер проверяет релизы на GitHub с верификацией **HTTPS + SHA-256**. Канал `-dev` выключен по умолчанию и включается в **Настройки -> Обновления**.

---

### Что нового в v0.3.0

- **Постоянная полка (Drop Shelf):** список файлов на полке и её состояние сохраняются на диск при каждом изменении и при выходе — всё остаётся на месте после перезапуска и перезагрузки ОС.
- **Умный выход с извлечённых дисков:** при извлечении флешки, внешнего диска или `.dmg` (включая открытые архивы и фоновые вкладки) Vektor обновляет список дисков и спокойно возвращает на **Главную** или в ближайшую доступную папку вместо пустого экрана с ошибкой ОС.
- **Акцентные темы:** добавлены статичный **двухцветный градиент** и плавный **RGB-режим** с автоматической контрастностью текста и HSV/Hex-палитрой.
- **Аудит и тесты:** проведена полная проверка безопасности и надёжности (`O_NONBLOCK` против FIFO-зависаний, приватные `0o700` temp-каталоги, защита от Zip Slip / TAR-бомб / UTF-8 паник, двухфазный откат переименований), покрытие доведено до **269 unit-тестов**.

---

### Главные возможности

<table>
<tr>
<td width="50%" valign="top">

**Поиск на Assembly SIMD**
- Бинарный индекс `VKTRIDX2` + фоновый FS watcher
- Ядра AArch64 NEON и x86_64 SSE2 (`find_ascii_ci`)
- Поиск по имени, шаблонам и содержимому файлов

</td>
<td width="50%" valign="top">

**Рабочее пространство**
- Вкладки, две панели рядом (`Ctrl/Cmd + \`)
- Постоянная боковая полка Drop Shelf (`.zip` в 1 клик)
- Цветные папки (цвет переносится при move/rename)

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Быстрый просмотр (`Пробел`)**
- **PDF:** книга, лента или текст с поиском и зумом
- **Офис:** `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`
- **Код и медиа:** подсветка синтаксиса, hex-дамп, аудио/видео (всегда на паузе)

</td>
<td width="50%" valign="top">

**Архивы и массовые операции**
- Просмотр `.zip`, `.tar`, `.tar.gz`/`.tgz` как папок + Zip64
- Пакетное переименование (`{name}`, `{n}`) с отменой `Ctrl/Cmd + Z`
- Фоновый подсчёт размеров подпапок и нативный Drag-and-Drop

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Тонкая настройка UI**
- Размер иконок в плитках (`24–72 px`) и длина имён (`12–64`)
- Плотность строк, компактная панель, чёткие OS-иконки (`128 px`)
- Опциональные миниатюры для фото и видео

</td>
<td width="50%" valign="top">

**25 языков и надёжность**
- Fluent (`.ftl`) с правилами CLDR + автоподбор CJK-шрифтов
- Zero-blocking I/O (`O_NONBLOCK`) и изоляция временных папок
- Ноль телеметрии, ноль рекламы

</td>
</tr>
</table>

---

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

---

### Справочник (раскрывается по клику)

<details>
<summary><b>Фильтры поиска</b> — <code>^prefix</code>, <code>ext:</code>, <code>size:</code>, <code>date:</code>, <code>in:</code></summary>

| Запрос | Описание |
|---|---|
| `report` | Поиск по подстроке (ранжирование: точное -> префикс -> вхождение) |
| `^report` | Имя начинается строго с `report` |
| `*.pdf` или `ext:jpg,png` | Маска или список расширений |
| `size:>50mb` / `size:<10kb` | Размер файла (`b`, `kb`, `mb`, `gb`, `tb`) |
| `date:today` / `date:7d` / `date:24h` | Дата изменения (или `YYYY-MM-DD`) |
| `in:"TODO"` | Поиск текста внутри файлов с предпросмотром строки |

</details>

<details>
<summary><b>Горячие клавиши</b> — основные комбинации</summary>

| Клавиши | Действие |
|---|---|
| `Пробел` | Быстрый просмотр |
| `Ctrl/Cmd + \` | Две панели рядом |
| `Ctrl/Cmd + T` / `W` | Новая вкладка / закрыть вкладку |
| `Ctrl/Cmd + F` / `L` | Поиск / строка пути |
| `Ctrl/Cmd + C` / `X` / `V` | Копировать / вырезать / вставить |
| `F2` / `Ctrl/Cmd + Z` | Переименовать (один или группу) / отменить |
| `Ctrl/Cmd + Shift + N` | Новая папка |
| `Delete` / `Shift + Delete` | В корзину / удалить навсегда |
| `Ctrl/Cmd + H` или `Ctrl/Cmd + .` | Скрытые файлы |

</details>

<details id="сборка-из-исходников">
<summary><b>Сборка из исходников</b> — Rust 2024 + тесты</summary>

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Для Ubuntu/Debian дополнительно:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

</details>

---

## English

### Download v0.3.0

| Platform | Installer / Package | Portable / Notes |
|---|---|---|
| **macOS** (Apple Silicon) | [`vektor-v0.3.0-macos-arm64.dmg`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-macos-arm64.dmg) | [`vektor-v0.3.0-macos-arm64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-macos-arm64.zip) |
| **Windows** (`x86_64`) | [`vektor-v0.3.0-windows-x86_64-setup.exe`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-windows-x86_64-setup.exe) | [`vektor-v0.3.0-windows-x86_64.zip`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-windows-x86_64.zip) |
| **Linux** (`x86_64`) | [`vektor-v0.3.0-linux-x86_64.tar.gz`](https://github.com/Quorx0028/vektor/releases/download/v0.3.0/vektor-v0.3.0-linux-x86_64.tar.gz) | Run `./install_default.sh` after extracting |

> Built-in auto-updater verifies **HTTPS + SHA-256** before staging updates. Dev pre-releases are opt-in under **Settings -> Updates**.

---

### What's New in v0.3.0

- **Persistent Drop Shelf:** Shelf items and open state are persisted atomically to disk on every edit and exit — surviving app restarts and OS reboots.
- **Graceful Ejected Drive Recovery:** Ejecting a USB stick, external volume, or `.dmg` (even while browsing inside an archive or background tab) refreshes drives and falls back cleanly to **Home** or the nearest available parent instead of leaving an OS error message.
- **Gradient & RGB Accents:** Static two-color **Gradient** and smooth **RGB** theme modes with automatic foreground contrast clamping and HSV/Hex picker.
- **Security Audit & Test Suite:** Non-blocking file opens (`O_NONBLOCK`) against FIFO hangs, private `0o700` temp subdirs, Zip Slip / TAR-bomb / UTF-8 panic hardening, two-phase cyclic rename undo, and **269 passing unit tests**.

---

### Highlights

<table>
<tr>
<td width="50%" valign="top">

**Assembly SIMD Search**
- Compact `VKTRIDX2` binary index + live FS watcher
- AArch64 NEON & x86_64 SSE2 kernels (`find_ascii_ci`)
- Filename, glob, filter DSL, and full-text content search

</td>
<td width="50%" valign="top">

**Fast Dual-Pane Workspace**
- Tabs & side-by-side Split View (`Ctrl/Cmd + \`)
- Persistent side Drop Shelf with 1-click `.zip` packing
- Colored folders that survive moves and renames

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Quick Preview (`Space`)**
- **PDF:** Book, continuous Scroll, and Text modes with zoom
- **Docs:** `.docx`, `.odt`, `.pptx`, `.odp`, `.rtf`, `.xlsx`, `.ods`, `.csv`
- **Code & Media:** syntax highlighting, hex dump, paused audio/video

</td>
<td width="50%" valign="top">

**Archives & Batch Tools**
- Browse `.zip`, `.tar`, `.tar.gz`/`.tgz` as folders + Zip64
- Batch rename (`{name}`, `{n}`) with `Ctrl/Cmd + Z` undo
- Background folder size scanner & native OS drag-and-drop

</td>
</tr>
</table>

---

### Quick Reference

<details>
<summary><b>Search Filters</b> &nbsp;|&nbsp; <b>Keyboard Shortcuts</b> &nbsp;|&nbsp; <b>Project Layout</b> &nbsp;|&nbsp; <b>Build from Source</b></summary>

#### Search Filters
- `^report` — prefix match
- `*.pdf` / `ext:jpg,png` — glob or extension list
- `size:>50mb` — file size (`b`, `kb`, `mb`, `gb`, `tb`)
- `date:today` / `date:7d` / `date:24h` — modified timeframe (or `YYYY-MM-DD`)
- `in:"TODO"` — content search with line snippet

#### Keyboard Shortcuts
`Space` Quick Preview · `Ctrl/Cmd + \` Split View · `Ctrl/Cmd + T/W` Tabs · `Ctrl/Cmd + F` Search · `Ctrl/Cmd + L` Path · `F2` Rename · `Ctrl/Cmd + Z` Undo Rename · `Ctrl/Cmd + Shift + N` New Folder · `Delete` / `Shift+Delete` Trash / Delete · `Ctrl/Cmd + H` Hidden Files

#### Project Layout
```text
src/
├── asm/          # AArch64 NEON & x86_64 SSE2 kernels
├── ui/           # app.rs, icons.rs, theme.rs
├── archive.rs    # ZIP / Zip64 / TAR / TAR.GZ
├── dnd.rs        # Native macOS / Windows COM / Linux DnD & clipboard
├── docs.rs       # DOCX / ODT / PPTX / ODP / RTF / XLSX / ODS / CSV / PDF text
├── drives.rs     # Cross-platform volume discovery & disk-space checks
├── fs_ops.rs     # Directory reading, batch rename/undo, copy/move, O_NONBLOCK
├── i18n.rs       # Fluent (.ftl) parser, CLDR plurals, 25 languages
├── indexer.rs    # Parallel scanner, VKTRIDX2 cache, notify watcher
├── jobs.rs       # Background copy/move/delete/compress/extract workers
├── media.rs      # AVFoundation / Win32 MCI / Linux mpv playback
├── os_icons.rs   # Native OS file-type icon cache
├── pdf.rs        # CoreGraphics / pdftoppm page renderer
├── preview.rs    # Quick Preview orchestration
├── search.rs     # Query DSL & content scanner
├── settings.rs   # Settings, Drop Shelf persistence, folder colors
├── syntax.rs     # Syntax highlighter, Markdown, hex dump
├── thumbs.rs     # Opt-in thumbnail worker with LRU cache
└── updater.rs    # GitHub Releases updater with HTTPS + SHA-256
```

#### Build from Source
```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```
Debian/Ubuntu dependencies: `sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev`

</details>

### License

MIT — see [LICENSE](LICENSE).
