# lumen

Windows-first image viewer built with [GPUI](https://github.com/zed-industries/gpui).

## Run

```sh
cargo run --release -- path/to/image.jpg
```

Supported formats: JPEG, PNG, WebP, GIF, BMP, ICO, TIFF, SVG.

## Shortcuts

| Key | Action |
| --- | --- |
| `Ctrl+O` | Open file |
| `Ctrl+Shift+O` | Open folder |
| `Left` / `Right` / `Up` / `Down` / `Space` | Previous / next image |
| `Home` / `End` | First / last image |
| `0` | Fit to window |
| `1` | Actual size (100%) |
| `=` / `-` | Zoom in / out |
| Mouse wheel | Zoom at cursor |
| Drag | Pan when zoomed |
| Double click | Toggle fit / 100% |

Launching `lumen` again forwards the file to the running window.

## Notes

- Hover reveals the top info pill, filmstrip and `⋯` menu; they hide after 2.5s of idle mouse.
- Thumbnails are cached in `%LOCALAPPDATA%\lumen\thumbs`.
- The `⋯` menu can register/unregister Lumen under Explorer's "Open with" entries (HKCU only).
