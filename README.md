# lumen

Windows-first image viewer built with [GPUI](https://github.com/zed-industries/gpui).

## Run

```sh
cargo run --release -- path/to/image.jpg
```

Supported formats: JPEG, PNG, WebP, GIF, APNG, BMP, ICO, CUR, TIFF, Netpbm (PBM/PGM/PPM), Radiance HDR, SVG, WebM (Windows Media Foundation).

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
| `F10` | Toggle borderless pin mode (`Esc` exits, drag moves the pinned image) |
| `Ctrl+C` | Copy the current image to the clipboard |
| `Ctrl+Shift+S` | Save As with format conversion, quality and estimated size |
| `Ctrl+E` | Light editor: rotate / mirror / crop / mosaic / annotate |
| `F2` | Rename the current image |
| `Delete` | Move the current image to the Recycle Bin and show the next image |
| Right click | Image menu: copy image / copy path / save as / edit / reveal in Explorer / set as wallpaper / borderless mode / rename / delete |
| Mouse wheel | Zoom at cursor |
| Drag | Pan when zoomed (normal mode), move the pinned image (borderless) |
| Double click | Toggle fit / 100% |
| `Esc` | Close menu / settings, exit borderless |

Launching `lumen` again forwards the file to the running window.

## Notes

- Save As suggests `_copy` for same-name copies and `_edited` for edits, adding `_2`, `_3` and so on to avoid collisions. Exports in the current folder appear in the filmstrip. Click 打开 in the success message to view the saved file.
- The window uses a custom-drawn title bar (drag, double-click maximize, Snap layouts, minimize / maximize / close are native Windows behaviors).
- The title bar offers editing and borderless mode. Hover over the filename for its full path. The bottom bar shows image details, navigation and zoom controls, with a compact layout for narrow windows.
- In folders with multiple images, move the pointer to the bottom of the viewer to reveal thumbnails. Scroll over the strip to browse without changing the current image. Use the title bar to pin the strip below the image, or choose 自动 / 固定 / 关闭 in 设置 → 浏览 → 缩略图栏.
- Borderless mode pins the image directly on the screen as an always-on-top transparent window: no frame, shadow or background, so transparent pixels show the desktop. Entering borderless keeps the image at its current on-screen size and zoom (the window wraps the displayed image instead of expanding to the screen). The window always matches the scaled image: zooming (wheel at cursor, `+`/`-`, double click) scales the image and its window together, `0` fits within the original window's viewer area around the current center, dragging moves the pinned image, and switching images re-fits within that same area. Only the filename, zoom percentage and pin / minimize / exit buttons appear when the pointer approaches the top edge of the image, and previous / next buttons appear near the left / right edges; source pixels (including any baked borders) are kept as-is, and F11 and right-click menu are inactive while borderless.
- Settings live in `%APPDATA%\lumen\settings.json` (UI font, canvas color, zoom OSD, interaction quality, default zoom, fit upscaling, preload, animation autoplay, memory cache budget, window bounds).
- Thumbnails are cached in `%LOCALAPPDATA%\lumen\thumbs`; settings → 性能 can clear the cache.
- Settings → 文件关联 lists formats by category (位图图像 / 矢量图形 / 视频与动画); toggle the formats to register, then 注册 writes only those to Explorer's "Open with" entries and registered-app capabilities (without overwriting existing per-extension default ProgIDs) and refreshes the shell. Use 设为默认… to open Lumen's Default Apps page or pick Lumen once under Open with → Always; 取消注册 removes all Lumen entries.
- GIF / WebP / APNG / WebM animations play automatically (animations over 256 MB decode budgets fall back to the first frame; WebM is capped at 1200 frames and drops alpha).
- The light editor (`Ctrl+E` or right-click → 编辑 → submenu) works directly on the image in the current window: picking a tool (选择 / 裁剪 / 马赛克 / 矩形 / 椭圆 / 箭头 / 文字) enters edit mode with that tool active, and a floating toolbar above the image shows undo / reset and cancel / Save As only. Tools, rotate / mirror, color and stroke width (text size) are chosen from the context menus (the 编辑 submenu selects tools; right-click while editing opens the edit menu). Zoom and pan still work (drag with 选择). The text tool shows a small input below the toolbar. Save As exports the current draft without modifying the original. Canceling Save As returns to the editor with undo history intact. A successful export closes the editor. Animated / multi-frame images are not editable yet.
- SVG is rasterized to a 1024–4096 px long side so zooming stays sharp.
- Images above 64 megapixels are decoded downscaled (oversized JPEGs via reduced-IDCT); the bottom bar shows `已降采样 原尺寸`.
