# lumen

Windows-first image viewer built with [GPUI](https://github.com/zed-industries/gpui).

## Run

```sh
cargo run --release -- path/to/image.jpg
```

Supported formats: JPEG, PNG, WebP, GIF, BMP, ICO, TIFF, SVG, WebM (Windows Media Foundation).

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
- GIF / WebP / APNG animations play automatically (animations over 256 MB decode budgets fall back to the first frame).
- SVG is rasterized to a 1024–4096 px long side so zooming stays sharp.
- Images above 64 megapixels are decoded downscaled (oversized JPEGs via reduced-IDCT); the info pill shows `已降采样 原尺寸`.
