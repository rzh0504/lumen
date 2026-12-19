use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Corners, CursorStyle, Div, ExternalPaths, FocusHandle,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, PinchEvent,
    Pixels, Point, Render, RenderImage, ScrollDelta, ScrollEvent, SvgRenderer, Window, actions,
    canvas, div, point, prelude::*, px, rgb, size,
};
use lumen::core::decode::{self, DecodedFile, RasterImage};
use lumen::core::thumbs;
use lumen::core::view::{self, PointF, SizeF, ViewState, ZoomMode};
use lumen::core::{formats, scan};

use crate::single_instance::InstanceServer;

actions!(
    lumen,
    [
        OpenFile,
        OpenFolder,
        CloseMenu,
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
const TEXT_SUCCESS: u32 = 0x9BD3A8;
const PILL_BG: u32 = 0x17191D;
const PILL_BORDER: u32 = 0x262A31;
const MENU_BG: u32 = 0x1B1E23;
const HOVER_BG: u32 = 0x272B33;
const THUMB_PLACEHOLDER: u32 = 0x23262B;
const THUMB_RING: u32 = 0xD7DBE1;

const CACHE_BUDGET_BYTES: usize = 256 * 1024 * 1024;
const ZOOM_KEY_FACTOR: f32 = 1.25;
const CHROME_HIDE_DELAY: Duration = Duration::from_millis(2500);
const FILMSTRIP_WINDOW: usize = 9;
const THUMB_WORKERS: usize = 2;
const SVG_MIN_LONG_SIDE: u32 = 1024;
const SVG_MAX_LONG_SIDE: u32 = 4096;

struct Displayed {
    path: PathBuf,
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
}

struct CacheEntry {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
    bytes: usize,
    last_used: u64,
}

struct CachedImage {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
}

struct DragState {
    start_pointer: Point<Pixels>,
    start_pan: PointF,
}

struct Notice {
    message: String,
    error: bool,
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
    notice: Option<Notice>,
    zoom: ZoomMode,
    pan: PointF,
    drag: Option<DragState>,
    anim_frame: usize,
    anim_generation: u64,
    chrome_visible: bool,
    chrome_hovered: bool,
    last_activity: Instant,
    hide_task_running: bool,
    menu_open: bool,
    thumbs: HashMap<PathBuf, Arc<RenderImage>>,
    thumb_failed: HashSet<PathBuf>,
    thumb_requested: HashSet<PathBuf>,
    thumb_queue: VecDeque<PathBuf>,
    thumbs_in_flight: usize,
    thumbs_generation: u64,
    thumb_cache_dir: PathBuf,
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
            anim_frame: 0,
            anim_generation: 0,
            chrome_visible: false,
            chrome_hovered: false,
            last_activity: Instant::now(),
            hide_task_running: false,
            menu_open: false,
            thumbs: HashMap::new(),
            thumb_failed: HashSet::new(),
            thumb_requested: HashSet::new(),
            thumb_queue: VecDeque::new(),
            thumbs_in_flight: 0,
            thumbs_generation: 0,
            thumb_cache_dir: thumbs::default_cache_dir(),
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
                            this.open_any_path(path, cx);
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

    // ----- notices -----

    fn set_error_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            message,
            error: true,
        });
        cx.notify();
    }

    fn set_info_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            message,
            error: false,
        });
        self.note_activity(cx);
        cx.notify();
    }

    fn restore_target_after_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.target = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.path.clone());
        self.set_error_notice(message, cx);
    }

    // ----- open / drop -----

    fn pick_file(&mut self, cx: &mut Context<Self>) {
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
                    this.set_error_notice(format!("打开文件对话框失败：{err}"), cx);
                });
            }
        })
        .detach();
    }

    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("打开文件夹".into()),
        });
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| this.open_folder(path, cx));
                }
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.set_error_notice(format!("打开文件夹对话框失败：{err}"), cx);
                });
            }
        })
        .detach();
    }

    fn on_open_file(&mut self, _: &OpenFile, _window: &mut Window, cx: &mut Context<Self>) {
        self.pick_file(cx);
    }

    fn on_open_folder(&mut self, _: &OpenFolder, _window: &mut Window, cx: &mut Context<Self>) {
        self.pick_folder(cx);
    }

    fn on_close_menu(&mut self, _: &CloseMenu, _window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.menu_open = false;
            cx.notify();
        }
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
        self.open_any_path(path, cx);
    }

    fn open_any_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if path.is_dir() {
            self.open_folder(path, cx);
        } else {
            self.open_path(path, cx);
        }
    }

    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if path.is_dir() {
            self.open_folder(path, cx);
            return;
        }
        let name = display_name(&path);
        if !formats::is_supported_path(&path) {
            self.set_error_notice(format!("不支持的格式：{name}"), cx);
            return;
        }
        let Some(dir) = path.parent().map(Path::to_path_buf) else {
            self.set_error_notice(format!("无法定位文件所在文件夹：{name}"), cx);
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
                        this.reset_thumbs();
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
                        this.restore_target_after_failure(format!("读取文件夹失败：{err:#}"), cx);
                    }
                }
            });
        })
        .detach();
        if self.displayed.is_some() {
            self.note_activity(cx);
        }
        cx.notify();
    }

    fn open_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        self.open_generation += 1;
        let generation = self.open_generation;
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
                    Ok(entries) if entries.is_empty() => {
                        this.restore_target_after_failure(
                            format!("文件夹里没有支持的图片：{}", display_name(&dir)),
                            cx,
                        );
                    }
                    Ok(entries) => {
                        this.dir = Some(dir);
                        this.entries = entries;
                        this.reset_thumbs();
                        this.show_index(0, cx);
                    }
                    Err(err) => {
                        this.restore_target_after_failure(format!("读取文件夹失败：{err:#}"), cx);
                    }
                }
            });
        })
        .detach();
        if self.displayed.is_some() {
            self.note_activity(cx);
        }
        cx.notify();
    }

    // ----- navigation -----

    fn show_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let index = index.min(self.entries.len() - 1);
        let path = self.entries[index].clone();
        self.index = index;
        self.target = Some(path.clone());
        self.notice = None;
        self.ensure_visible_thumbs(cx);
        self.note_activity(cx);
        if let Some(cached) = self.cache_get(&path) {
            self.apply_displayed(
                path,
                cached.image,
                cached.width,
                cached.height,
                cached.downsampled_from,
                cx,
            );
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

    // ----- image decoding -----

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
                downsampled_from,
            }) => {
                self.cache_insert(
                    path.clone(),
                    image.clone(),
                    width,
                    height,
                    downsampled_from,
                    cx,
                );
                if is_target {
                    self.apply_displayed(path, image, width, height, downsampled_from, cx);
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
                    self.set_error_notice(message, cx);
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
        downsampled_from: Option<(u32, u32)>,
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
                downsampled_from,
            });
            self.zoom = ZoomMode::Fit;
            self.pan = PointF::default();
            self.drag = None;
            self.notice = None;
            self.anim_frame = 0;
            self.anim_generation += 1;
            self.start_animation(cx);
            self.evict_cache(cx);
        }
        self.preload_neighbors(cx);
        self.ensure_visible_thumbs(cx);
        self.note_activity(cx);
        cx.notify();
    }

    fn start_animation(&mut self, cx: &mut Context<Self>) {
        let frame_count = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.image.frame_count())
            .unwrap_or(0);
        if frame_count <= 1 {
            return;
        }
        let generation = self.anim_generation;
        cx.spawn(async move |this, cx| loop {
            let delay = match this.update(cx, |this, _cx| {
                if this.anim_generation != generation {
                    return None;
                }
                let displayed = this.displayed.as_ref()?;
                let count = displayed.image.frame_count();
                if count <= 1 {
                    return None;
                }
                let frame = this.anim_frame % count;
                let (numer, denom) = displayed.image.delay(frame).numer_denom_ms();
                let millis = if denom == 0 {
                    100
                } else {
                    (numer as u64 / denom as u64).max(20)
                };
                Some(Duration::from_millis(millis))
            }) {
                Ok(Some(delay)) => delay,
                _ => break,
            };
            cx.background_executor().timer(delay).await;
            let advanced = this.update(cx, |this, cx| {
                if this.anim_generation != generation {
                    return false;
                }
                let Some(displayed) = this.displayed.as_ref() else {
                    return false;
                };
                let count = displayed.image.frame_count();
                if count <= 1 {
                    return false;
                }
                this.anim_frame = (this.anim_frame + 1) % count;
                cx.notify();
                true
            });
            if !matches!(advanced, Ok(true)) {
                break;
            }
        })
        .detach();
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

    fn cache_get(&mut self, path: &Path) -> Option<CachedImage> {
        self.cache_tick += 1;
        let tick = self.cache_tick;
        let entry = self.cache.get_mut(path)?;
        entry.last_used = tick;
        Some(CachedImage {
            image: entry.image.clone(),
            width: entry.width,
            height: entry.height,
            downsampled_from: entry.downsampled_from,
        })
    }

    fn cache_insert(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        downsampled_from: Option<(u32, u32)>,
        cx: &mut Context<Self>,
    ) {
        let bytes =
            width as usize * height as usize * 4 * image.frame_count().max(1);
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
                downsampled_from,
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

    // ----- thumbnails -----

    fn reset_thumbs(&mut self) {
        self.thumbs_generation += 1;
        self.thumbs.clear();
        self.thumb_failed.clear();
        self.thumb_requested.clear();
        self.thumb_queue.clear();
    }

    fn filmstrip_range(&self) -> Range<usize> {
        let len = self.entries.len();
        if len == 0 {
            return 0..0;
        }
        let start = if len <= FILMSTRIP_WINDOW {
            0
        } else {
            self.index
                .saturating_sub(FILMSTRIP_WINDOW / 2)
                .min(len - FILMSTRIP_WINDOW)
        };
        start..(start + FILMSTRIP_WINDOW).min(len)
    }

    fn ensure_visible_thumbs(&mut self, cx: &mut Context<Self>) {
        let range = self.filmstrip_range();
        if range.is_empty() {
            return;
        }
        let center = self.index;
        let mut order: Vec<usize> = range.collect();
        order.sort_by_key(|&i| (i as isize - center as isize).unsigned_abs());
        for i in order {
            let path = self.entries[i].clone();
            if self.thumbs.contains_key(&path)
                || self.thumb_failed.contains(&path)
                || !self.thumb_requested.insert(path.clone())
            {
                continue;
            }
            self.thumb_queue.push_back(path);
        }
        self.pump_thumb_queue(cx);
    }

    fn pump_thumb_queue(&mut self, cx: &mut Context<Self>) {
        while self.thumbs_in_flight < THUMB_WORKERS {
            let Some(path) = self.thumb_queue.pop_front() else {
                break;
            };
            self.thumbs_in_flight += 1;
            let generation = self.thumbs_generation;
            let svg_renderer = cx.svg_renderer();
            let cache_dir = self.thumb_cache_dir.clone();
            let task_path = path.clone();
            let loader = cx.background_executor().spawn(async move {
                let result = load_thumbnail(&task_path, svg_renderer, &cache_dir);
                (task_path, result)
            });
            cx.spawn(async move |this, cx| {
                let (path, result) = loader.await;
                let _ = this.update(cx, |this, cx| {
                    this.on_thumb_loaded(generation, path, result, cx);
                });
            })
            .detach();
        }
    }

    fn on_thumb_loaded(
        &mut self,
        generation: u64,
        path: PathBuf,
        result: Result<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        self.thumbs_in_flight = self.thumbs_in_flight.saturating_sub(1);
        if generation == self.thumbs_generation {
            self.thumb_requested.remove(&path);
            match result {
                Ok(image) => {
                    self.thumbs.insert(path, image);
                    cx.notify();
                }
                Err(_) => {
                    self.thumb_failed.insert(path);
                }
            }
        }
        self.pump_thumb_queue(cx);
    }

    // ----- chrome visibility / menu -----

    fn note_activity(&mut self, cx: &mut Context<Self>) {
        if self.displayed.is_none() {
            return;
        }
        self.last_activity = Instant::now();
        if !self.chrome_visible {
            self.chrome_visible = true;
            cx.notify();
        }
        self.ensure_hide_task(cx);
    }

    fn ensure_hide_task(&mut self, cx: &mut Context<Self>) {
        if self.hide_task_running {
            return;
        }
        self.hide_task_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.menu_open || this.chrome_hovered {
                        this.last_activity = Instant::now();
                        return true;
                    }
                    if !this.chrome_visible {
                        this.hide_task_running = false;
                        return false;
                    }
                    if this.last_activity.elapsed() >= CHROME_HIDE_DELAY {
                        this.chrome_visible = false;
                        this.hide_task_running = false;
                        cx.notify();
                        return false;
                    }
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_chrome_hover(&mut self, hovered: &bool, _window: &mut Window, cx: &mut Context<Self>) {
        self.chrome_hovered = *hovered;
        if *hovered {
            self.last_activity = Instant::now();
            self.ensure_hide_task(cx);
        }
    }

    fn on_menu_button(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = !self.menu_open;
        self.chrome_visible = true;
        self.last_activity = Instant::now();
        self.ensure_hide_task(cx);
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_open = false;
        cx.notify();
    }

    fn register_associations(&mut self, cx: &mut Context<Self>) {
        match crate::associations::register() {
            Ok(()) => self.set_info_notice("已注册到资源管理器「打开方式」".into(), cx),
            Err(err) => self.set_error_notice(format!("注册文件关联失败：{err:#}"), cx),
        }
    }

    fn unregister_associations(&mut self, cx: &mut Context<Self>) {
        match crate::associations::unregister() {
            Ok(()) => self.set_info_notice("已取消文件关联注册".into(), cx),
            Err(err) => self.set_error_notice(format!("取消文件关联注册失败：{err:#}"), cx),
        }
    }

    // ----- zoom / pan -----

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
            self.note_activity(cx);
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
            self.note_activity(cx);
            cx.notify();
        }
    }

    fn on_zoom_actual(&mut self, _: &ZoomActual, _window: &mut Window, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.zoom = ZoomMode::Fixed(1.0);
            self.pan = PointF::default();
            self.drag = None;
            self.note_activity(cx);
            cx.notify();
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.menu_open = false;
            cx.notify();
            return;
        }
        if self.displayed.is_none() || event.button != MouseButton::Left {
            return;
        }
        self.note_activity(cx);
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
        self.note_activity(cx);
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
            self.note_activity(cx);
            cx.notify();
        }
    }

    fn on_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let factor = (1.0 + event.delta).clamp(0.1, 10.0);
        if self.zoom_at_point(factor, event.position, window) {
            self.note_activity(cx);
            cx.notify();
        }
    }
}

struct LoadedImage {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
}

fn load_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    match decode::decode_file(path)? {
        DecodedFile::Raster(raster) => {
            let downsampled_from = raster.downsampled_from;
            let width = raster.width;
            let height = raster.height;
            Ok(LoadedImage {
                image: raster_to_render_image(raster)?,
                width,
                height,
                downsampled_from,
            })
        }
        DecodedFile::Animation(animation) => {
            let first = animation.frames.first().context("动画没有帧")?;
            let width = first.image.width;
            let height = first.image.height;
            let mut frames = Vec::with_capacity(animation.frames.len());
            for frame in animation.frames {
                let buffer =
                    image::RgbaImage::from_raw(frame.image.width, frame.image.height, frame.image.bgra)
                        .ok_or_else(|| anyhow!("像素缓冲区尺寸不符"))?;
                frames.push(image::Frame::from_parts(
                    buffer,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(frame.delay_ms, 1),
                ));
            }
            Ok(LoadedImage {
                image: Arc::new(RenderImage::new(frames)),
                width,
                height,
                downsampled_from: None,
            })
        }
        DecodedFile::Svg(bytes) => {
            let mut image = svg_renderer.render_single_frame(&bytes, 1.0)?;
            let size = image.size(0);
            let longest = (size.width.0.max(0) as u32).max(size.height.0.max(0) as u32);
            let scale = if longest > 0 && longest < SVG_MIN_LONG_SIDE {
                SVG_MIN_LONG_SIDE as f32 / longest as f32
            } else if longest > SVG_MAX_LONG_SIDE {
                SVG_MAX_LONG_SIDE as f32 / longest as f32
            } else {
                1.0
            };
            if (scale - 1.0).abs() > f32::EPSILON {
                image = svg_renderer.render_single_frame(&bytes, scale)?;
            }
            let size = image.size(0);
            Ok(LoadedImage {
                image,
                width: size.width.0.max(0) as u32,
                height: size.height.0.max(0) as u32,
                downsampled_from: None,
            })
        }
    }
}

fn load_thumbnail(path: &Path, svg_renderer: SvgRenderer, cache_dir: &Path) -> Result<Arc<RenderImage>> {
    let meta = std::fs::metadata(path)?;
    let key = thumbs::thumb_key(path, meta.modified().ok(), meta.len());
    let cache_path = thumbs::cache_file(cache_dir, &key);
    if let Ok(data) = std::fs::read(&cache_path)
        && let Some((width, height, bgra)) = thumbs::decode_thumb(&data)
        && let Ok(image) = raster_to_render_image(RasterImage {
            width,
            height,
            bgra,
            downsampled_from: None,
        })
    {
        return Ok(image);
    }

    let decoded = decode::decode_still_file(path)?;
    let raster = match decoded {
        DecodedFile::Raster(raster) => raster,
        DecodedFile::Svg(bytes) => {
            let mut image = svg_renderer.render_single_frame(&bytes, 1.0)?;
            let size = image.size(0);
            let longest = (size.width.0.max(0) as u32).max(size.height.0.max(0) as u32);
            if longest > 0 && longest < thumbs::THUMB_MAX_WIDTH {
                let scale = (thumbs::THUMB_MAX_WIDTH as f32 / longest as f32).min(8.0);
                image = svg_renderer.render_single_frame(&bytes, scale)?;
            }
            let size = image.size(0);
            let width = size.width.0.max(0) as u32;
            let height = size.height.0.max(0) as u32;
            let bgra = image.as_bytes(0).context("SVG 光栅化为空")?.to_vec();
            RasterImage {
                width,
                height,
                bgra,
                downsampled_from: None,
            }
        }
        DecodedFile::Animation(_) => anyhow::bail!("缩略图只解码首帧"),
    };
    let thumb = thumbs::resize_bgra(
        &raster.bgra,
        raster.width,
        raster.height,
        thumbs::THUMB_MAX_WIDTH,
        thumbs::THUMB_MAX_HEIGHT,
    )?;
    let data = thumbs::encode_thumb(thumb.width, thumb.height, &thumb.bgra);
    thumbs::save_thumb(cache_dir, &key, &data);
    raster_to_render_image(thumb)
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

fn thumbnail_element(image: Arc<RenderImage>) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let image_size = image.size(0);
            let image_width = image_size.width.0.max(1) as f32;
            let image_height = image_size.height.0.max(1) as f32;
            let box_width = f32::from(bounds.size.width);
            let box_height = f32::from(bounds.size.height);
            let scale = (box_width / image_width).min(box_height / image_height);
            let width = image_width * scale;
            let height = image_height * scale;
            let image_bounds = Bounds {
                origin: point(
                    bounds.origin.x + px((box_width - width) / 2.0),
                    bounds.origin.y + px((box_height - height) / 2.0),
                ),
                size: size(px(width), px(height)),
            };
            let corner_radius = px(6.);
            let corners = Corners {
                top_left: corner_radius,
                top_right: corner_radius,
                bottom_right: corner_radius,
                bottom_left: corner_radius,
            };
            let _ = window.paint_image(bounds, image_bounds, corners, image, 0, false);
        },
    )
    .w(px(72.))
    .h(px(48.))
    .into_any_element()
}

fn empty_state(title: String, hint: Option<&str>, title_color: u32) -> Div {
    let mut element = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(div().text_lg().text_color(rgb(title_color)).child(title));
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
        let viewport = viewport_size(window);
        let pixel_scale = window.scale_factor();

        let body = if let Some(displayed) = &self.displayed {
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
            let frame_count = displayed.image.frame_count();
            let frame_index = if frame_count > 1 {
                self.anim_frame % frame_count
            } else {
                0
            };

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
                                frame_index,
                                false,
                            );
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        } else if let Some(notice) = &self.notice {
            empty_state(
                notice.message.clone(),
                Some("把图片或 SVG 拖到这里 · 或按 Ctrl+O 打开文件"),
                if notice.error { TEXT_NOTICE } else { TEXT },
            )
            .into_any_element()
        } else if let Some(target) = &self.target {
            empty_state(format!("正在打开 {}", display_name(target)), None, TEXT)
                .into_any_element()
        } else {
            empty_state(
                "把图片或 SVG 拖到这里".into(),
                Some("或按 Ctrl+O 打开文件 · 支持 JPEG / PNG / WebP / GIF / BMP / ICO / TIFF / SVG / WebM"),
                TEXT,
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
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_close_menu))
            .on_action(cx.listener(Self::on_prev_image))
            .on_action(cx.listener(Self::on_next_image))
            .on_action(cx.listener(Self::on_first_image))
            .on_action(cx.listener(Self::on_last_image))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_fit))
            .on_action(cx.listener(Self::on_zoom_actual))
            .child(body);

        if self.displayed.is_some()
            && let Some(notice) = &self.notice
        {
            root = root.child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(rgb(PILL_BG))
                            .border_1()
                            .border_color(rgb(PILL_BORDER))
                            .text_xs()
                            .text_color(rgb(if notice.error {
                                TEXT_NOTICE
                            } else {
                                TEXT_SUCCESS
                            }))
                            .child(notice.message.clone()),
                    ),
            );
        }

        let show_chrome = self.displayed.is_some() && self.chrome_visible;
        if show_chrome {
            let displayed = self.displayed.as_ref().expect("checked above");
            let shown_path = self.target.as_deref().unwrap_or(displayed.path.as_path());
            let mut meta = Vec::new();
            if !self.entries.is_empty() {
                meta.push(format!("{} / {}", self.index + 1, self.entries.len()));
            }
            meta.push(format!("{} × {}", displayed.width, displayed.height));
            if let Some((source_width, source_height)) = displayed.downsampled_from {
                meta.push(format!("已降采样 {source_width}×{source_height}"));
            }
            let image_size = SizeF {
                width: displayed.width as f32,
                height: displayed.height as f32,
            };
            let scale = view::effective_scale(self.view_state(), viewport, image_size, pixel_scale);
            meta.push(format!("{}%", (scale * 100.0).round() as i32));
            if self
                .target
                .as_deref()
                .is_some_and(|target| target != displayed.path.as_path())
            {
                meta.push("解码中…".into());
            }

            root = root.child(
                div()
                    .id("lumen-info")
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .max_w(px(viewport.width * 0.62))
                    .px_3()
                    .py(px(6.))
                    .rounded_full()
                    .bg(rgb(PILL_BG))
                    .border_1()
                    .border_color(rgb(PILL_BORDER))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .on_hover(cx.listener(Self::on_chrome_hover))
                    .child(
                        div()
                            .text_color(rgb(TEXT))
                            .overflow_hidden()
                            .child(display_name(shown_path)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .flex_none()
                            .child(meta.join(" · ")),
                    ),
            );

            root = root.child(
                div()
                    .id("lumen-menu-button")
                    .absolute()
                    .top(px(12.))
                    .right(px(12.))
                    .size(px(32.))
                    .rounded_full()
                    .bg(rgb(PILL_BG))
                    .border_1()
                    .border_color(rgb(PILL_BORDER))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(HOVER_BG)))
                    .on_hover(cx.listener(Self::on_chrome_hover))
                    .on_click(cx.listener(Self::on_menu_button))
                    .children(
                        (0..3).map(|_| {
                            div()
                                .size(px(3.))
                                .rounded_full()
                                .bg(rgb(TEXT_MUTED))
                        }),
                    ),
            );

            if self.menu_open {
                let menu_item = |label: &'static str| {
                    div()
                        .h(px(32.))
                        .mx(px(4.))
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .hover(|style| style.bg(rgb(HOVER_BG)))
                        .child(label)
                };
                root = root.child(
                    div()
                        .id("lumen-menu")
                        .absolute()
                        .top(px(52.))
                        .right(px(12.))
                        .w(px(216.))
                        .py(px(4.))
                        .rounded(px(10.))
                        .bg(rgb(MENU_BG))
                        .border_1()
                        .border_color(rgb(PILL_BORDER))
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .on_hover(cx.listener(Self::on_chrome_hover))
                        .child(
                            menu_item("打开文件…")
                                .id("menu-open-file")
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _window, cx| {
                                        this.close_menu(cx);
                                        this.pick_file(cx);
                                    },
                                )),
                        )
                        .child(
                            menu_item("打开文件夹…")
                                .id("menu-open-folder")
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _window, cx| {
                                        this.close_menu(cx);
                                        this.pick_folder(cx);
                                    },
                                )),
                        )
                        .child(
                            div()
                                .h(px(1.))
                                .mx(px(6.))
                                .my(px(4.))
                                .bg(rgb(PILL_BORDER)),
                        )
                        .child(
                            menu_item("注册为看图程序")
                                .id("menu-register")
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _window, cx| {
                                        this.close_menu(cx);
                                        this.register_associations(cx);
                                    },
                                )),
                        )
                        .child(
                            menu_item("取消注册")
                                .id("menu-unregister")
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _window, cx| {
                                        this.close_menu(cx);
                                        this.unregister_associations(cx);
                                    },
                                )),
                        )
                        .child(
                            div()
                                .h(px(1.))
                                .mx(px(6.))
                                .my(px(4.))
                                .bg(rgb(PILL_BORDER)),
                        )
                        .child(
                            menu_item("退出")
                                .id("menu-quit")
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _window, cx| {
                                        this.close_menu(cx);
                                        cx.quit();
                                    },
                                )),
                        ),
                );
            }

            if self.entries.len() > 1 {
                let items: Vec<AnyElement> = self
                    .filmstrip_range()
                    .map(|i| {
                        let path = &self.entries[i];
                        let is_current = i == self.index;
                        let content = match self.thumbs.get(path) {
                            Some(image) => thumbnail_element(image.clone()),
                            None => div()
                                .w(px(72.))
                                .h(px(48.))
                                .rounded(px(6.))
                                .bg(rgb(THUMB_PLACEHOLDER))
                                .into_any_element(),
                        };
                        div()
                            .id(("thumb", i))
                            .flex_none()
                            .p(px(2.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .when(is_current, |el| el.bg(rgb(THUMB_RING)))
                            .when(!is_current, |el| {
                                el.opacity(0.72).hover(|style| style.opacity(1.0))
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                this.menu_open = false;
                                this.show_index(i, cx);
                            }))
                            .child(content)
                            .into_any_element()
                    })
                    .collect();

                root = root.child(
                    div()
                        .absolute()
                        .bottom(px(16.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("lumen-filmstrip")
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .p(px(6.))
                                .rounded(px(14.))
                                .bg(rgb(PILL_BG))
                                .border_1()
                                .border_color(rgb(PILL_BORDER))
                                .on_hover(cx.listener(Self::on_chrome_hover))
                                .children(items),
                        ),
                );
            }
        }
        root
    }
}
