# Vektor UI Localization - English (en)

# Common
common-home = Home
common-cancel = Cancel
common-cancelling = Cancelling...
common-close = Close
common-open = Open
common-create = Create
common-delete = Delete
common-trash = Trash
common-yes = Yes
common-no = No
common-add = Add
common-loading = Loading...
common-hidden-badge = hidden
common-copy = Copy
common-cut = Cut
common-paste = Paste
common-rename = Rename
common-duplicate = Duplicate
common-properties = Properties
common-refresh = Refresh

# Standard folders
folder-home = Home
folder-desktop = Desktop
folder-downloads = Downloads
folder-documents = Documents
folder-pictures = Pictures
folder-videos = Videos
folder-music = Music

# Byte units
unit-b = B
unit-kb = KB
unit-mb = MB
unit-gb = GB
unit-tb = TB

# Navigation & Tabs
nav-new-tab-tip = New tab (Ctrl/Cmd+T)
nav-settings = Settings
nav-back = Back
nav-forward = Forward
nav-up = Up
nav-up-tip = Up (Backspace)
nav-refresh-tip = Refresh (F5)
nav-enter-path-hint = Enter path...
nav-path-not-found = Path not found
nav-edit-path = Edit
nav-edit-path-tip = Click to copy or edit path (Ctrl/Cmd+L)

# Search
search-hint = Search...
search-tip = Search (Ctrl/Cmd+F). ^prefix, *.ext, ext:rs,md, size:>10mb, modified:7d, is:file, in:"text"
search-scope-all = All drives
search-scope-folder = This folder
search-scope-tip = Where to search: all indexed drives or current folder
search-inside-files = Inside files
search-inside-files-tip = Search inside file contents (or use in:"phrase")
search-type-all = Type: All
search-type-files = Files only
search-type-folders = Dirs only
search-type-tip = Filter by kind: all, files only, or folders only
search-searching = Searching...
search-empty = No files or folders match this name.
search-found = Found: { $count }
search-found-truncated = Found: { $total } (showing { $shown })

# Toolbar / View / Sort
view-hidden = Hidden
view-extensions = Extensions
view-folders-first = Folders first
view-list = List
view-tiles = Tiles
sort-name = Name
sort-size = Size
sort-date = Date
sort-modified = Modified
sort-type = Type
col-location = Location

# Action bar
action-new-folder-btn = + Folder
action-new-file-btn = + File
action-folder-sizes = Folder sizes
action-folder-sizes-busy = Sizing...
action-folder-sizes-tip = Calculate subfolder disk sizes in background
action-extract-archive = Extract archive
action-open-with-os = Open with OS
action-preview = Preview
action-preview-tip = Quick Preview (Space)
action-split = Split
action-split-tip = Split View (Ctrl/Cmd+\)
action-terminal = Terminal
action-pinned = Pinned
action-pin = Pin
action-pin-tip = Pin folder to Favorites
action-unpin-tip = Unpin folder from Favorites
action-unpin = Unpin

# Sidebar & Home
sidebar-pinned = Pinned
sidebar-folders = Folders
sidebar-drives = Drives
sidebar-applications = Applications
home-pinned-folders = Pinned Folders
home-pinned-empty = Open any folder and click Pin to add it here.
home-drive-free = { $avail } free of { $total }
home-open-new-tab = Open in new tab
folder-empty = Folder is empty
tile-dir = Folder
tile-dir-hidden = Dir (hidden)

# Context Menu
ctx-new-folder = New folder
ctx-new-file = New file
ctx-open-in-terminal = Open in terminal
ctx-extract-entry = Extract file next to archive
ctx-extract-all = Extract entire archive
ctx-copy-inner-path = Copy inner path
ctx-browse-archive = Browse archive
ctx-extract-here = Extract here
ctx-extract-to-folder = Extract to folder
ctx-open-with = Open with
ctx-no-suggested-apps = No suggested apps
ctx-choose-app = Choose application...
ctx-reveal = Reveal in folder
ctx-eject = Eject
ctx-pin-fav = Pin to Favorites
ctx-unpin-fav = Unpin from Favorites
ctx-copy-n = Copy ({ $count })
ctx-cut-n = Cut ({ $count })
ctx-batch-rename-n = Batch rename ({ $count })
ctx-compress-zip = Compress to ZIP
ctx-compress-zip-n = Compress to ZIP ({ $count })
ctx-compress-zip-pw = Compress to ZIP with password...
modal-password-compress = ZIP password (AES-256)
modal-password-compress-hint = Enter a password to protect the archive:
modal-password-extract = Archive password (AES-256)
modal-password-extract-hint = This archive is password-protected. Enter the password:
modal-password-empty = Password cannot be empty
modal-password-open = Open archive (AES-256)
preview-archive-locked = This archive is password-protected
ctx-copy-path = Copy path
ctx-copy-paths-n = Copy paths ({ $count })
ctx-move-to-trash = Move to trash
ctx-delete-permanently = Delete permanently

# Status Bar
status-found = Found: { $count }
status-drives = Drives: { $count }
status-items = Items: { $count }
status-items-selected = Items: { $count }, selected: { $selected } ({ $size })
status-scanning = Scanning: { $count }...
status-index = Index: { $count }

# Notices & Clipboard & Jobs
notice-path-copied = Path copied
notice-copied-paths = Copied { $count } path(s)
notice-rename-undone = Rename undone
notice-clipboard-copied = { $count ->
    [one] Copied { $count } item
   *[other] Copied { $count } items
}
notice-clipboard-cut = { $count ->
    [one] Cut { $count } item
   *[other] Cut { $count } items
}
notice-extracted = Extracted: { $name }
notice-cancelled = Cancelled: { $label }
notice-root-exists = Root already added
notice-update-not-ready = Update is not ready yet
notice-drag-unsupported = Dragging out to external apps is supported on macOS and Windows
notice-renamed-items = { $count ->
    [one] Renamed { $count } item
   *[other] Renamed { $count } items
}

# Drag overlay
drag-items = { $count ->
    [one] { $count } item
   *[other] { $count } items
}
drag-move-to = Move to
drag-copy-to = Copy to
drag-copy-into = Copy into

# Job verbs (running / completed)
job-running-copy = Copying
job-running-move = Moving
job-running-trash = Trashing
job-running-delete = Deleting
job-running-compress = Compressing
job-running-extract = Extracting
job-done-copy = Copied
job-done-move = Moved
job-done-trash = Moved to trash
job-done-delete = Deleted
job-done-compress = Compressed
job-done-extract = Extracted

# Preview & Media & PDF
preview-title = Preview
preview-select-file = Select a file to preview
preview-find-hint = Find in preview...
preview-kind = Kind
preview-resolution = Resolution
preview-lines = Lines
preview-text-capped = Showing first 64 KB of { $size }
preview-md-rendered = Rendered
preview-md-source = Source
preview-slides = Slides
preview-paragraphs = Paragraphs
preview-pages-short = Pages
preview-words = Words
preview-doc-capped = Showing initial portion of document
preview-no-text-layer = No extractable text layer found (possibly scanned or encrypted)
preview-sheets = Sheets
preview-rows = Rows
preview-sheet-capped =  (preview cap)
preview-cols = Cols
preview-files = Files
preview-dirs = Dirs
preview-arch-capped = Showing first 2,000 entries
preview-dir-inside = Direct items
preview-dir-volume = Scanned size
preview-contents = Contents
preview-dir-capped = Showing first 300 entries
preview-unavailable = Inline preview unavailable for this file format
preview-modified = Modified
preview-path = Path
preview-playing = Playing
preview-paused = Paused
preview-play = Play
preview-pause = Pause
preview-back10 = -10s
preview-back10-tip = Back 10s
preview-fwd10 = +10s
preview-fwd10-tip = Forward 10s
preview-mute = Mute
preview-unmute = Unmute
pdf-book-title = PDF Book
pdf-encrypted = Password-protected PDF. Page rendering unavailable.
pdf-mode-book = Book
pdf-mode-book-tip = Single-page book mode
pdf-mode-scroll = Scroll
pdf-mode-scroll-tip = Continuous vertical scroll mode
pdf-mode-text = Text
pdf-reset-zoom-tip = Reset zoom to 100%
pdf-prev-page-tip = Previous page (Left / PageUp)
pdf-next-page-tip = Next page (Right / PageDown)
pdf-no-text = No extractable text layer found in this PDF.
pdf-text-capped = Text preview capped at first 48,000 characters.
pdf-prev-btn = < Prev
pdf-next-btn = Next >
pdf-page = Page
pdf-render-failed = Failed to render page { $page }
pdf-render-loading = Page { $page }...

# Modals
modal-new-folder = New Folder
modal-new-folder-default = New Folder
modal-new-file = New File
modal-parent = Parent
modal-batch-rename = Batch Rename
modal-find = Find:
modal-replace = Replace:
modal-match-case = Match case
modal-include-ext = Include extension
modal-template = Template:
modal-start = Start:
modal-digits = Digits:
modal-case = Case:
modal-case-keep = Keep
modal-case-lower = lower
modal-case-upper = UPPER
modal-case-title = Title
modal-rename-count = Rename ({ $count })
modal-open-with = Open With
modal-open-with-prompt = Application command or path (e.g. code, subl, gimp):
modal-confirm-delete-perm = Delete permanently?
modal-confirm-delete-trash = Move to trash?
modal-items-label = Items
modal-properties = Properties
modal-prop-name = Name:
modal-prop-path = Path:
modal-prop-kind = Kind:
modal-prop-size = Size:
modal-prop-modified = Modified:
modal-prop-created = Created:
modal-prop-hidden = Hidden:
modal-prop-permissions = Permissions:
modal-prop-filesystem = Filesystem:
modal-prop-capacity = Capacity:
modal-prop-free = Free:
modal-prop-removable = Removable:
modal-prop-used = Used:
modal-prop-used-percent = Usage:

# Settings & Updates
settings-title = Vektor Settings
settings-appearance = Appearance
settings-language = Language:
settings-theme = Theme:
settings-theme-light = Light
settings-theme-dark = Dark
settings-accent = Accent:
settings-accent-blue = Blue
settings-accent-lime = Lime
settings-accent-violet = Violet
settings-accent-amber = Amber
settings-accent-custom = Custom
settings-accent-rgb = RGB
settings-accent-gradient = Gradient
settings-gradient-start = Color 1
settings-gradient-end = Color 2
settings-row-density = Row density:
settings-density-compact = Compact
settings-density-normal = Normal
settings-density-comfortable = Comfortable
settings-tile-icon-size = Tile icon size:
settings-tile-name-chars = Displayed name length:
settings-compact-toolbar = Compact top toolbars
settings-files-search = Files & Search
settings-show-hidden = Always show hidden files and folders
settings-search-hidden = Search always checks hidden items
settings-show-extensions = Show file extensions
settings-show-thumbnails = Show thumbnails for photos and videos
settings-folders-first = Keep folders on top
settings-on-startup = On startup open:
settings-start-home = Home
settings-start-last = Last folder
settings-indexed-roots = Indexed Roots
settings-rebuild-index = Rebuild index now
settings-system = System
settings-default-fm-title = Default file manager
settings-default-fm-hint = Open folders with Vektor instead of the system's default file manager.
settings-default-fm-is-default = Vektor is currently the default file manager.
settings-default-fm-not-default = Vektor is not the default file manager yet.
settings-default-fm-set = Make Vektor the default
settings-default-fm-done = Vektor is now the default file manager.
settings-default-fm-failed = Could not set Vektor as the default file manager
settings-default-fm-unsupported = Automatic default-file-manager registration is available on Linux.
settings-macos-permissions = macOS Permissions
settings-fda-granted = Full Disk Access: Granted
settings-fda-denied = Full Disk Access: Not granted
settings-fda-unknown = Full Disk Access: Unable to detect automatically
settings-fda-hint = Grant Full Disk Access in macOS System Settings so Vektor can browse Desktop, Documents, Downloads, and all folders without repeated prompts.
settings-fda-open = Open System Settings
settings-fda-recheck = Recheck
settings-updates = Updates
settings-current-version = Current version:
settings-mode = Mode:
settings-update-auto = Auto (background + on close)
settings-update-notify = Notify only
settings-update-off = Off
settings-update-dev-channel = Receive dev (pre-release) versions
settings-update-dev-warning = Not recommended: dev releases include new changes without full bug fixes and may have bugs or instability.
settings-check-now = Check now
settings-checking = Checking for updates...
settings-downloading = Downloading
settings-available = Available:
settings-download = Download
settings-ready-to-install = ready to install
settings-restart-update = Restart & update
settings-up-to-date = Up to date
update-banner-to = Update to
update-banner-tip = Install downloaded update and restart
action-shelf = Shelf
action-shelf-tip = Toggle Drop Shelf for batching files across folders
ctx-folder-color = Folder color
ctx-folder-color-custom = Custom color
ctx-folder-color-reset = Default
folder-color-blue = Blue
folder-color-green = Green
folder-color-amber = Amber
folder-color-red = Red
folder-color-violet = Violet
folder-color-pink = Pink
folder-color-teal = Teal
folder-color-slate = Slate
ctx-add-to-shelf = Add to Shelf
ctx-add-to-shelf-n = Add { $count } to Shelf
shelf-title = Drop Shelf
shelf-empty-hint = Drag files here from any folder, then drag out as one batch or pack into .zip.
shelf-drop-peek = Drop files here to add to Drop Shelf
shelf-drag-all = Drag { $count } items
shelf-copy-here = Copy here
shelf-move-here = Move here
shelf-pack-zip = Pack .zip
shelf-add-selected = + Selected
shelf-clear = Clear
notice-shelf-added = Added to Drop Shelf: { $count }
notice-location-unavailable = Drive or folder is no longer available
notice-ejected = Ejected
error-folder-open-title = Cannot open folder
