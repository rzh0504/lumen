# lumen

Windows-first image viewer built with [GPUI](https://github.com/zed-industries/gpui).

## Run

```sh
cargo run --release -- path/to/image.jpg
```

Supported formats: JPEG, PNG, WebP, GIF, APNG, BMP, ICO, TIFF, SVG, WebM (Windows Media Foundation).

## Shortcuts

| Key | Action |
| --- | --- |
| `Ctrl+O` | Open file |
| `Ctrl+Shift+O` | Open folder |
| `Ctrl+,` | Open settings |
| `Left` / `Right` / `Up` / `Down` / `Space` | Previous / next image |
| `Home` / `End` | First / last image |
| `0` | Fit to window |
| `1` | Actual size (100%) |
| `=` / `-` | Zoom in / out |
| `F11` | Toggle fullscreen |
| Mouse wheel | Zoom at cursor |
| Drag | Pan when zoomed |
| Double click | Toggle fit / 100% |
| `Esc` | Close menu / settings |

Launching `lumen` again forwards the file to the running window.

## Notes

- The window uses a custom-drawn title bar (drag, double-click maximize, Snap layouts, minimize / maximize / close are native Windows behaviors).
- Layout follows Windows 11 Photos: title bar, viewer, filmstrip (multi-image folders) and bottom bar with metadata, zoom slider and zoom presets.
- Settings live in `%APPDATA%\lumen\settings.json` (UI font, canvas color, default zoom, fit upscaling, preload, animation autoplay, memory cache budget, window bounds).
- Thumbnails are cached in `%LOCALAPPDATA%\lumen\thumbs`; settings → 性能 can clear the cache.
- Settings → 文件关联 can register/unregister Lumen under Explorer's "Open with" entries (HKCU only).
- GIF / WebP / APNG / WebM animations play automatically (animations over 256 MB decode budgets fall back to the first frame; WebM is capped at 1200 frames and drops alpha).
- SVG is rasterized to a 1024–4096 px long side so zooming stays sharp.
- Images above 64 megapixels are decoded downscaled (oversized JPEGs via reduced-IDCT); the bottom bar shows `已降采样 原尺寸`.
