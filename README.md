# piwin-shotmark

[![ci](https://github.com/mimimaster/piwin-shotmark/actions/workflows/ci.yml/badge.svg)](https://github.com/mimimaster/piwin-shotmark/actions/workflows/ci.yml)

A QQ-style screenshot tool for the desktop. Press the shortcut, the screen
freezes, drag out a region, annotate it in place, and the finished PNG is on
your clipboard.

Tray-resident: no main window, no account, no network calls.

- **macOS / Windows**: the app takes the shot itself and draws its own overlay
  (region select → toolbar next to the selection → ✓ / Enter / double-click to
  finish). Annotations: rectangle, ellipse, arrow, pen, mosaic, text, undo/redo,
  crop, pin.
- **Linux**: `xdg-desktop-portal` owns the region picker; the result goes to the
  clipboard through `wl-copy` (Wayland) or `xclip` (X11).

## Status

| Platform | Capture | Overlay + annotate | Clipboard | Verified here |
|---|---|---|---|---|
| macOS 13+ | `screencapture -x -R` | yes | `NSPasteboard` (PNG + TIFF) | signed, notarized, stapled dmg passes Gatekeeper; `cargo test` green — **screen capture needs the Screen Recording grant** |
| Windows 10+ | GDI `BitBlt` | yes | `CF_DIB` + registered `"PNG"` | builds and passes all 17 tests on `windows-latest`; **no desktop smoke test** |
| Linux | portal / `grim` / `gnome-screenshot` | system picker (no in-app annotate yet) | `wl-copy` / `xclip` | builds and passes all 17 tests on `ubuntu-22.04`; **no desktop smoke test** |

CI compiles and unit-tests every platform. What is still missing on Windows and
Linux is a human at a desktop: no one has pressed the shortcut there yet. See
`docs/platform-support.md`.

## Install

macOS (Apple Silicon): download the dmg from
[Releases](https://github.com/mimimaster/piwin-shotmark/releases). The app is
signed with a Developer ID and notarized, so Gatekeeper opens it without the
right-click dance.

Other platforms, or building yourself (requires Rust **1.90+**, the highest
`rust-version` among current dependencies; Node.js for the frontend):

```bash
npm install
npm run app:build     # produces a .app / .msi / .AppImage under src-tauri/target/release/bundle
```

### Linux build dependencies

Debian/Ubuntu (same set CI installs, plus the runtime clipboard tool):

```bash
sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libappindicator3-dev \
  librsvg2-dev patchelf libdbus-1-dev libxdo-dev xclip
```

Runtime notes:

- Capture goes through `xdg-desktop-portal` when available. On pure X11 without
  a portal, install at least one region tool: `maim` or `scrot` (also supported:
  `grim` + `slurp`, `gnome-screenshot`, `spectacle`).
- Clipboard: `xclip` on X11, `wl-clipboard` (`wl-copy`) on Wayland.
- Linux has no in-app post-capture annotation editor yet; the shot goes straight
  to the clipboard.

## Use

| | Shortcut |
|---|---|
| macOS | `⇧⌘A` |
| Windows / Linux | `Ctrl+Shift+A` |

The tray icon does the same thing: left click captures, the menu has **截图** and
**退出**.

While capturing: drag to select (a single click takes the whole monitor),
right-click goes back to selecting, `Esc` cancels, the pin button keeps the shot
as a floating window.

## macOS permission

System Settings → Privacy & Security → **Screen Recording** → enable
`piwin-shotmark`, then relaunch. Without the grant the app reports
`SCREEN_CAPTURE_DENIED` instead of producing a wallpaper-only image.

## Development

```bash
npm install
npm run app:dev        # vite + tauri dev
cargo test --manifest-path src-tauri/Cargo.toml
npm run build          # typecheck + frontend bundle
```

Layout:

```
src-tauri/src/screen_capture/   capture backends, overlay window, pin windows
src/screen-capture/             React overlay editor (pure TS geometry + gesture)
src/lib/                        locale, shortcut display, Mantine wrappers
```

`src/screen-capture/annotation-model.ts` has no imports: it is the annotation
history and geometry model on its own.

## Relation to piwin

Extracted from the piwin desktop shell's built-in screenshot feature. The code
here carries no piwin dependency: no host service, no `@piwin/*` packages, no
account. Behaviour changes land here first only if piwin adopts them back.

## License

MITNC-1.0 (MIT + NO CLAUDE License). See `LICENSE`.
