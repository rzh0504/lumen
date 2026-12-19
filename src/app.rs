mod settings_page;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, Corners, CursorStyle, Div, Edges,
    ExternalPaths, FocusHandle, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathPromptOptions, PinchEvent, Pixels, Point, Render, RenderImage, ScrollDelta,
    ScrollEvent, Stateful, SvgRenderer, Window, WindowControlArea, actions, canvas, div, point,
    prelude::*, px, quad, rgb, size, svg,
};
use lumen::core::decode::{self, DecodedFile, RasterImage};
use lumen::core::settings::{DefaultZoom, Settings, StoredWindowBounds};
use lumen::core::thumbs;
use lumen::core::view::{self, PointF, SizeF, ViewState, ZoomMode};
use lumen::core::{formats, scan};

use crate::assets::*;
use crate::single_instance::InstanceServer;
use crate::theme::*;

actions!(
    lumen,
    [
        OpenFile,
        OpenFolder,
        OpenSettings,
        Escape,
        ToggleFullscreen,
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

pub(super) const TITLEBAR_HEIGHT: f32 = 44.0;
pub(super) const BOTTOM_BAR_HEIGHT: f32 = 52.0;
pub(super) const FILMSTRIP_HEIGHT: f32 = 60.0;
const ZOOM_KEY_FACTOR: f32 = 1.25;
const THUMB_WORKERS: usize = 2;
const THUMB_WIDTH: f32 = 60.0;
const THUMB_HEIGHT: f32 = 40.0;
const THUMB_OUTER_WIDTH: f32 = THUMB_WIDTH + 6.0;
const THUMB_GAP: f32 = 6.0;
const FILMSTRIP_HOT_ZONE: f32 = 120.0;
const SVG_MIN_LONG_SIDE: u32 = 1024;
const SVG_MAX_LONG_SIDE: u32 = 4096;
const SLIDER_WIDTH: f32 = 120.0;
const SLIDER_HEIGHT: f32 = 24.0;
const SLIDER_MIN_SCALE: f32 = 0.1;
const SLIDER_MAX_SCALE: f32 = 4.0;
const ZOOM_MENU_RIGHT: f32 = 204.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsSection {
    General,
    Browsing,
    Performance,
    Associations,
    About,
}

struct Displayed {
    path: PathBuf,
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
    format_label: String,
    file_size: u64,
}

struct CacheEntry {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
    format_label: String,
    file_size: u64,
    bytes: usize,
    last_used: u64,
}

struct CachedImage {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
    format_label: String,
    file_size: u64,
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
    font_names: Vec<String>,
    font_list_open: bool,
    settings: Settings,
    settings_open: bool,
    settings_section: SettingsSection,
    thumb_cache_stats: Option<(usize, u64)>,
    last_viewport_width: f32,
    slider_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    slider_drag: bool,
    filmstrip_visible: bool,
    zoom_menu_open: bool,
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
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let bounds = window.bounds();
            let _ = weak.update(cx, |this, _cx| this.persist_window_bounds(bounds));
            true
        });
        let mut app = Self {
            focus_handle,
            font_names: Vec::new(),
            font_list_open: false,
            settings,
            settings_open: false,
            settings_section: SettingsSection::General,
            thumb_cache_stats: None,
            last_viewport_width: 1120.0,
            slider_bounds: Rc::new(RefCell::new(None)),
            slider_drag: false,
            filmstrip_visible: false,
            zoom_menu_open: false,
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

    fn persist_window_bounds(&mut self, bounds: Bounds<Pixels>) {
        if !self.settings.remember_window {
            return;
        }
        self.settings.window_bounds = Some(StoredWindowBounds {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        });
        self.settings.normalize();
        let _ = self.settings.save();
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
        cx.notify();
    }

    fn restore_target_after_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.target = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.path.clone());
        self.set_error_notice(message, cx);
    }

    // ----- open / drop / settings navigation -----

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

    fn on_open_settings(&mut self, _: &OpenSettings, _window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            self.close_settings(cx);
        } else {
            self.open_settings(cx);
        }
    }

    fn on_escape(&mut self, _: &Escape, _window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open || self.zoom_menu_open {
            self.menu_open = false;
            self.zoom_menu_open = false;
            cx.notify();
        } else if self.settings_open {
            if self.font_list_open {
                self.font_list_open = false;
            } else {
                self.settings_open = false;
            }
            cx.notify();
        }
    }

    fn on_toggle_fullscreen(
        &mut self,
        _: &ToggleFullscreen,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        window.toggle_fullscreen();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.menu_open = false;
        self.zoom_menu_open = false;
        self.font_list_open = false;
        self.drag = None;
        self.slider_drag = false;
        self.filmstrip_visible = false;
        self.load_font_names(cx);
        self.refresh_thumb_cache_stats();
        cx.notify();
    }

    fn load_font_names(&mut self, cx: &mut Context<Self>) {
        if !self.font_names.is_empty() {
            return;
        }
        let mut pool: Vec<String> = cx
            .text_system()
            .all_font_names()
            .into_iter()
            .filter(|name| !name.is_empty() && !name.starts_with('@'))
            .collect();
        pool.sort_by_key(|name| name.to_lowercase());
        pool.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let mut ordered = Vec::with_capacity(pool.len() + 6);
        let mut wanted = vec![
            self.settings.ui_font.clone(),
            "Segoe UI".to_string(),
            "Microsoft YaHei UI".to_string(),
            "Microsoft YaHei".to_string(),
            "SimSun".to_string(),
            "Consolas".to_string(),
        ];
        for want in wanted.drain(..) {
            if let Some(pos) = pool.iter().position(|name| name.eq_ignore_ascii_case(&want)) {
                ordered.push(pool.remove(pos));
            }
        }
        ordered.extend(pool);
        self.font_names = ordered;
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        cx.notify();
    }

    fn refresh_thumb_cache_stats(&mut self) {
        self.thumb_cache_stats = Some(thumbs::cache_stats(&self.thumb_cache_dir));
    }

    fn mutate_settings(&mut self, cx: &mut Context<Self>, mutate: impl FnOnce(&mut Settings)) {
        let old = self.settings.clone();
        mutate(&mut self.settings);
        self.settings.normalize();
        if let Err(err) = self.settings.save() {
            self.notice = Some(Notice {
                message: format!("保存设置失败：{err:#}"),
                error: true,
            });
        }
        if old.cache_budget_mb != self.settings.cache_budget_mb {
            self.evict_cache(cx);
        }
        if old.autoplay_animation != self.settings.autoplay_animation {
            if self.settings.autoplay_animation {
                self.start_animation(cx);
            } else {
                self.anim_generation += 1;
                self.anim_frame = 0;
            }
        }
        if old.preload_neighbors != self.settings.preload_neighbors && self.settings.preload_neighbors
        {
            self.preload_neighbors(cx);
        }
        cx.notify();
    }

    fn clear_thumb_cache(&mut self, cx: &mut Context<Self>) {
        let removed = thumbs::clear_cache(&self.thumb_cache_dir);
        self.refresh_thumb_cache_stats();
        let message = if removed == 0 {
            "缩略图缓存已是空的".to_string()
        } else {
            format!("已清理 {removed} 个缩略图缓存文件")
        };
        self.set_info_notice(message, cx);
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
        self.settings_open = false;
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
        cx.notify();
    }

    fn open_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        self.settings_open = false;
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
        self.zoom_menu_open = false;
        self.ensure_visible_thumbs(cx);
        if let Some(cached) = self.cache_get(&path) {
            self.apply_displayed(
                path,
                cached.image,
                cached.width,
                cached.height,
                cached.downsampled_from,
                cached.format_label,
                cached.file_size,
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
        if !self.settings_open {
            self.step(-1, cx);
        }
    }

    fn on_next_image(&mut self, _: &NextImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open {
            self.step(1, cx);
        }
    }

    fn on_first_image(&mut self, _: &FirstImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && !self.entries.is_empty() {
            self.show_index(0, cx);
        }
    }

    fn on_last_image(&mut self, _: &LastImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && !self.entries.is_empty() {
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
            Ok(loaded) => {
                let LoadedImage {
                    image,
                    width,
                    height,
                    downsampled_from,
                    format_label,
                    file_size,
                } = loaded;
                self.cache_insert(
                    path.clone(),
                    image.clone(),
                    width,
                    height,
                    downsampled_from,
                    format_label.clone(),
                    file_size,
                    cx,
                );
                if is_target {
                    self.apply_displayed(
                        path,
                        image,
                        width,
                        height,
                        downsampled_from,
                        format_label,
                        file_size,
                        cx,
                    );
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

    #[allow(clippy::too_many_arguments)]
    fn apply_displayed(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        downsampled_from: Option<(u32, u32)>,
        format_label: String,
        file_size: u64,
        cx: &mut Context<Self>,
    ) {
        let same = self
            .displayed
            .as_ref()
            .is_some_and(|displayed| displayed.path == path);
        if !same {
            let animated = image.frame_count() > 1;
            self.displayed = Some(Displayed {
                path,
                image,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
            });
            self.zoom = match self.settings.default_zoom {
                DefaultZoom::Fit => ZoomMode::Fit,
                DefaultZoom::Actual => ZoomMode::Fixed(1.0),
            };
            self.pan = PointF::default();
            self.drag = None;
            self.notice = None;
            self.zoom_menu_open = false;
            self.anim_frame = 0;
            self.anim_generation += 1;
            if animated && self.settings.autoplay_animation {
                self.start_animation(cx);
            }
            self.evict_cache(cx);
        }
        self.preload_neighbors(cx);
        self.ensure_visible_thumbs(cx);
        cx.notify();
    }

    fn start_animation(&mut self, cx: &mut Context<Self>) {
        let frame_count = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.image.frame_count())
            .unwrap_or(0);
        if frame_count <= 1 || !self.settings.autoplay_animation {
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
        if !self.settings.preload_neighbors {
            return;
        }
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
            format_label: entry.format_label.clone(),
            file_size: entry.file_size,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn cache_insert(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        downsampled_from: Option<(u32, u32)>,
        format_label: String,
        file_size: u64,
        cx: &mut Context<Self>,
    ) {
        let bytes = width as usize * height as usize * 4 * image.frame_count().max(1);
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
                format_label,
                file_size,
                bytes,
                last_used: self.cache_tick,
            },
        );
        self.cache_bytes += bytes;
        self.evict_cache(cx);
    }

    fn evict_cache(&mut self, cx: &mut Context<Self>) {
        let pinned = self.displayed.as_ref().map(|displayed| displayed.path.clone());
        while self.cache_bytes > self.settings.cache_budget_bytes() {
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

    fn filmstrip_count(&self) -> usize {
        let usable = (self.last_viewport_width.max(480.0) - 24.0 + THUMB_GAP).max(0.0);
        let mut items = (usable / (THUMB_OUTER_WIDTH + THUMB_GAP)).floor() as usize;
        items = items.clamp(3, 25);
        if items.is_multiple_of(2) {
            items -= 1;
        }
        items.max(3)
    }

    fn filmstrip_range(&self) -> Range<usize> {
        let len = self.entries.len();
        if len == 0 {
            return 0..0;
        }
        let count = self.filmstrip_count();
        let start = if len <= count {
            0
        } else {
            self.index
                .saturating_sub(count / 2)
                .min(len - count)
        };
        start..(start + count).min(len)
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

    // ----- menu / associations -----

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.zoom_menu_open = false;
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

    // ----- viewport / zoom / pan -----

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

    fn viewer_size(&self, window: &Window) -> SizeF {
        let total = viewport_size(window);
        SizeF {
            width: total.width,
            height: (total.height - TITLEBAR_HEIGHT - BOTTOM_BAR_HEIGHT).max(1.0),
        }
    }

    fn viewer_origin(&self, _window: &Window) -> PointF {
        PointF {
            x: 0.0,
            y: TITLEBAR_HEIGHT,
        }
    }

    fn zoom_at_point(&mut self, factor: f32, cursor: Point<Pixels>, window: &Window) -> bool {
        let Some(image_size) = self.image_size() else {
            return false;
        };
        let viewport = self.viewer_size(window);
        let origin = self.viewer_origin(window);
        let cursor_from_center = PointF {
            x: f32::from(cursor.x) - (origin.x + viewport.width / 2.0),
            y: f32::from(cursor.y) - (origin.y + viewport.height / 2.0),
        };
        let next = view::zoom_at(
            self.view_state(),
            viewport,
            image_size,
            window.scale_factor(),
            self.settings.fit_allow_upscale,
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
        let viewport = self.viewer_size(window);
        let origin = self.viewer_origin(window);
        let center = point(
            px(origin.x + viewport.width / 2.0),
            px(origin.y + viewport.height / 2.0),
        );
        if self.zoom_at_point(factor, center, window) {
            cx.notify();
        }
    }

    fn set_zoom_scale(&mut self, target: f32, window: &Window, cx: &mut Context<Self>) {
        let Some(image_size) = self.image_size() else {
            return;
        };
        let viewport = self.viewer_size(window);
        let pixel_scale = window.scale_factor();
        let current = view::effective_scale(
            self.view_state(),
            viewport,
            image_size,
            pixel_scale,
            self.settings.fit_allow_upscale,
        );
        if current <= 0.0 {
            return;
        }
        let factor = target / current;
        let next = view::zoom_at(
            self.view_state(),
            viewport,
            image_size,
            pixel_scale,
            self.settings.fit_allow_upscale,
            PointF::default(),
            factor,
        );
        self.zoom = next.zoom;
        self.pan = next.pan;
        cx.notify();
    }

    fn zoom_in_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(ZOOM_KEY_FACTOR, window, cx);
    }

    fn zoom_out_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(1.0 / ZOOM_KEY_FACTOR, window, cx);
    }

    fn fit_view(&mut self, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.zoom = ZoomMode::Fit;
            self.pan = PointF::default();
            self.drag = None;
            cx.notify();
        }
    }

    fn actual_view(&mut self, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.zoom = ZoomMode::Fixed(1.0);
            self.pan = PointF::default();
            self.drag = None;
            cx.notify();
        }
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open {
            self.zoom_in_step(window, cx);
        }
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open {
            self.zoom_out_step(window, cx);
        }
    }

    fn on_zoom_fit(&mut self, _: &ZoomFit, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open {
            self.fit_view(cx);
        }
    }

    fn on_zoom_actual(&mut self, _: &ZoomActual, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open {
            self.actual_view(cx);
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open || self.zoom_menu_open {
            self.menu_open = false;
            self.zoom_menu_open = false;
            cx.notify();
            return;
        }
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
            self.viewer_size(window),
            image_size,
            window.scale_factor(),
            self.settings.fit_allow_upscale,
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
        let viewport = self.viewer_size(window);
        let pixel_scale = window.scale_factor();
        let scale = view::effective_scale(
            ViewState {
                zoom: self.zoom,
                pan: drag.start_pan,
            },
            viewport,
            image_size,
            pixel_scale,
            self.settings.fit_allow_upscale,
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

    // ----- zoom slider -----

    fn on_slider_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slider_drag = true;
        self.update_slider_zoom(f32::from(event.position.x), window, cx);
    }

    fn on_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slider_drag {
            if event.pressed_button != Some(MouseButton::Left) {
                self.slider_drag = false;
            } else {
                self.update_slider_zoom(f32::from(event.position.x), window, cx);
                return;
            }
        }
        if self.settings_open || self.displayed.is_none() {
            return;
        }
        let origin = self.viewer_origin(window);
        let viewer = self.viewer_size(window);
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        let in_viewer = x >= origin.x
            && x <= origin.x + viewer.width
            && y >= origin.y
            && y <= origin.y + viewer.height;
        let show = self.entries.len() > 1
            && in_viewer
            && y >= origin.y + viewer.height - FILMSTRIP_HOT_ZONE;
        if show != self.filmstrip_visible {
            self.filmstrip_visible = show;
            cx.notify();
        }
    }

    fn on_root_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.slider_drag = false;
    }

    fn update_slider_zoom(&mut self, pointer_x: f32, window: &Window, cx: &mut Context<Self>) {
        let Some(bounds) = *self.slider_bounds.borrow() else {
            return;
        };
        let left = f32::from(bounds.origin.x) + 7.0;
        let right = f32::from(bounds.origin.x) + f32::from(bounds.size.width) - 7.0;
        let t = ((pointer_x - left) / (right - left).max(1.0)).clamp(0.0, 1.0);
        let scale = SLIDER_MIN_SCALE * (SLIDER_MAX_SCALE / SLIDER_MIN_SCALE).powf(t);
        self.set_zoom_scale(scale, window, cx);
    }

    // ----- rendering -----

    fn render_titlebar(&mut self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_maximized = window.is_maximized();
        let title_text = if self.settings_open {
            "设置".to_string()
        } else {
            self.target
                .as_ref()
                .or_else(|| self.displayed.as_ref().map(|displayed| &displayed.path))
                .map(|path| display_name(path))
                .unwrap_or_else(|| "Lumen".into())
        };

        let left = if self.settings_open {
            div()
                .flex()
                .items_center()
                .child(icon_button(
                    "title-back",
                    ICON_CHEVRON_LEFT,
                    cx.listener(|this, _: &ClickEvent, _window, cx| this.close_settings(cx)),
                ))
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .id("title-open")
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .occlude()
                        .bg(rgb(palette().title_action_bg))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .hover(|style| style.bg(rgb(palette().title_action_hover)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| this.pick_file(cx)))
                        .child(svg().path(ICON_FILE).size(px(15.)).text_color(rgb(palette().text)))
                        .child("打开"),
                )
                .child(icon_button(
                    "title-open-folder",
                    ICON_FOLDER,
                    cx.listener(|this, _: &ClickEvent, _window, cx| this.pick_folder(cx)),
                ))
        };

        let mut right = div().flex().items_center().h_full();
        if !self.settings_open {
            right = right
                .child(
                    div().flex().items_center().gap(px(2.)).mr(px(4.)).child(icon_button(
                        "title-settings",
                        ICON_GEAR,
                        cx.listener(|this, _: &ClickEvent, _window, cx| this.open_settings(cx)),
                    ))
                    .child(icon_button(
                        "title-menu",
                        ICON_MORE,
                        cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.menu_open = !this.menu_open;
                            this.zoom_menu_open = false;
                            cx.notify();
                        }),
                    )),
                )
                .child(div().w(px(1.)).h(px(18.)).bg(rgb(palette().border_strong)).mr(px(4.)));
        }
        right = right
            .child(window_control_button(
                "win-min",
                ICON_MINIMIZE,
                WindowControlArea::Min,
                false,
            ))
            .child(window_control_button(
                "win-max",
                if is_maximized {
                    ICON_RESTORE
                } else {
                    ICON_MAXIMIZE
                },
                WindowControlArea::Max,
                false,
            ))
            .child(window_control_button(
                "win-close",
                ICON_CLOSE,
                WindowControlArea::Close,
                true,
            ));

        div()
            .id("lumen-titlebar")
            .relative()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(rgb(palette().surface))
            .border_b_1()
            .border_color(rgb(palette().border))
            .flex()
            .items_center()
            .justify_between()
            .pl(px(8.))
            .window_control_area(WindowControlArea::Drag)
            .child(left)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .max_w(px(360.))
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(rgb(palette().text_secondary))
                            .child(title_text),
                    ),
            )
            .child(right)
    }

    fn render_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let total = viewport_size(window);
        self.last_viewport_width = total.width;
        let pixel_scale = window.scale_factor();

        if let Some(displayed) = &self.displayed {
            let allow_upscale = self.settings.fit_allow_upscale;
            let image_size = SizeF {
                width: displayed.width as f32,
                height: displayed.height as f32,
            };
            let state = self.view_state();
            let viewer = self.viewer_size(window);
            let resolved = view::resolve(state, viewer, image_size, pixel_scale, allow_upscale);
            let logical_width = image_size.width * resolved.scale / pixel_scale;
            let logical_height = image_size.height * resolved.scale / pixel_scale;
            let pannable = logical_width > viewer.width + 0.5 || logical_height > viewer.height + 0.5;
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
                            let viewport = SizeF {
                                width: f32::from(bounds.size.width),
                                height: f32::from(bounds.size.height),
                            };
                            let resolved = view::resolve(
                                state,
                                viewport,
                                image_size,
                                pixel_scale,
                                allow_upscale,
                            );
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
        } else {
            let content: AnyElement = if let Some(notice) = &self.notice {
                empty_state(
                    notice.message.clone(),
                    Some("把图片或 SVG 拖到这里 · 或按 Ctrl+O 打开文件"),
                    None,
                    if notice.error { palette().danger } else { palette().text },
                )
                .into_any_element()
            } else if let Some(target) = &self.target {
                empty_state(format!("正在打开 {}", display_name(target)), None, None, palette().text)
                    .into_any_element()
            } else {
                empty_state(
                    "拖入图片或文件夹".into(),
                    Some("或按 Ctrl+O 打开文件、Ctrl+Shift+O 打开文件夹"),
                    Some("支持 JPEG、PNG、WebP、GIF、APNG、SVG、WebM · Ctrl+, 打开设置"),
                    palette().text,
                )
                .into_any_element()
            };
            div().size_full().child(content).into_any_element()
        }
    }

    fn render_filmstrip(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let items: Vec<AnyElement> = self
            .filmstrip_range()
            .map(|i| {
                let path = &self.entries[i];
                let is_current = i == self.index;
                let content = match self.thumbs.get(path) {
                    Some(image) => thumbnail_element(image.clone()),
                    None => div()
                        .w(px(THUMB_WIDTH))
                        .h(px(THUMB_HEIGHT))
                        .rounded(px(3.))
                        .bg(rgb(palette().surface_elevated))
                        .into_any_element(),
                };
                div()
                    .id(("thumb", i))
                    .flex_none()
                    .p(px(2.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if is_current {
                        rgb(palette().text)
                    } else {
                        rgb(0x000000).opacity(0.0)
                    })
                    .cursor_pointer()
                    .when(!is_current, |el| {
                        el.opacity(0.6).hover(|style| style.opacity(1.0))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.show_index(i, cx);
                    }))
                    .child(content)
                    .into_any_element()
            })
            .collect();

        div()
            .id("lumen-filmstrip")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(px(FILMSTRIP_HEIGHT))
            .w_full()
            .bg(rgb(0x101010).opacity(0.62))
            .border_t_1()
            .border_color(rgb(0xFFFFFF).opacity(0.07))
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(THUMB_GAP))
            .children(items)
    }

    fn render_bottom_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let viewer = self.viewer_size(window);
        let pixel_scale = window.scale_factor();
        let scale = self
            .displayed
            .as_ref()
            .map(|displayed| {
                view::effective_scale(
                    self.view_state(),
                    viewer,
                    SizeF {
                        width: displayed.width as f32,
                        height: displayed.height as f32,
                    },
                    pixel_scale,
                    self.settings.fit_allow_upscale,
                )
            })
            .unwrap_or(1.0);
        let percent = format!("{}%", (scale * 100.0).round() as i32);

        let mut left = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .text_size(px(12.))
            .text_color(rgb(palette().text_secondary));
        if let Some(displayed) = &self.displayed {
            left = left
                .child(svg().path(ICON_IMAGE).size(px(14.)).text_color(rgb(palette().text_muted)))
                .child(div().flex_none().child(displayed.format_label.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format!("{} × {}", displayed.width, displayed.height)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format_bytes(displayed.file_size)),
                );
            if let Some((source_width, source_height)) = displayed.downsampled_from {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format!("已降采样 {source_width}×{source_height}")),
                );
            }
        }

        let center = if self.entries.is_empty() {
            div()
        } else {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette().text_muted))
                        .child(format!("{} / {}", self.index + 1, self.entries.len())),
                )
        };

        let zoom_button = div()
            .id("bb-zoom-menu")
            .w(px(72.))
            .h(px(28.))
            .px(px(8.))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .cursor_pointer()
            .occlude()
            .text_size(px(12.))
            .text_color(rgb(palette().text_secondary))
            .hover(|style| style.bg(rgb(palette().surface_hover)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.zoom_menu_open = !this.zoom_menu_open;
                this.menu_open = false;
                cx.notify();
            }))
            .child(percent)
            .child(
                svg()
                    .path(ICON_CHEVRON_DOWN)
                    .size(px(12.))
                    .text_color(rgb(palette().text_muted)),
            );

        let fit_button = icon_button(
            "bb-fit",
            ICON_FIT,
            cx.listener(|this, _: &ClickEvent, _window, cx| this.fit_view(cx)),
        );
        let fullscreen_button = icon_button(
            "bb-fullscreen",
            ICON_FULLSCREEN,
            cx.listener(|_, _: &ClickEvent, window, _cx| {
                window.toggle_fullscreen();
            }),
        );
        let slider = self.render_zoom_slider(scale, cx);

        div()
            .id("lumen-bottombar")
            .relative()
            .h(px(BOTTOM_BAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(rgb(palette().surface))
            .border_t_1()
            .border_color(rgb(palette().border))
            .flex()
            .items_center()
            .justify_between()
            .pl(px(14.))
            .pr(px(8.))
            .child(left)
            .child(center)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(zoom_button)
                    .child(fit_button)
                    .child(slider)
                    .child(fullscreen_button),
            )
    }

    fn render_zoom_slider(&mut self, scale: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let fraction = ((scale.max(SLIDER_MIN_SCALE) / SLIDER_MIN_SCALE).ln()
            / (SLIDER_MAX_SCALE / SLIDER_MIN_SCALE).ln())
        .clamp(0.0, 1.0);
        let bounds_slot = self.slider_bounds.clone();
        div()
            .id("zoom-slider")
            .w(px(SLIDER_WIDTH))
            .h(px(SLIDER_HEIGHT))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_slider_mouse_down))
            .child(
                canvas(
                    move |bounds, _, _| {
                        *bounds_slot.borrow_mut() = Some(bounds);
                    },
                    move |bounds, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        let left = f32::from(bounds.origin.x);
                        let top = f32::from(bounds.origin.y);
                        let inset = 7.0;
                        let usable = (width - inset * 2.0).max(0.0);
                        let track_height = 4.0;
                        let track_y = top + (height - track_height) / 2.0;
                        let transparent = rgb(0x000000).opacity(0.0);
                        window.paint_quad(quad(
                            Bounds {
                                origin: point(px(left + inset), px(track_y)),
                                size: size(px(usable), px(track_height)),
                            },
                            Corners::all(px(2.)),
                            rgb(palette().slider_track),
                            Edges::all(px(0.)),
                            transparent,
                            BorderStyle::Solid,
                        ));
                        let knob_x = left + inset + usable * fraction;
                        let filled = (knob_x - (left + inset)).max(0.0);
                        if filled > 0.5 {
                            window.paint_quad(quad(
                                Bounds {
                                    origin: point(px(left + inset), px(track_y)),
                                    size: size(px(filled), px(track_height)),
                                },
                                Corners::all(px(2.)),
                                rgb(palette().accent),
                                Edges::all(px(0.)),
                                transparent,
                                BorderStyle::Solid,
                            ));
                        }
                        let knob = 14.0;
                        window.paint_quad(quad(
                            Bounds {
                                origin: point(
                                    px(knob_x - knob / 2.0),
                                    px(top + (height - knob) / 2.0),
                                ),
                                size: size(px(knob), px(knob)),
                            },
                            Corners::all(px(knob / 2.0)),
                            rgb(palette().slider_knob),
                            Edges::all(px(0.)),
                            transparent,
                            BorderStyle::Solid,
                        ));
                    },
                )
                .size_full(),
            )
    }

    fn render_menu(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("lumen-menu")
            .absolute()
            .top(px(TITLEBAR_HEIGHT + 4.))
            .right(px(8.))
            .w(px(228.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .child(menu_item(
                "menu-open-file",
                ICON_FILE,
                "打开文件",
                "Ctrl+O",
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.close_menu(cx);
                    this.pick_file(cx);
                }),
            ))
            .child(menu_item(
                "menu-open-folder",
                ICON_FOLDER,
                "打开文件夹",
                "Ctrl+Shift+O",
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.close_menu(cx);
                    this.pick_folder(cx);
                }),
            ))
            .child(horizontal_divider())
            .child(menu_item(
                "menu-settings",
                ICON_GEAR,
                "设置",
                "Ctrl+,",
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.close_menu(cx);
                    this.open_settings(cx);
                }),
            ))
            .child(horizontal_divider())
            .child(menu_item(
                "menu-quit",
                ICON_CLOSE,
                "退出",
                "",
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.close_menu(cx);
                    cx.quit();
                }),
            ))
    }

    fn render_zoom_menu(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let items: [(&'static str, Option<f32>); 5] = [
            ("适应窗口", None),
            ("50%", Some(0.5)),
            ("100%", Some(1.0)),
            ("200%", Some(2.0)),
            ("400%", Some(4.0)),
        ];
        let bottom = BOTTOM_BAR_HEIGHT
            + 6.0
            + if self.filmstrip_visible && self.entries.len() > 1 {
                FILMSTRIP_HEIGHT
            } else {
                0.0
            };
        let mut menu = div()
            .id("zoom-menu")
            .absolute()
            .bottom(px(bottom))
            .right(px(ZOOM_MENU_RIGHT))
            .w(px(140.))
            .py(px(4.))
            .flex()
            .flex_col()
            .rounded(px(6.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_lg()
            .occlude();
        for (index, (label, target)) in items.into_iter().enumerate() {
            menu = menu.child(
                div()
                    .id(("zoom-item", index))
                    .h(px(30.))
                    .mx(px(4.))
                    .px(px(10.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .occlude()
                    .text_size(px(12.5))
                    .text_color(rgb(palette().text))
                    .hover(|style| style.bg(rgb(palette().surface_hover)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.zoom_menu_open = false;
                        match target {
                            None => this.fit_view(cx),
                            Some(scale) => this.set_zoom_scale(scale, window, cx),
                        }
                    }))
                    .child(label),
            );
        }
        menu
    }
}

impl Render for LumenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = if self.settings_open {
            palette().surface
        } else {
            canvas_color(self.settings.canvas)
        };
        let titlebar = self.render_titlebar(window, cx);
        let mut root = div()
            .id("lumen-root")
            .relative()
            .size_full()
            .bg(rgb(background))
            .text_color(rgb(palette().text))
            .font_family(self.settings.ui_font.clone())
            .track_focus(&self.focus_handle)
            .on_drop(cx.listener(Self::on_drop_paths))
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_toggle_fullscreen))
            .on_action(cx.listener(Self::on_prev_image))
            .on_action(cx.listener(Self::on_next_image))
            .on_action(cx.listener(Self::on_first_image))
            .on_action(cx.listener(Self::on_last_image))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_fit))
            .on_action(cx.listener(Self::on_zoom_actual))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .flex()
            .flex_col()
            .child(titlebar);

        if self.settings_open {
            root = root.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(settings_page::render(self, cx)),
            );
        } else {
            let viewer = self.render_viewer(window, cx);
            let mut viewer_area = div().flex_1().min_h(px(0.)).relative().child(viewer);
            if self.entries.len() > 1 && self.filmstrip_visible {
                viewer_area = viewer_area.child(self.render_filmstrip(cx));
            }
            root = root.child(viewer_area);
            let bottom_bar = self.render_bottom_bar(window, cx);
            root = root.child(bottom_bar);
            if self.menu_open {
                root = root.child(self.render_menu(cx));
            }
            if self.zoom_menu_open && self.displayed.is_some() {
                root = root.child(self.render_zoom_menu(cx));
            }
        }

        if let Some(notice) = &self.notice {
            let bottom = if self.settings_open {
                24.0
            } else {
                BOTTOM_BAR_HEIGHT
                    + 16.0
                    + if self.filmstrip_visible && self.entries.len() > 1 {
                        FILMSTRIP_HEIGHT
                    } else {
                        0.0
                    }
            };
            root = root.child(render_toast(&notice.message, notice.error, bottom));
        }
        root
    }
}

// ----- widgets -----

fn icon_button(
    id: &'static str,
    icon: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .occlude()
        .hover(|style| style.bg(rgb(palette().surface_hover)))
        .on_click(on_click)
        .child(svg().path(icon).size(px(15.)).text_color(rgb(palette().text_secondary)))
}

fn window_control_button(
    id: &'static str,
    icon: &'static str,
    area: WindowControlArea,
    close: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(46.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .occlude()
        .window_control_area(area)
        .when(close, |el| el.hover(|style| style.bg(rgb(palette().close_hover))))
        .when(!close, |el| el.hover(|style| style.bg(rgb(palette().surface_hover))))
        .child(svg().path(icon).size(px(14.)).text_color(rgb(palette().text)))
}

fn horizontal_divider() -> Div {
    div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(rgb(palette().border))
}

fn menu_item(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    shortcut: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(30.))
        .mx(px(4.))
        .px(px(8.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .occlude()
        .text_size(px(13.))
        .text_color(rgb(palette().text))
        .hover(|style| style.bg(rgb(palette().surface_hover)))
        .on_click(on_click)
        .child(svg().path(icon).size(px(14.)).text_color(rgb(palette().text_muted)))
        .child(div().flex_1().child(label))
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child(shortcut),
        )
}

fn render_toast(message: &str, error: bool, bottom: f32) -> AnyElement {
    let (background, border, icon_color) = if error {
        (
            palette().toast_error_bg,
            palette().toast_error_border,
            palette().danger,
        )
    } else {
        (
            palette().toast_success_bg,
            palette().toast_success_border,
            palette().success,
        )
    };
    div()
        .absolute()
        .bottom(px(bottom))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .h(px(40.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(5.))
                .bg(rgb(background))
                .border_1()
                .border_color(rgb(border))
                .child(
                    svg()
                        .path(ICON_CHECK_CIRCLE)
                        .size(px(16.))
                        .text_color(rgb(icon_color)),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(palette().text))
                        .child(message.to_owned()),
                ),
        )
        .into_any_element()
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
            let corner_radius = px(3.);
            let corners = Corners {
                top_left: corner_radius,
                top_right: corner_radius,
                bottom_right: corner_radius,
                bottom_left: corner_radius,
            };
            let _ = window.paint_image(bounds, image_bounds, corners, image, 0, false);
        },
    )
    .w(px(THUMB_WIDTH))
    .h(px(THUMB_HEIGHT))
    .into_any_element()
}

// ----- decoding helpers -----

struct LoadedImage {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
    format_label: String,
    file_size: u64,
}

fn load_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    let metadata = std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    let file_size = metadata.len();
    let format_label = format_label(path);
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
                format_label,
                file_size,
            })
        }
        DecodedFile::Animation(animation) => {
            let first = animation.frames.first().context("动画没有帧")?;
            let width = first.image.width;
            let height = first.image.height;
            let mut frames = Vec::with_capacity(animation.frames.len());
            for frame in animation.frames {
                let buffer = image::RgbaImage::from_raw(
                    frame.image.width,
                    frame.image.height,
                    frame.image.bgra,
                )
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
                format_label,
                file_size,
            })
        }
        DecodedFile::Svg(bytes) => {
            let mut image = svg_renderer.render_single_frame(&bytes, 1.0)?;
            let image_size = image.size(0);
            let longest =
                (image_size.width.0.max(0) as u32).max(image_size.height.0.max(0) as u32);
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
            let image_size = image.size(0);
            Ok(LoadedImage {
                image,
                width: image_size.width.0.max(0) as u32,
                height: image_size.height.0.max(0) as u32,
                downsampled_from: None,
                format_label,
                file_size,
            })
        }
    }
}

fn load_thumbnail(
    path: &Path,
    svg_renderer: SvgRenderer,
    cache_dir: &Path,
) -> Result<Arc<RenderImage>> {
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
            let image_size = image.size(0);
            let longest =
                (image_size.width.0.max(0) as u32).max(image_size.height.0.max(0) as u32);
            if longest > 0 && longest < thumbs::THUMB_MAX_WIDTH {
                let scale = (thumbs::THUMB_MAX_WIDTH as f32 / longest as f32).min(8.0);
                image = svg_renderer.render_single_frame(&bytes, scale)?;
            }
            let image_size = image.size(0);
            let width = image_size.width.0.max(0) as u32;
            let height = image_size.height.0.max(0) as u32;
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

fn format_label(path: &Path) -> String {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "JPEG".into(),
        Some("png") => "PNG".into(),
        Some("webp") => "WebP".into(),
        Some("gif") => "GIF".into(),
        Some("bmp") => "BMP".into(),
        Some("ico") => "ICO".into(),
        Some("tif" | "tiff") => "TIFF".into(),
        Some("svg") => "SVG".into(),
        Some("webm") => "WebM".into(),
        Some(other) => other.to_ascii_uppercase(),
        None => "未知".into(),
    }
}

pub(super) fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn viewport_size(window: &Window) -> SizeF {
    let viewport = window.viewport_size();
    SizeF {
        width: f32::from(viewport.width),
        height: f32::from(viewport.height),
    }
}

fn empty_state(title: String, hint: Option<&str>, extra: Option<&str>, title_color: u32) -> Div {
    let mut element = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(svg().path(ICON_IMAGE).size(px(30.)).text_color(rgb(palette().text_muted)))
        .child(
            div()
                .pt(px(6.))
                .text_size(px(15.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(title_color))
                .child(title),
        );
    if let Some(hint) = hint {
        element = element.child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(palette().text_secondary))
                .child(hint.to_owned()),
        );
    }
    if let Some(extra) = extra {
        element = element.child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child(extra.to_owned()),
        );
    }
    element
}
