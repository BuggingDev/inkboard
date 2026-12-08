# InkBoard

**Free, open-source pen notes for PDFs, notebooks and an endless whiteboard.**
Built for pen tablets (tuned on the XP-Pen Star G960S Plus). Linux first, Windows too.
No account, no subscription, no cloud: your files stay standard PDFs on your disk.

License: [GPL-3.0-or-later](LICENSE) · Icons: [MingCute](https://www.mingcute.com) (Apache-2.0) · Third-party notes: [NOTICE](NOTICE)

![Notebook with tabs, page panel and properties](docs/screenshots/notebook.png)

## Why InkBoard

- **It writes like a pen.** Pressure curve editor, tremor smoothing that does not lag, tilt-aware width, a brush
  cursor that shows the exact stroke width while the pen hovers (screenless tablets need it), side buttons you can
  map, and a radial quick menu at the pen tip.
- **Your notes are normal PDF annotations.** Ink, highlights, shapes, text, measurements, pictures: every PDF
  reader shows them, and InkBoard opens them again as editable objects.
- **Two canvases in one app.** Paged PDFs and notebooks for studying, plus an endless dark whiteboard laid out like
  Excalidraw for thinking.
- **It is yours.** GPL-3.0: free forever, and every derived version has to stay open source too.

## Features

### Pen and ink
- Pressure-sensitive ink with a pressure curve: Soft, Normal, Firm, Linear or Custom (draggable points).
- One Euro smoothing: steadies slow handwriting without adding lag to fast strokes. A tilted pen draws a little wider.
- Brush cursor while hovering; Ctrl + right drag (or Ctrl + stylus button) sets the width with a live circle.
- Stylus buttons: Eraser, Pan, Select, Quick menu or Undo. The pen's eraser end always erases (partial or whole stroke).
- Radial **quick menu** at the pen tip: tools, colors, undo; with a selection: copy, cut, paste, delete.
- **Smart ink:** hold the pen still at the end of a stroke and it becomes a clean shape (line, circle, ellipse,
  triangle, square, rectangle, any quadrilateral, pentagon, hexagon). Works with a mouse too.
- Palm rejection; on Windows every coalesced pen report is read for smooth curves.
- **Pen test window:** live pressure, tilt, buttons and report rate, so you can check a tablet and driver in seconds.

![Quick menu at the pen tip](docs/screenshots/quick-menu.png)

### Marking up
- Highlighter that never hides the text (multiply blending); find text and **highlight every match** in one click.
- Shapes: line, arrow, rectangle, diamond, ellipse.
- Text boxes with correct accented letters in the saved PDF.
- **Pictures:** insert PNG or JPEG (button, or drag and drop onto the page); move and resize them like any
  markup.
- **Signatures and stamps:** draw your signature (or a "checked" mark, a symbol, a boxed note), select it and save
  it to your stamp library; place it again anywhere with one click. Stamps stay vector and keep pen pressure.
- Selections: move, resize (Shift: free aspect), rotate (Shift: 15° steps), recolor, change width and opacity,
  bring to front / send to back, copy between pages and tabs.

### Measuring
- **Length** and **area** (lasso any shape, Shift for a rectangle) with live labels.
- **Drawing scale and calibration:** set "1 : 50", or measure something of known length and enter its real size;
  every measurement in the document updates. Units: mm, cm, m, in, ft, pt.
- Measurements are saved as standard PDF line / polygon annotations with their labels.

![Search, area measurement at 1:50, a signature, bookmarks](docs/screenshots/pdf-tools.png)

### PDFs and pages
- **Find text** (Ctrl+F) with hits shown on the page, Enter / Shift+Enter to walk through them.
- **OCR for scanned PDFs:** File → Recognize text finds the words on pages that are only images (English and
  Turkish, through [Tesseract](https://github.com/tesseract-ocr/tesseract)). They become searchable at once, and
  the saved PDF carries an invisible text layer, so any reader can search, select and copy the scanned text.
- **Bookmarks** (the PDF's table of contents) in the page panel.
- Page panel: thumbnails, drag to reorder, insert blank pages, duplicate, delete, **rotate** left/right.
- **Save a flattened copy:** markups become part of the pages, so they look identical everywhere and cannot be edited.
- Export a page or all pages as PNG.
- Opens rotated and cropped PDFs correctly, including page boxes inherited through the page tree.

### Notebooks and the endless board
- **16 paper templates:** blank, ruled, narrow ruled, wide ruled, grid, dotted, Cornell, millimetre,
  engineering, isometric, isometric dots, hexagon, Gregg, Pitman, music staff and calligraphy guides.
  Sizes A4, A5, Letter, 16:9. Templates are vector in the saved PDF.

![The 16 paper templates](docs/screenshots/paper.png)

- **Endless board** like Excalidraw: no edges, 5–3000 % zoom, a tool island on top (1 select, 2 rectangle,
  3 diamond, 4 ellipse, 5 arrow, 6 line, 7 pen, 8 text, 0 eraser, H hand, Q lock), style panel on the left,
  zoom and undo bottom left. After a shape the board switches to Select with the shape selected.
- The board starts dark: black background, white ink, colors keep their hue. Its background dots/grid can be turned
  off (Ctrl+'). On the board the mouse brush simulates pressure from speed, like Excalidraw's freehand.
- A board saves as a one-page PDF cropped to the drawing, and opens as a board again.

![The dark endless board](docs/screenshots/board.png)

### Comfort
- **Tabs** like a browser, each with its own undo history (Ctrl+T, Ctrl+Tab, middle click to close).
- **Night reading:** pages turn dark and ink lightens while keeping its hue. Dark theme, left-handed layout,
  interface scale 75–200 %, focus mode (Tab) and full screen (F11).
- **Crash recovery:** unsaved work of every tab is snapshotted and offered back at the next start.
- **Work together, live:** share the open PDF from File → Work together; others join with a one-time invite code
  and everyone's ink, shapes, text and pointer show up on every screen. Peer to peer: no server, no account. See
  [Live collaboration](#live-collaboration).
- **Default PDF app in one click** (Settings → Saving): registers InkBoard for `.pdf` (xdg-mime on Linux, the
  Default apps page on Windows), so double-clicked PDFs open in InkBoard.
- English and Turkish interface.

![Night reading](docs/screenshots/night.png)

## InkBoard and Drawboard PDF

Drawboard PDF is a polished, popular pen PDF app. InkBoard covers the same everyday work, adds an endless
whiteboard, runs on Linux, and costs nothing. Facts about Drawboard below come from its own
[pricing page](https://www.drawboard.com/pricing) (December 2026); check it for the current offer.

| | InkBoard | Drawboard PDF |
|---|---|---|
| Price | Free, all features | Free "Essentials"; Pro is a subscription (Pro Plus usually $83.92/year) |
| License | GPL-3.0, open source | Proprietary |
| Account needed | Never | For cloud features (Store+Share) |
| Linux | **Yes**, native (X11, Wayland via XWayland) | No (Windows, iOS, macOS, Android, web) |
| Windows | Yes | Yes |
| Pressure-sensitive ink | Yes, with editable pressure curve and smoothing | Yes |
| Pen buttons, quick menu at the pen tip | Yes, configurable | — |
| Tablet diagnostics (pen test window) | Yes | — |
| Shape recognition (smart ink) | Yes | Yes |
| Text highlight, shapes, text, pictures | Yes | Yes |
| Signatures / reusable markups | Yes (stamp library) | Signatures (free), markup libraries (Projects) |
| Find text, bookmarks | Yes | Yes |
| Insert, rotate, delete, reorder pages | Yes | Yes |
| Flatten annotations | Yes (flattened copy) | Yes |
| Paper templates | **16, free:** ruled ×3, grid, dotted, Cornell, millimetre, engineering, isometric, isometric dots, hexagon, Gregg, Pitman, music, calligraphy | Gregg, Pitman, graph, engineering, isometric and more (Pro) |
| Calibrated length / area measuring | Yes, free | Pro toolset |
| Endless whiteboard | **Yes** (Excalidraw-style, dark) | No |
| Tabs | Yes | Yes |
| Night reading with hue-keeping ink | Yes | — |
| Crash recovery | Yes | — |
| Cloud storage | No built-in cloud; files are plain PDFs, so any sync folder (OneDrive, Dropbox, Google Drive, Syncthing) works | Drawboard cloud (Store+Share; 10 docs free) |
| Real-time collaboration | **Yes**, peer to peer, end-to-end encrypted, no account | Yes (review links, cloud) |
| Mobile apps | No | Yes |
| OCR (searchable scans) | **Yes, free** (Tesseract; text layer saved in the PDF) | Title block scan in Drawboard Projects |
| Default PDF app setup | One click (Linux and Windows) | Windows/OS settings |

"—" means we did not find it on Drawboard's pricing page; it may still exist. InkBoard is a local, private
desktop app: if you need review links for people without the app, or a phone app, Drawboard does that and
InkBoard does not.

## Install

### Linux

Download `inkboard-linux-x86_64.tar.gz` from [Releases](https://github.com/BuggingDev/inkboard/releases), then:

```sh
tar xf inkboard-linux-x86_64.tar.gz
cd inkboard-linux-x86_64
sh packaging/linux/install.sh        # installs under ~/.local (menu entry and icons included)
# system-wide: sudo PREFIX=/usr/local sh packaging/linux/install.sh
```

Remove it with `sh packaging/linux/uninstall.sh` (same `PREFIX`). Needed at run time (present on most desktops):
an OpenGL/EGL driver (Mesa), `libxkbcommon` and the X11 libraries, and `xdg-desktop-portal` or `zenity` for file
dialogs. For OCR: `sudo apt install tesseract-ocr tesseract-ocr-tur` (or your distribution's package).

**Wayland:** pen pressure and buttons come through XInput2, so in a Wayland session InkBoard opens via XWayland
on its own (XWayland must be installed). `INKBOARD_NATIVE_WAYLAND=1` forces native Wayland, but then there is no
pressure (winit does not implement the Wayland tablet protocol yet).

### Windows

Download `inkboard-windows-x86_64.zip` from [Releases](https://github.com/BuggingDev/inkboard/releases), unzip and
run `inkboard.exe`. Turn on **Windows Ink** in your tablet driver, otherwise there is no pressure (the status bar
and the pen test tell you). For OCR install Tesseract from [UB Mannheim](https://github.com/UB-Mannheim/tesseract/wiki)
(InkBoard finds it in Program Files).

### From source

Rust 1.88 or newer ([rustup.rs](https://rustup.rs)):

```sh
cargo build --release
sh packaging/linux/install.sh      # Linux; on Windows run target\release\inkboard.exe
```

## XP-Pen Star G960S Plus

Setup, button mapping, recommended settings and troubleshooting: [docs/XP-PEN.md](docs/XP-PEN.md).

## Shortcuts

| Key | Action |
|---|---|
| P or B / H / E / V / T | Pen / Highlighter / Eraser / Select / Text |
| L / A / R / D / O | Line / Arrow / Rectangle / Diamond / Ellipse |
| M / Shift+M | Measure length / area |
| Space (held) | Temporary hand tool |
| [ / ] | Thinner / thicker |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+F | Find text |
| Ctrl++ / Ctrl+- / Ctrl+0 | Zoom in / out / fit width |
| Tab / F11 | Focus mode / full screen |
| Ctrl+T / Ctrl+Tab / Ctrl+W | New tab / next tab / close |
| Ctrl+Shift+N | New board |
| Shift+1 / Shift+2 | Show everything / the selection |
| F1 | All shortcuts |

Right click (or a stylus button set to "Quick menu") opens the radial menu.

## Live collaboration

1. The host opens a PDF (or a board) and chooses **File → Work together → Share the open document**.
2. InkBoard shows an invite code such as `inkb1-…@192.168.1.20:47321`. Send it to the people you trust over a
   channel you trust.
3. They paste it under **Join**; the host sees each request and accepts or rejects it. The guest receives the PDF
   and every annotation, then everyone's changes appear on all screens within a fraction of a second, with
   coloured name tags where the others point. Undo only takes back your own changes.

On the same network this works directly. Over the internet, the host's port must be reachable: install a free
mesh VPN such as [Tailscale](https://tailscale.com) or [ZeroTier](https://www.zerotier.com) on both machines and
put the host's VPN address in the **Address** field, or forward TCP port 47321 on the host's router. While a
session runs, adding, deleting, moving and rotating pages is paused so every copy keeps the same pages.

**Security.** Every connection uses the [Noise protocol](https://noiseprotocol.org)
(`Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s`, via the [snow](https://github.com/mcginty/snow) crate) keyed with the
160 random bits in the invite code. Without the code a connection cannot finish the handshake, so it can neither
read nor send anything; every frame is authenticated with ChaCha20-Poly1305 and a strictly increasing counter,
so altered, replayed or reordered data drops the connection; and each session uses fresh X25519 keys (forward
secrecy). On top of that the host approves each guest, everything received is size- and range-checked before
use (only annotations, the drawing scale and pointer positions are accepted; a PDF only by a joining guest, only
once), repeated bad handshakes are throttled, and silent peers time out. The code is the only secret: anyone you
give it to can ask to join, so share it privately and end the session when you are done. Each new session makes
a new code. No software can promise that attacks are impossible, but these are the same building blocks as
WireGuard and WhatsApp, and the code is tested (wrong code, tampered and replayed frames, hostile content).

## Where things are kept

- Settings and stamps: `~/.config/inkboard/` (Linux), `%APPDATA%\InkBoard\` (Windows)
- Recovery snapshots: `~/.local/share/inkboard/recovery`, `%LOCALAPPDATA%\InkBoard\recovery`

## Development

```sh
cargo test
cargo check --target x86_64-unknown-linux-gnu     # Linux type check from Windows
cargo test --release screenshots -- --ignored     # regenerate docs/screenshots (headless)
cargo test --release paper_sheet -- --ignored     # regenerate docs/screenshots/paper.png
```

Interface strings are written in Turkish in the source and translated in `src/i18n/en.rs`; wrap user-visible
text in `tr("…")` / `trf("… {}", &[&value])`. The test `every_ui_string_has_an_english_translation` fails when a
translation is missing. The icon font is a MingCute subset made by `tools/gen_assets.py` from `tools/icons.txt`.

Contributions are welcome under the GPL-3.0-or-later.
