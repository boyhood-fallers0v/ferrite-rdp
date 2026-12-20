# Ferrite RDP

A cross-platform RDP client in Rust for macOS, Windows and Linux — a replacement for Microsoft Windows App (formerly Microsoft Remote Desktop).

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

[**Download the latest release**](https://github.com/boyhood-fallers0v/ferrite-rdp/releases/latest) for macOS (Apple Silicon), Windows and Linux.

## Screenshots

![Ferrite RDP — connections, the compact list view, a live session, settings and the connection editor](docs/screenshots/preview.png)

*Screenshots use demo data. Full-size images: [connections](docs/screenshots/connections.png), [compact list](docs/screenshots/connections-list.png), [live session](docs/screenshots/session.png), [settings](docs/screenshots/settings.png), [connection editor](docs/screenshots/connection-editor.png).*

## What's new in 0.3

- **Connections open in a new window or in a tab.** Choose in "Settings → Sessions". In tab mode all sessions live in one window, and the session's top bar becomes a browser-style tab strip: a state dot, the name and address, and a close cross on each tab. Switching tabs does not reconnect sessions — background sessions keep running.
- **The connections window remembers itself.** The next launch opens it at the same size, in the same place and on the same monitor. Maximized and full-screen states are restored too, while the previous normal size is kept for returning. The state lives in `window.json` in the data folder and is written when the window stops moving and on exit. If the monitor where the window was is gone, the window returns to the primary monitor.
- **Connection order by drag and drop.** A tile in the grid or a row in the compact list can be dragged to another place: the card is highlighted and a line shows where it will land. The order is saved in `connections.json` and survives a restart. Dragging is disabled while searching — the list shows only some cards.
- **.rdp import and export.** Settings has two fields: the folder with files to import and the folder to export to. The files are standard: Windows App, mstsc and FreeRDP open them, Remmina imports them. Passwords are not exported: the format does not contain them. The settings block is now compact and no longer stretches across the whole window.
- **No more "Connected" and "Clipboard" words.** State is shown by a colored dot and the clipboard by a small icon; details (including the clipboard contents) are in the hover tooltip. Notes such as "Copied — paste in the session" remain: in a separate session window they sit in the panel, in tab mode they float over the desktop.
- **The password is saved with the connection.** After entering it and signing in successfully, it is not requested again.
- **Double-click connects automatically** when the username and password are already saved in the card.
- If there is no password, the connection window opens with username and password fields; after a successful sign-in the details are saved to the card.
- **Editing a card opens a separate window** with "Save" and "Cancel" buttons.
- The password field **switches the keyboard layout to English automatically** (macOS) and restores the previous one when focus is lost.
- **A card-size slider** replaces the three buttons: from large tiles down to a compact list. The "Connections: N" counter is in the window header, the slider is in a narrow strip at the bottom, without a label.
- **The connections window is another quarter narrower** (396 pt, was 528): it opens two of the largest cards wide and cannot be made narrower.
- **Every card can have its own color**: right-click → "Card color" or the row in the editor. The color in settings is now the default for cards without their own.
- **A connection note is shown on the card**: one line under the address. Long notes are truncated with "…" and shown in full on hover.
- **Previews in the compact list too**: a small image of the last screen to the left of the connection name.
- **Copying inside a session uses this system's keys.** On Mac — Cmd+C, Cmd+X, Cmd+V (with "macOS: Command works as Ctrl" enabled), on Windows and Linux — with Ctrl. Previously the application window intercepted those combinations and they never reached the session; that is also why file copying did not work.
- **The "Keyboard: Mac" button does not reset**: the choice holds when you click the session desktop and after reconnecting.
- **Cursor shapes from the session**: hand, text pointer, resize arrows and other cursors the remote computer shows are drawn over the picture — also after the window is resized.
- **"Disconnect" closes the window immediately**, with no intermediate window. When the session ends on the Windows side (sign-out or shutdown), the window closes by itself. If the connection drops with an error, the window stays and shows the reason.
- **The session window size is remembered** for each connection and restored on the next open.
- **The green button on Mac** moves the session window and the editor window to a separate desktop, like other applications.
- **The Dock icon is the Ferrite RDP icon.** A running application used to show the graphics library's logo.
- **Drop a file on the session window**: a file or folder from Finder or Explorer can be dragged onto the session window — it is copied to the clipboard, and you then paste it into a folder inside the session.
- **The window works again after the Dock.** On macOS, closing the connections window minimizes it to the Dock; after coming back the window accepts clicks again. Previously egui's "minimized" flag was not cleared on return, the application only ran logic, and for example settings did not close.
- **The settings window shares the common header**: title on the left, "Close" on the top right — the same as "Save" and "Cancel" in the connection editor. The settings body scrolls under the header; there is no bottom button any more.
- **Dynamic resolution in a session**: resizing the window changes the remote screen resolution without reconnecting, like Windows App. To do that the project carries a patched copy of one part of IronRDP (see "Architecture").
- **The dark theme is lighter**; its brightness and the accent color are adjustable in "Settings → Appearance".
- **Interface languages**: Russian, English, Spanish, French, Chinese, Arabic; **English by default**.
- The right-hand preview panel is gone: the workspace is occupied only by connections.
- Windows do not jump off a second monitor placed above or to the left of the primary one.

## Features

- RDP over TCP/TLS and NLA/CredSSP via IronRDP.
- Connection manager: name, address, port, user, domain, password, notes, resolution, display mode.
- Every session is a separate window or a tab in one window; choose in "Settings → Sessions". Several sessions can be open at the same time in either mode.
- Preview of the last session screen: on the card and as a small image in the compact-list row.
- Dynamic resolution when resizing the session window; fixed mode for an unchanged resolution.
- Clipboard between this computer and the guest: text, images, files; synchronization for the active session window only. Inside a session, copying uses this system's keys.
- Remote cursor shapes are drawn over the session picture.
- Power-efficient: the session window sleeps until events arrive instead of using a timer, and updates the picture only for changed screen regions.
- The session window size is remembered per connection.
- List/tiles with one slider in the bottom strip of the window: large cards → small → compact list.
- Connection order changes by dragging a tile or list row and is remembered; dragging is disabled while searching.
- Right-click a card: "Connect", "Edit", "Card color", "Duplicate", "Delete".
- Exchange connections as standard `.rdp` files: import from Windows App, mstsc and FreeRDP, export for Windows App, mstsc, FreeRDP and Remmina.
- Closing the manager window minimizes it to the Dock; after returning from the Dock the window accepts clicks again; quit via Dock/menu or "Settings → Quit application".
- Light and dark themes; dark theme brightness, accent color and default card color are configurable.

## Download

Prebuilt archives are on the [Releases](https://github.com/boyhood-fallers0v/ferrite-rdp/releases/latest) page.

- **macOS (Apple Silicon)** — `ferrite-rdp-0.3.0-macos-arm64.zip`, with an ad-hoc signed `Ferrite RDP.app` and the docs. Unzip it, move the app to Applications and open it.
- **Windows (x86-64)** — `ferrite-rdp-0.3.0-windows-x86_64.zip`. Unzip it and run `ferrite-rdp.exe`.
- **Linux (x86-64)** — `ferrite-rdp-0.3.0-linux-x86_64.tar.gz`. Extract it, then run `./ferrite-rdp` (needs a Wayland or X11 desktop with OpenGL).

The Windows and Linux binaries are not code-signed; the macOS app is ad-hoc signed. The archives are produced by the [build workflow](.github/workflows/build.yml); the source code to build them yourself is below.

## Build

Requires Rust 1.95+ and network access on the first build: IronRDP is pinned to a GitHub commit. Sources and settings live in `app/`, build output goes to `build/`; run the build commands from `app/`.

### macOS

```bash
xcode-select --install
brew install cmake
cd app
cargo build --release --locked
```

### Linux (Debian/Ubuntu)

```bash
sudo apt update
sudo apt install -y build-essential cmake pkg-config \
  libxkbcommon-dev libwayland-dev libx11-dev libgl1-mesa-dev
cd app
cargo build --release --locked
```

### Windows

Install Rust MSVC, Visual Studio Build Tools (C++), CMake and NASM, then:

```powershell
cd app
cargo build --release --locked
```

### Cross-building for Windows from macOS

```bash
rustup target add x86_64-pc-windows-gnu
brew install mingw-w64
cd app
cargo build --release --locked --target x86_64-pc-windows-gnu
```

The resulting file is `build/target/x86_64-pc-windows-gnu/release/ferrite-rdp.exe`; it depends only on the system DLLs of Windows 10/11.

## Dependencies

- IronRDP is pinned to revision `d60396e` (`app/Cargo.toml`, `app/Cargo.lock`); the first build needs network access.
- Three IronRDP crates (`ironrdp-client`, `ironrdp-cliprdr-native`, `ironrdp-cliprdr`) are local copies in `app/vendor/` wired in through `[patch]`. The changes and their reasons are in "Architecture".
- All other dependencies come from crates.io; versions are pinned by `app/Cargo.lock`.

## Tests

```bash
cd app
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

## macOS application

```bash
./app/packaging/macos/package.sh --install
```

The script builds a release, creates `build/dist/Ferrite RDP.app`, signs it ad-hoc and installs it into `/Applications`. The application launches from Finder, Launchpad, Spotlight and the Dock.

## Running and data

```bash
cd app
cargo run --release --locked
```

Default locations on macOS:

```
~/Library/Application Support/io.ferrite.FerriteRDP/
  connections.json   # connections, settings and passwords
  window.json        # size, position and state of the connections window
  previews/          # session previews
```

Windows: `%APPDATA%\ferrite\FerriteRDP\connections.json`, with `window.json` and `previews\` next to it.

Override with `FERRITE_RDP_DATA=...` or `FERRITE_RDP_STORE=...`.

CLI:

```bash
ferrite-rdp --import "/path/to/rdp/files"
ferrite-rdp --edit <id> --store <path>
ferrite-rdp --edit-new --store <path>
ferrite-rdp --session <id> --store <path>
```

## Passwords and sign-in

- The password is stored in `connections.json` together with the connection. The file is created with `0600` permissions on Unix but **is not encrypted** from other processes of your user account.
- Double-clicking a card connects immediately if username and password are filled in.
- If there are no credentials, a sign-in window opens; after a successful sign-in the password and username are saved to the card.
- A password can be entered in the separate card editor window. The "Paste" button takes text from the local clipboard.
- The password field automatically switches to the English layout on macOS and restores the previous layout when focus is lost.
- No master password is used. The old `vault.json` from version 0.1 is not read.

## Languages

Russian, English, Spanish, French, Chinese and Arabic are supported. English is the default language; you can also choose the system language. Switch in "Settings → Language". Noto Sans, Noto Sans Arabic and Noto Sans CJK fonts are bundled with the application.

The Arabic interface uses the Arabic font; text direction in the current GUI engine remains mostly LTR.

## .rdp import and export

Ferrite RDP exchanges connections through standard `.rdp` files: Windows App, mstsc and FreeRDP open them, and Remmina imports them through "Import".

- **Import:** "Settings → Import and export" → a folder with `.rdp` files → "Import". Windows App, mstsc and FreeRDP exports are read: `full address` and `alternate full address` (including quoted ones), a separate `server port`, a user with a domain (`CONTOSO\alice`), `dynamic resolution`, `authentication level`, screen sizes; UTF-16 files with a BOM too. Duplicates by address and port are skipped, and passwords from `.rdp` files are not read — they are not there.
- **Export:** choose a folder (default `~/Downloads/Ferrite RDP Export`) → "Export". For every connection a `<name>.rdp` is written with the address, port, user, domain, screen size, dynamic resolution and certificate validation level. File names are cleaned of forbidden characters and do not repeat. Passwords are not exported: a standard `.rdp` does not store them, so the client asks for the password on first sign-in.
- Old Windows App exports: Connection Center → select connections (⌘A) → "Connections → Export to RDP file…", then point to that folder in the import field.

## Clipboard

- New copies are announced to a session when its window is focused: this way several open sessions do not take over the local clipboard from one another. A file transfer already in progress continues when focus moves to another application — you can switch to Finder and paste there. A local copy made while the session window was unfocused is announced when focus returns.
- macOS: `NSPasteboard` is read on the main thread on window events (focus return, input) and during a transfer in progress; remote clipboard events wake the window themselves. When idle the clipboard is not polled by a timer. Text is normalized for line endings, images go as PNG/TIFF, and files go through CLIPRDR.
- Inside a session, copy and paste use the usual keys: on Mac Cmd+C / Cmd+X / Cmd+V with "macOS: Command works as Ctrl" enabled (Ctrl when that setting is off), on Windows and Linux — Ctrl+C / Ctrl+X / Ctrl+V. A combination with Ctrl is sent to the session.
- Files are transferred in both directions with the keyboard: copy in Finder or Explorer — paste in a folder of the session; copy in a session — paste in Finder or Explorer.
- A file or folder can be dragged from Finder / Explorer **onto the session window**: it is copied to the clipboard, and for a few seconds the status bar suggests pasting it into a folder inside the session. Nothing is sent by itself: the application window does not know which window of the remote desktop you want to paste into.
- Dragging a file **out of a session window** into Finder / Explorer is not possible: the RDP protocol does not tell the client that a file is being dragged on the remote desktop. Files from a session are moved by copy and paste.
- Settings: "Sync clipboard with the active session" and "macOS: Command works as Ctrl".
- If files do not transfer: the session window must be focused; on the server both the clipboard and file transfer through it must be allowed (they are separate switches in Windows group policies). The channel log is enabled by launching from Terminal: `RUST_LOG=ironrdp_cliprdr=debug "/Applications/Ferrite RDP.app/Contents/MacOS/Ferrite RDP"`.

## Window behavior

- Tab mode: all connections open in one window, and the top bar is a tab strip. The dot left of the name is the state (green — connected, yellow — connecting or asking for a password, red — session ended), and the active tab has an accent underline. The cross closes only its own tab, "Disconnect" closes the shown one; the last tab closes the window. With many tabs the strip scrolls with the wheel above it and always brings the newly opened tab into view.
- Switching tabs does not reconnect sessions: background ones keep receiving the picture and clipboard, but only the shown tab may announce new clipboard contents to this computer. The remote screen size follows the window of the shown tab; fixed connections are drawn as-is in the window.
- The "Disconnect", "Ctrl+Alt+Del" and "Keyboard" buttons apply to the shown tab. A tab with no saved password has no session buttons — it shows a sign-in form, and "Cancel" closes the tab.
- The "Connected" and "Clipboard" labels are replaced by a colored dot and a clipboard icon in both modes; the state and clipboard contents are in the hover tooltip. The window size is remembered per connection only in separate-window mode: the tab window is shared.
- The connections window keeps its geometry between runs: content size, outer frame position in coordinates across all monitors, the maximized and full-screen state. While the window is maximized or full-screen, the last normal size is kept — the window returns to it when leaving that state. A minimized window does not overwrite the geometry. Saving happens 0.4 s after the last change and on exit. Moving the window does not make egui repaint the window: the new position is picked up on the next window frame, and on exit size, position and state are read directly from the window — moving to another monitor is saved even if you exit right after the move. If the saved position does not fall on any monitor (a monitor was disconnected, the layout changed), the window moves to the primary monitor. If the saved window is taller or wider than its monitor's work area, it starts shrunk to fit and stays on that monitor — otherwise macOS would move it to another screen.
- When idle, application windows do not repaint on a timer: the manager learns that a child window ended through a system notification (kqueue on macOS), and the session and tab windows wake on channel, input, clipboard and control-file events. A session open in the background does not make the connections window draw frames.
- Connection order is changed by dragging. In the grid the card is dragged from any point: a line to the left or right of a neighbouring card shows where it will land; in the narrow list it is a line above or below. While dragging, the card is outlined with the accent color and the cursor is a grabbing hand; Esc cancels. The order is written to `connections.json` right after release. While there is text in the search field, the order does not change: only some cards are visible, and dragging is disabled.
- The manager's close button minimizes it to the Dock; the process and sessions keep running.
- Quit: right-click the Dock → "Quit", the application menu, or "Settings → Quit application".
- Closing a session window ends only that session and saves a preview. "Disconnect" does the same and closes the window immediately. When a session ends on the remote computer's side (sign-out from Windows, shutdown), the window closes by itself; if the connection dropped with an error, the window stays, shows the reason and offers to reconnect.
- The "Keyboard" button in a session window chooses where this computer's keys go. "Session" — all keys go to the remote computer. "Mac" — the keys stay in this computer's application and none go to the session; the mouse still works in the session as usual.
- The size of a dynamic connection's window is saved when the window closes and restored on the next open — including when the connection did not succeed. A full-screen window does not change its size. For a fixed connection the window always equals the remote screen.
- The green button on Mac moves the dynamic session window and the editor window to a separate desktop. A fixed session's window is tied to the remote screen size, so the button only maximizes it.
- Remote cursor shapes are drawn by the application over the picture, so the cursor in the session may lag behind the mouse by about one frame.
- The connection editor is a separate window; "Cancel" discards changes, "Save" writes the card.
- The connections window cannot be made narrower than the two largest cards side by side.
- In dynamic mode the remote screen resolution equals the session canvas size in pixels and changes about 0.3 s after the window stops resizing. The session does not reconnect.
- A dynamic session works through the RDP graphics pipeline (without it the server does not change resolution). The application has no H.264 video codec, so the server is limited to legacy codecs or uncompressed frames — such a session may be heavier on a slow link. This has not been tested on a real Windows server.
- A server without in-session resolution support (old Windows, xrdp) reconnects once with the new size; after that the status line reads "Resolution changes when you reconnect".
- A fixed session is unchanged: the same connection without the graphics pipeline as in earlier versions.
- The connections window and session windows can stay on any monitor, including one above or to the left of the primary. If a window ends up outside all screens (for example after a monitor is disconnected), it returns to the primary one.
- When a window moves between monitors with different scale, the picture may occupy only part of the window during the drag (a quarter on Retina). After the mouse button is released the window repaints itself. This is how the windowing library (winit) works: it withholds events while the window is being dragged, so the application learns the new scale only after the drag.

## Limitations

- No audio, drives/printers/smart cards, RD Gateway, RemoteApp or H.264 video codec.
- One monitor; no IME/Unicode input for non-Latin layouts.
- Remote cursor shapes are drawn over the session picture, so the cursor may lag behind the mouse by about one frame.
- Dragging a file out of a session window is not possible — only copy and paste. A file dropped on the session window goes to the clipboard, and you still have to paste it in the session yourself.
- A folder with more than 200,000 entries (files and nested folders) does not fit in the clipboard: the whole list is rejected and the reason is written to the log. The limit exists so that accidentally copying a disk fails with an error instead of eating memory. The same limit applies on receive: a list of up to 200,000 entries from the remote side is accepted.
- In a narrow session window (with a long name — narrower than about 1000 pt) the status bar hides under the panel buttons — along with hints about saved credentials, resolution changes and copied files.
- A session ended by the server without an error (shutdown, sign-out) closes the window without explaining why.
- When a window moves between screens with different scale, the picture fills the window only after the mouse button is released (a property of the winit windowing library).
- No automatic reconnect after a drop.
- Passwords are stored locally without a master password and without file encryption; use clipboard sync with the risk of password leaks in mind.
- A self-signed certificate requires the connection's "Accept invalid server certificate" flag.

## Architecture

```
app/src/main.rs        startup, CLI, fonts, logging
app/src/manager.rs     connection manager, header, slider footer, previews, settings, import
app/src/editor_app.rs  separate connection card editor window
app/src/session_app.rs session window: panel, canvas, auto sign-in, password saving
app/src/tabs_app.rs    tab window: tab strip, manager requests, switching sessions
app/src/session.rs     IronRDP client, input, resize, previews, CLIPRDR
app/src/store.rs       connections.json, passwords, write locks, .rdp import/export
app/src/theme.rs       themes, brightness, accent, card colors, color sample row
app/src/window.rs      bringing a window back on screen, storing size/position/state in window.json, full screen via the green button on macOS
app/src/i18n.rs        languages and translations
app/src/keyboard_lang.rs macOS layout switching
app/src/keymap.rs      egui::Key → PC/AT scancode
app/src/uitest.rs      tests only: frames, clicks and widget coordinates without a window
app/src/rdptest.rs     tests only: local RDP server with a graphics pipeline for end-to-end session tests
app/vendor/ironrdp-client  local copy of ironrdp-client from IronRDP with one change
app/vendor/ironrdp-cliprdr-native  local copy of cliprdr-native from IronRDP: files without stopping at 1000 entries and a transfer that keeps going when focus changes
app/vendor/ironrdp-cliprdr  local copy of cliprdr from IronRDP: the receive limit for file lists is not below the send limit
build/                 build output: target/ (build) and dist/ (the app); not in the repository
```

The manager launches the editor and each session as separate processes of the same bundle. That gives independent windows, preview saving and a separate native clipboard for each session.

`app/vendor/ironrdp-client` is a copy of the `ironrdp-client` crate from IronRDP (revision d60396e), wired in place of the original by the `[patch]` section in `app/Cargo.toml`. There are two differences from the original. The manifest is adapted to life outside the IronRDP repository: the other crates come from the same revision on GitHub. And there is one change in `src/rdp.rs`: a resolution change is considered complete when the server has restarted the graphics pipeline with the new size. Upstream completion waits for session reactivation, which Windows with the pipeline does not send, and after 3 seconds the session reconnects. When the change lands in IronRDP upstream, this copy and its `[patch]` line can be removed.

`app/vendor/ironrdp-cliprdr-native` is a copy of the `ironrdp-cliprdr-native` crate from IronRDP (the same revision), also wired in via `[patch]`, with an adapted manifest. There are two changes in `src/macos.rs`. First: the limit of the file list that macOS offers the session is raised from 1000 to 200,000 entries — with the old limit folders such as `node_modules` (thousands of files) did not copy at all; the whole list was rejected with an error in the log. The limit remains finite so that accidentally copying a disk hits an error instead of eating memory. Second: the clipboard is polled even while the window is not focused, so a file transfer that has begun continues while the user switches to Finder or another application; focus now only controls announcing new local copies, and a copy made in the background is announced when the window regains focus. The reply to CLIPRDR initialization is always sent, but without files: a delayed reply left the channel uninitialized, and the client discards a file offer in that reply — the channel is not ready yet, and it becomes ready only after the reply, so the offer killed the whole channel (neither files nor text). Files are announced right after the channel becomes ready, and a copy made in an inactive window — when focus returns. When the changes appear in IronRDP upstream, this copy and its `[patch]` line can be removed.

`app/vendor/ironrdp-cliprdr` is a copy of the `ironrdp-cliprdr` crate from IronRDP (the same revision), wired in via `[patch]`, with an adapted manifest. One change: the receive limit for file lists, `MAX_FILE_COUNT`, is raised from 100,000 to 200,000 entries — up to the limit that `app/vendor/ironrdp-cliprdr-native` offers the session. With the old limit the receiving side rejected a list the client had built correctly: the `runtime` folder (117,394 entries) was announced but never arrived — "does not copy". The limit stays finite, memory reservation is bounded by the length of the incoming message, and a maximum-size list takes about 118 MB on the wire. When the change appears in IronRDP upstream, this copy and its `[patch]` line can be removed.

## License

Ferrite RDP code is distributed under the **MIT + NO CLAUDE License (MITNC-1.0)** — see the [license text](https://github.com/the-shop/mitnc) and [`LICENSE`](LICENSE) in the repository. These are MIT-style permissive terms for everyone except Anthropic, PBC and its affiliates (the full list of exclusions is in the license text).

Third-party components keep their own licenses: IronRDP and other Rust crates — MIT OR Apache-2.0, Noto fonts — SIL OFL 1.1. See [`THIRD_PARTY.md`](THIRD_PARTY.md) and the license files next to the components.
