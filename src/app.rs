use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use gpui::{
    Bounds, Context, Corners, CursorStyle, Div, ExternalPaths, FocusHandle, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, PinchEvent, Pixels, Point,
    Render, RenderImage, ScrollDelta, ScrollEvent, SvgRenderer, Window, actions, canvas, div,
    point, prelude::*, px, rgb, size,
};
use lumen::core::decode::{self, DecodedFile, RasterImage};
use lumen::core::view::{self, PointF, SizeF, ViewState, ZoomMode};
use lumen::core::{formats, scan};

use crate::single_instance::InstanceServer;

actions!(
    lumen,
    [
        OpenFile,
        PrevImage,
        NextImage,
        FirstImage,
        LastImage,
        ZoomIn,
        ZoomOut,
        ZoomFit,
        ZoomActual
    ]
);

const CANVAS: u32 = 0x0E0F11;
const TEXT: u32 = 0xE7E9EC;
const TEXT_MUTED: u32 = 0x878D96;
const TEXT_NOTICE: u32 = 0xE09494;
const HUD_BG: u32 = 0x1A1C20;

const CACHE_BUDGET_BYTES: usize = 256 * 1024 * 1024;
const ZOOM_KEY_FACTOR: f32 = 1.25;

struct Displayed {
    path: PathBuf,
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}

struct CacheEntry {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    bytes: usize,
    last_used: u64,
}

struct DragState {
    start_pointer: Point<Pixels>,
    start_pan: PointF,
}

pub struct LumenApp {
    focus_handle: FocusHandle,
    entries: Vec<PathBuf>,
    dir: Option<PathBuf>,
    index: usize,
    target: Option<PathBuf>,
    displayed: Option<Displayed>,
    cache: HashMap<PathBuf, CacheEntry>,
    cache_bytes: usize,
    cache_tick: u64,
    in_flight: HashSet<PathBuf>,
    open_generation: u64,
    notice: Option<String>,
    zoom: ZoomMode,
    pan: PointF,
    drag: Option<DragState>,
}

impl LumenApp {
    pub fn new(
        initial: Option<PathBuf>,
        server: Option<InstanceServer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut app = Self {
            focus_handle,
            entries: Vec::new(),
            dir: None,
            index: 0,
            target: None,
            displayed: None,
            cache: HashMap::new(),
            cache_bytes: 0,
            cache_tick: 0,
            in_flight: HashSet::new(),
            open_generation: 0,
            notice: None,
            zoom: ZoomMode::Fit,
            pan: PointF::default(),
            drag: None,
        };
        if let Some(server) = server {
            app.listen_for_instances(server, window, cx);
        }
        if let Some(path) = initial {
            app.open_path(path, cx);
        }
        app
    }

    fn listen_for_instances(
        &mut self,
        server: InstanceServer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = server.into_receiver();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let batches: Vec<Vec<PathBuf>> = receiver.try_iter().collect();
                if batches.is_empty() {
                    continue;
                }
                let updated = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    for batch in batches {
                        if let Some(path) = batch.into_iter().next() {
                            this.open_path(path, cx);
                        }
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn open_file(&mut self, _: &OpenFile, _window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("打开图片".into()),
        });
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| this.open_path(path, cx));
                }
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.notice = Some(format!("打开文件对话框失败：{err}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn on_drop_paths(
        &mut self,
        paths: &ExternalPaths,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        self.open_path(path, cx);
    }

    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if path.is_dir() {
            self.notice = Some(format!(
                "暂不支持直接打开文件夹：{}",
                display_name(&path)
            ));
            cx.notify();
            return;
        }
        let name = display_name(&path);
        if !formats::is_supported_path(&path) {
            self.notice = Some(format!("不支持的格式：{name}"));
            cx.notify();
            return;
        }
        let Some(dir) = path.parent().map(Path::to_path_buf) else {
            self.notice = Some(format!("无法定位文件所在文件夹：{name}"));
            cx.notify();
            return;
        };
        if self.dir.as_deref() == Some(dir.as_path())
            && let Some(index) = self.entries.iter().position(|entry| entry == &path)
        {
            self.show_index(index, cx);
            return;
        }

        self.open_generation += 1;
        let generation = self.open_generation;
        self.target = Some(path.clone());
        self.notice = None;
        let scan_dir = dir.clone();
        let task = cx
            .background_executor()
            .spawn(async move { scan::list_images_in_dir(&scan_dir) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.open_generation != generation {
                    return;
                }
                match result {
                    Ok(entries) => {
                        let found = entries.iter().position(|entry| entry == &path);
                        this.entries = entries;
                        this.dir = Some(dir);
                        if let Some(index) = found {
                            this.show_index(index, cx);
                        } else {
                            this.restore_target_after_failure(
                                format!("当前文件夹没有找到 {name}"),
                                cx,
                            );
                        }
                    }
                    Err(err) => {
                        this.restore_target_after_failure(
                            format!("读取文件夹失败：{err:#}"),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn restore_target_after_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.target = self.displayed.as_ref().map(|displayed| displayed.path.clone());
        self.notice = Some(message);
        cx.notify();
    }

    fn show_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let index = index.min(self.entries.len() - 1);
        let path = self.entries[index].clone();
        self.index = index;
        self.target = Some(path.clone());
        self.notice = None;
        if let Some((image, width, height)) = self.cache_get(&path) {
            self.apply_displayed(path, image, width, height, cx);
        } else {
            self.request_decode(path, cx);
        }
        cx.notify();
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let next = self.index as isize + step;
        if next < 0 || next >= self.entries.len() as isize {
            return;
        }
        self.show_index(next as usize, cx);
    }

    fn on_prev_image(&mut self, _: &PrevImage, _window: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    fn on_next_image(&mut self, _: &NextImage, _window: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }

    fn on_first_image(&mut self, _: &FirstImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.entries.is_empty() {
            self.show_index(0, cx);
        }
    }

    fn on_last_image(&mut self, _: &LastImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.entries.is_empty() {
            self.show_index(self.entries.len() - 1, cx);
        }
    }

    fn request_decode(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.in_flight.insert(path.clone()) {
            return;
        }
        let svg_renderer = cx.svg_renderer();
        let task_path = path.clone();
        let loader = cx.background_executor().spawn(async move {
            let result = load_image(&task_path, svg_renderer);
            (task_path, result)
        });
        cx.spawn(async move |this, cx| {
            let (path, result) = loader.await;
            let _ = this.update(cx, |this, cx| this.on_decoded(path, result, cx));
        })
        .detach();
    }

    fn on_decoded(&mut self, path: PathBuf, result: Result<LoadedImage>, cx: &mut Context<Self>) {
        self.in_flight.remove(&path);
        let is_target = self.target.as_deref() == Some(path.as_path());
        match result {
            Ok(LoadedImage {
                image,
                width,
                height,
            }) => {
                self.cache_insert(path.clone(), image.clone(), width, height, cx);
                if is_target {
                    self.apply_displayed(path, image, width, height, cx);
                }
            }
            Err(err) => {
                if is_target {
                    let message = format!("无法打开 {}：{err:#}", display_name(&path));
                    if let Some(displayed) = &self.displayed {
                        let displayed_path = displayed.path.clone();
                        if let Some(pos) = self.entries.iter().position(|p| p == &displayed_path) {
                            self.index = pos;
                        }
                        self.target = Some(displayed_path);
                    } else {
                        self.target = None;
                    }
                    self.notice = Some(message);
                    cx.notify();
                }
            }
        }
    }

    fn apply_displayed(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) {
        let same = self
            .displayed
            .as_ref()
            .is_some_and(|displayed| displayed.path == path);
        if !same {
            self.displayed = Some(Displayed {
                path,
                image,
                width,
                height,
            });
            self.zoom = ZoomMode::Fit;
            self.pan = PointF::default();
            self.drag = None;
            self.notice = None;
            self.evict_cache(cx);
        }
        self.preload_neighbors(cx);
        cx.notify();
    }

    fn preload_neighbors(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.displayed.as_ref().map(|d| d.path.clone()) else {
            return;
        };
        let Some(index) = self.entries.iter().position(|entry| entry == &current) else {
            return;
        };
        let mut candidates = Vec::with_capacity(2);
        if index > 0 {
            candidates.push(self.entries[index - 1].clone());
        }
        if index + 1 < self.entries.len() {
            candidates.push(self.entries[index + 1].clone());
        }
        for path in candidates {
            if self.cache.contains_key(&path) || self.in_flight.contains(&path) {
                continue;
            }
            self.request_decode(path, cx);
        }
    }

    fn cache_get(&mut self, path: &Path) -> Option<(Arc<RenderImage>, u32, u32)> {
        self.cache_tick += 1;
        let tick = self.cache_tick;
        let entry = self.cache.get_mut(path)?;
        entry.last_used = tick;
        Some((entry.image.clone(), entry.width, entry.height))
    }

    fn cache_insert(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) {
        let bytes = width as usize * height as usize * 4;
        if let Some(old) = self.cache.remove(&path) {
            self.cache_bytes = self.cache_bytes.saturating_sub(old.bytes);
            cx.drop_image(old.image, None);
        }
        self.cache_tick += 1;
        self.cache.insert(
            path,
            CacheEntry {
                image,
                width,
                height,
                bytes,
                last_used: self.cache_tick,
            },
        );
        self.cache_bytes += bytes;
        self.evict_cache(cx);
    }

    fn evict_cache(&mut self, cx: &mut Context<Self>) {
        let pinned = self.displayed.as_ref().map(|displayed| displayed.path.clone());
        while self.cache_bytes > CACHE_BUDGET_BYTES {
            let victim = self
                .cache
                .iter()
                .filter(|(path, _)| pinned.as_ref() != Some(*path))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(path, _)| path.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(entry) = self.cache.remove(&victim) {
                self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
                cx.drop_image(entry.image, None);
            }
        }
    }

    fn view_state(&self) -> ViewState {
        ViewState {
            zoom: self.zoom,
            pan: self.pan,
        }
    }

    fn image_size(&self) -> Option<SizeF> {
        self.displayed.as_ref().map(|displayed| SizeF {
            width: displayed.width as f32,
            height: displayed.height as f32,
        })
    }

    fn zoom_at_point(&mut self, factor: f32, cursor: Point<Pixels>, window: &Window) -> bool {
        let Some(image_size) = self.image_size() else {
            return false;
        };
        let viewport = viewport_size(window);
        let cursor_from_center = PointF {
            x: f32::from(cursor.x) - viewport.width / 2.0,
            y: f32::from(cursor.y) - viewport.height / 2.0,
        };
        let next = view::zoom_at(
            self.view_state(),
            viewport,
            image_size,
            window.scale_factor(),
            cursor_from_center,
            factor,
        );
        if next == self.view_state() {
            return false;
        }
        self.zoom = next.zoom;
        self.pan = next.pan;
        true
    }

    fn zoom_at_center(&mut self, factor: f32, window: &Window, cx: &mut Context<Self>) {
        let size = window.viewport_size();
        let center = point(size.width / 2.0, size.height / 2.0);
        if self.zoom_at_point(factor, center, window) {
            cx.notify();
        }
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(ZOOM_KEY_FACTOR, window, cx);
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(1.0 / ZOOM_KEY_FACTOR, window, cx);
    }

    fn on_zoom_fit(&mut self, _: &ZoomFit, _window: &mut Window, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.zoom = ZoomMode::Fit;
            self.pan = PointF::default();
            self.drag = None;
            cx.notify();
        }
    }

    fn on_zoom_actual(&mut self, _: &ZoomActual, _window: &mut Window, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.zoom = ZoomMode::Fixed(1.0);
            self.pan = PointF::default();
            self.drag = None;
            cx.notify();
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.displayed.is_none() || event.button != MouseButton::Left {
            return;
        }
        if event.click_count >= 2 {
            self.zoom = match self.zoom {
                ZoomMode::Fit => ZoomMode::Fixed(1.0),
                ZoomMode::Fixed(_) => ZoomMode::Fit,
            };
            self.pan = PointF::default();
            self.drag = None;
            cx.notify();
            return;
        }
        let Some(image_size) = self.image_size() else {
            return;
        };
        let start_pan = view::resolve(
            self.view_state(),
            viewport_size(window),
            image_size,
            window.scale_factor(),
        )
        .pan;
        self.drag = Some(DragState {
            start_pointer: event.position,
            start_pan,
        });
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            cx.notify();
            return;
        }
        let Some(image_size) = self.image_size() else {
            return;
        };
        let dx = f32::from(event.position.x) - f32::from(drag.start_pointer.x);
        let dy = f32::from(event.position.y) - f32::from(drag.start_pointer.y);
        let candidate = PointF {
            x: drag.start_pan.x + dx,
            y: drag.start_pan.y + dy,
        };
        let viewport = viewport_size(window);
        let pixel_scale = window.scale_factor();
        let scale = view::effective_scale(
            ViewState {
                zoom: self.zoom,
                pan: drag.start_pan,
            },
            viewport,
            image_size,
            pixel_scale,
        );
        let pan = view::clamp_pan(candidate, scale, viewport, image_size, pixel_scale);
        if pan != self.pan {
            self.pan = pan;
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let steps = match event.delta {
            ScrollDelta::Lines(delta) => delta.y / 3.0,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / 60.0,
        };
        if steps.abs() < f32::EPSILON {
            return;
        }
        let factor = 1.15_f32.powf(steps);
        if self.zoom_at_point(factor, event.position, window) {
            cx.notify();
        }
    }

    fn on_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let factor = (1.0 + event.delta).clamp(0.1, 10.0);
        if self.zoom_at_point(factor, event.position, window) {
            cx.notify();
        }
    }

    fn hud(&self, window: &Window) -> Option<(String, bool)> {
        if let Some(notice) = &self.notice {
            return Some((notice.clone(), true));
        }
        let displayed = self.displayed.as_ref()?;
        let shown_path = self
            .target
            .as_deref()
            .unwrap_or(displayed.path.as_path());
        let mut parts = vec![display_name(shown_path)];
        if !self.entries.is_empty() {
            parts.push(format!("{} / {}", self.index + 1, self.entries.len()));
        }
        parts.push(format!("{} × {}", displayed.width, displayed.height));
        let image_size = SizeF {
            width: displayed.width as f32,
            height: displayed.height as f32,
        };
        let scale = view::effective_scale(
            self.view_state(),
            viewport_size(window),
            image_size,
            window.scale_factor(),
        );
        parts.push(format!("{}%", (scale * 100.0).round() as i32));
        if self
            .target
            .as_deref()
            .is_some_and(|target| target != displayed.path.as_path())
        {
            parts.push("解码中…".into());
        }
        Some((parts.join(" · "), false))
    }
}

struct LoadedImage {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}

fn load_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    let decoded = decode::decode_file(path)?;
    let image = match decoded {
        DecodedFile::Raster(raster) => raster_to_render_image(raster)?,
        DecodedFile::Svg(bytes) => svg_renderer.render_single_frame(&bytes, 1.0)?,
    };
    let size = image.size(0);
    Ok(LoadedImage {
        image,
        width: size.width.0 as u32,
        height: size.height.0 as u32,
    })
}

fn raster_to_render_image(raster: RasterImage) -> Result<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(raster.width, raster.height, raster.bgra)
        .ok_or_else(|| anyhow!("像素缓冲区尺寸不符"))?;
    let frame = image::Frame::new(buffer);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn viewport_size(window: &Window) -> SizeF {
    let viewport = window.viewport_size();
    SizeF {
        width: f32::from(viewport.width),
        height: f32::from(viewport.height),
    }
}

fn empty_state(title: String, hint: Option<&str>) -> Div {
    let mut element = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(div().text_lg().text_color(rgb(TEXT)).child(title));
    if let Some(hint) = hint {
        element = element.child(
            div()
                .text_sm()
                .text_color(rgb(TEXT_MUTED))
                .child(hint.to_owned()),
        );
    }
    element
}

impl Render for LumenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hud = self.hud(window);

        let body = if let Some(displayed) = &self.displayed {
            let viewport = viewport_size(window);
            let pixel_scale = window.scale_factor();
            let image_size = SizeF {
                width: displayed.width as f32,
                height: displayed.height as f32,
            };
            let state = ViewState {
                zoom: self.zoom,
                pan: self.pan,
            };
            let resolved = view::resolve(state, viewport, image_size, pixel_scale);
            let logical_width = image_size.width * resolved.scale / pixel_scale;
            let logical_height = image_size.height * resolved.scale / pixel_scale;
            let pannable = logical_width > viewport.width + 0.5
                || logical_height > viewport.height + 0.5;
            let cursor = if self.drag.is_some() {
                CursorStyle::ClosedHand
            } else if pannable {
                CursorStyle::OpenHand
            } else {
                CursorStyle::Arrow
            };
            let image = displayed.image.clone();

            div()
                .id("lumen-viewer")
                .size_full()
                .overflow_hidden()
                .cursor(cursor)
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_scroll(cx.listener(Self::on_scroll))
                .on_pinch(cx.listener(Self::on_pinch))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let pixel_scale = window.scale_factor();
                            let viewport = viewport_size(window);
                            let resolved = view::resolve(state, viewport, image_size, pixel_scale);
                            let width = image_size.width * resolved.scale / pixel_scale;
                            let height = image_size.height * resolved.scale / pixel_scale;
                            let origin_x = f32::from(bounds.origin.x)
                                + f32::from(bounds.size.width) / 2.0
                                + resolved.pan.x
                                - width / 2.0;
                            let origin_y = f32::from(bounds.origin.y)
                                + f32::from(bounds.size.height) / 2.0
                                + resolved.pan.y
                                - height / 2.0;
                            let image_bounds = Bounds {
                                origin: point(px(origin_x), px(origin_y)),
                                size: size(px(width), px(height)),
                            };
                            let _ = window.paint_image(
                                bounds,
                                image_bounds,
                                Corners::default(),
                                image,
                                0,
                                false,
                            );
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        } else if let Some(notice) = &self.notice {
            empty_state(
                notice.clone(),
                Some("把图片或 SVG 拖到这里 · 或按 Ctrl+O 打开文件"),
            )
            .into_any_element()
        } else if let Some(target) = &self.target {
            empty_state(format!("正在打开 {}", display_name(target)), None).into_any_element()
        } else {
            empty_state(
                "把图片或 SVG 拖到这里".into(),
                Some("或按 Ctrl+O 打开文件 · 支持 JPEG / PNG / WebP / GIF / BMP / ICO / TIFF / SVG"),
            )
            .into_any_element()
        };

        let mut root = div()
            .id("lumen-root")
            .relative()
            .size_full()
            .bg(rgb(CANVAS))
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .track_focus(&self.focus_handle)
            .on_drop(cx.listener(Self::on_drop_paths))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::on_prev_image))
            .on_action(cx.listener(Self::on_next_image))
            .on_action(cx.listener(Self::on_first_image))
            .on_action(cx.listener(Self::on_last_image))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_fit))
            .on_action(cx.listener(Self::on_zoom_actual))
            .child(body);

        if let Some((line, is_notice)) = hud {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(14.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(rgb(HUD_BG))
                            .text_xs()
                            .text_color(rgb(if is_notice { TEXT_NOTICE } else { TEXT_MUTED }))
                            .child(line),
                    ),
            );
        }
        root
    }
}
