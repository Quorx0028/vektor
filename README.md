# Vektor

**A fast, clean desktop file manager for macOS, Windows, and Linux.**

[Русский](#русский) | [English](#english)

---

## Русский

### Зачем я начал делать Vektor

Я начал делать Vektor из-за повседневного раздражения от стандартных файловых менеджеров — Finder на macOS, Проводника в Windows и проводников на Linux. В них постоянно не хватает простых вещей в одном месте: поиск по всему диску думает минутами, архивы нельзя просматривать как обычные папки, две директории рядом открываются неудобно, а чтобы быстро посмотреть PDF, таблицу или видео, приходится ждать запуска отдельных программ.

**Цель проекта** — простой, быстрый и спокойный файловый менеджер на каждый день без рекламы, телеметрии и лишнего визуального шума.

### Как это работает (простыми словами)

- **Мгновенный поиск по всему компьютеру.** Vektor один раз быстро сканирует ваши диски, запоминает список файлов и дальше автоматически следит за изменениями на диске. Запрос находит нужный файл среди сотен тысяч объектов буквально за доли секунды.
- **Простой и понятный интерфейс.** Вкладки, две панели рядом (`Ctrl/Cmd + \`), избранные папки на главном экране, светлая/темная тема, выбор своего акцентного цвета и 25 языков интерфейса (включая русский, европейские и азиатские языки). Кликните один раз по строке пути сверху — весь путь сразу выделится для копирования.
- **Боковая полка для перетаскивания (Drop Shelf).** Удобно, когда нужно собрать файлы из нескольких разных папок: полка открывается кнопкой на панели или сама выезжает с правого края при перетаскивании. Накидайте туда нужных файлов, а потом перетащите всей пачкой в целевую папку, вставьте в один клик или сразу упакуйте в `.zip`.
- **Цветные папки.** Выделите одну или несколько папок и через контекстное меню задайте любой цвет из готовых пресетов или свой через палитру. Цвет виден в списке, плитках, поиске и избранном и сохраняется при переносе или переименовании.
- **Миниатюры для фото и видео.** При желании можно включить в «Настройках» (по умолчанию выключены) — Vektor будет в фоне показывать превью картинок и видеороликов в списке, плитках и результатах поиска.
- **Быстрый просмотр по `Пробелу`.** Можно сразу заглянуть внутрь файла, не открывая сторонние программы:
  - PDF — с переключением страниц «как книга», сплошной лентой или чистым текстом с зумом;
  - Документы и таблицы — Word, PowerPoint, RTF, Excel, ODS и CSV/TSV;
  - Картинки, код, текстовые логи;
  - Аудио и видео — всегда открываются на паузе, с перемоткой и громкостью.
- **Архивы как обычные папки.** `.zip`, `.tar`, `.tar.gz` / `.tgz` открываются прямо внутри окна: можно смотреть содержимое, вытащить один файл или распаковать всё, а также сжать выбранные файлы в `.zip`.
- **Нормальная работа с файлами и системой.** Копирование, перенос, дублирование и удаление работают в фоне с индикатором прогресса и кнопкой отмены. Буфер обмена (`Ctrl/Cmd + C` / `V`) и перетаскивание мышкой работают напрямую с Finder, Проводником Windows, браузерами и мессенджерами.
- **Пакетное переименование и размер папок.** Можно переименовать сразу группу файлов (замена текста, нумерация `{name}_{n}`, смена регистра) и отменить ошибочное переименование по `Ctrl/Cmd + Z`. Кнопка «Размеры папок» в фоне посчитает, сколько места занимает каждая подпапка.

### Удобные фильтры поиска

Обычный ввод ищет по имени файла или папки, но при желании можно уточнить запрос:
- `^report` — имя начинается строго со слова `report`
- `*.pdf` или `ext:jpg,png` — только нужные расширения
- `size:>50mb` — файлы больше 50 МБ
- `date:today` или `date:7d` — измененные сегодня или за последние 7 дней
- `in:"TODO"` (или режим «Внутри файлов») — поиск текста внутри файлов

### Как скачать и поставить

Готовые сборки лежат в [GitHub Releases](https://github.com/Quorx0028/vektor/releases):
- **macOS (Apple Silicon):** скачайте `.dmg`, откройте и перетащите `Vektor.app` в `Applications`.
- **Windows (x86_64):** скачайте установщик `*-setup.exe` (или портативный `.zip`).
- **Linux (x86_64):** скачайте `.tar.gz`, распакуйте и запустите `./install_default.sh`.

После установки Vektor умеет сам тихо проверять обновления в фоне и предлагать обновить версию одной кнопкой (поведение настраивается в «Настройках»).

### Основные клавиши

| Клавиши | Зачем нужно |
|---|---|
| `Пробел` | Открыть / закрыть быстрый просмотр |
| `Ctrl/Cmd + \` | Включить две панели рядом |
| `Ctrl/Cmd + T` / `W` | Новая вкладка / закрыть вкладку |
| `Ctrl/Cmd + F` | Перейти в поиск |
| `Ctrl/Cmd + L` | Выделить или ввести путь вручную |
| `Ctrl/Cmd + C` / `X` / `V` | Копировать / вырезать / вставить |
| `F2` | Переименовать (один файл или сразу группу) |
| `Ctrl/Cmd + Z` | Отменить последнее переименование |
| `Ctrl/Cmd + Shift + N` | Новая папка |
| `Delete` / `Shift + Delete` | В корзину / удалить навсегда |
| `Ctrl/Cmd + H` или `Ctrl/Cmd + .` | Показать или скрыть скрытые файлы |

### Сборка из исходников (если хочется собрать самому)

Потребуется [Rust](https://rustup.rs/):

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo test
cargo build --release
```

Для сборки на Linux (Ubuntu/Debian) дополнительно нужны системные заголовки:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

---

## English

### Why I Started Vektor

I started building Vektor out of everyday frustration with default OS file managers (macOS Finder, Windows File Explorer, and Linux file managers). Simple things felt unnecessarily slow or scattered: disk-wide search took forever, opening archives meant extracting everything first, working across two folders side by side was clunky, and previewing a PDF, spreadsheet, or video launched heavy external apps.

**The goal** is a fast, quiet, everyday file manager that gets out of your way — with no clutter, no bloat, and no telemetry.

### What It Does

- **Instant search across your drives.** Vektor scans your disks once, remembers the index, and keeps it updated automatically in the background as files change. Finding a file among hundreds of thousands takes a fraction of a second.
- **Clean workspace.** Tabs, side-by-side Split View (`Ctrl/Cmd + \`), pinned favorite folders on the Home screen, Light/Dark themes, customizable accent colors, and 25 interface languages. One click on the address bar selects the whole path so copying it takes a single `Ctrl/Cmd + C`.
- **Side Drop Shelf.** No more juggling windows to gather files from four folders into a fifth: open the Drop Shelf from the toolbar or drag files to the right edge of the window to pop it out, collect items from anywhere, and then drag the whole batch into a destination or pack it straight into a `.zip`.
- **Colored folders.** Right-click any folder (or selection of folders) to assign a preset color or pick a custom RGB color. Folder colors carry over cleanly across moves and renames and appear across list view, tiles, search, and favorites.
- **Photo & video thumbnails (opt-in).** Disabled by default; enable in Settings to asynchronously render photo and video thumbnails across tiles, list view, and search.
- **Quick Preview (`Space`).** Inspect files right inside Vektor without waiting for heavy apps:
  - **PDF:** read page-by-page like a book, scroll continuously, or switch to extracted text with zoom;
  - **Documents & spreadsheets:** Word, PowerPoint, RTF, Excel, ODS, and CSV/TSV tables;
  - **Images, code, and logs;**
  - **Audio & video:** always opens paused with seek and volume controls.
- **Archives work like folders.** Open `.zip`, `.tar`, and `.tar.gz`/`.tgz` directly in the file list, extract a single file or the whole archive, or compress selected items to ZIP.
- **Smooth everyday file operations.** Copy, move, duplicate, trash, and permanent delete run in the background with progress bars and safe cancellation. Copy/paste (`Ctrl/Cmd + C` / `V`) and drag-and-drop work natively with Finder, Windows Explorer, browsers, and chat apps.
- **Batch rename & folder sizes.** Rename multiple files at once using text replacement, templates like `{name}_{n}`, or case rules, and undo mistakes with `Ctrl/Cmd + Z`. Calculate subfolder disk usage in the background right from the toolbar.

### Helpful Search Filters

Type any part of a name to search, or combine quick filters:
- `^report` — name starts strictly with `report`
- `*.pdf` or `ext:jpg,png` — match specific extensions
- `size:>50mb` — files larger than 50 MB
- `date:today` or `date:7d` — modified today or within 7 days
- `in:"TODO"` (or toggle **Content** mode) — search text inside files

### Download & Install

Grab prebuilt packages from [GitHub Releases](https://github.com/Quorx0028/vektor/releases):
- **macOS (Apple Silicon):** download the `.dmg` and drag `Vektor.app` into `Applications`.
- **Windows (x86_64):** run `*-setup.exe` (or extract the portable `.zip`).
- **Linux (x86_64):** extract the `.tar.gz` and run `./install_default.sh`.

Vektor checks GitHub Releases for updates automatically (configurable in Settings) and verifies downloaded packages before installing.

### Handy Shortcuts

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

### Build from Source

Requires [Rust](https://rustup.rs/):

```bash
git clone https://github.com/Quorx0028/vektor.git
cd vektor
cargo test
cargo build --release
```

On Debian/Ubuntu Linux, install the windowing/GTK dev libraries first:

```bash
sudo apt-get install -y libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev libfontconfig1-dev
```

### License

MIT — see [LICENSE](LICENSE).
