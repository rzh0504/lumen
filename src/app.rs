mod dialogs;
mod editor;
mod save_dialog;
mod settings_page;
mod text_input;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, ClipboardItem, Context, Corners, CursorStyle,
    Div, Edges, Entity, ExternalPaths, FocusHandle, Focusable, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, PinchEvent, Pixels, Point,
    Priority, Render, RenderImage, ScrollDelta, ScrollEvent, Stateful, SvgRenderer, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle, actions, canvas,
    div, point, prelude::*, px, quad, rgb, size, svg, transparent_black,
};
use lumen::core::decode::{self, DecodedFile, RasterImage};
use lumen::core::settings::{DefaultZoom, InteractionQuality, Settings, StoredWindowBounds};
use lumen::core::thumbs;
use lumen::core::view::{self, PointF, SizeF, ViewState, ZoomMode};
use lumen::core::{fileops, formats, resample, scan};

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
        ToggleBorderless,
        PrevImage,
        NextImage,
        FirstImage,
        LastImage,
        ZoomIn,
        ZoomOut,
        ZoomFit,
        ZoomActual,
        CopyImage,
        SaveImageAs,
        DeleteImage,
        RenameImage,
        ConfirmRename,
        EditImage,
        InputBackspace,
        InputDelete,
        InputLeft,
        InputRight,
        InputSelectLeft,
        InputSelectRight,
        InputSelectAll,
        InputHome,
        InputEnd,
        InputPaste,
        InputCut,
        InputCopy
    ]
);

pub(super) const TITLEBAR_HEIGHT: f32 = 44.0;
pub(super) const BOTTOM_BAR_HEIGHT: f32 = 52.0;
pub(super) const FILMSTRIP_HEIGHT: f32 = 60.0;
const ZOOM_KEY_FACTOR: f32 = 1.25;
const THUMB_WORKERS: usize = 2;
const WEBM_HEAD_FRAMES: usize = 90;
const DISPLAY_PREVIEW_MAX_SIDE: u32 = 2560;
const DISPLAY_PREVIEW_MIN_PIXELS: u64 = 17_000_000;
const TILE_SIZE: u32 = 512;
const MAX_CACHED_TILES: usize = 64;
const MAX_TILED_VISIBLE: u32 = 48;
const THUMB_WIDTH: f32 = 60.0;
const THUMB_HEIGHT: f32 = 40.0;
const THUMB_OUTER_WIDTH: f32 = THUMB_WIDTH + 6.0;
const THUMB_GAP: f32 = 6.0;
const FILMSTRIP_HOT_ZONE: f32 = 120.0;
const BORDERLESS_MIN_WIDTH: f32 = 160.0;
const BORDERLESS_MIN_HEIGHT: f32 = 120.0;
const BORDERLESS_MIN_WINDOW_SIDE: f32 = 80.0;
const BORDERLESS_MAX_WINDOW_PX: f32 = 8192.0;
const BORDERLESS_NAV_HOT_ZONE: f32 = 72.0;
const BORDERLESS_TOP_HOT_ZONE: f32 = 56.0;
const BORDERLESS_NAV_TOP_GUARD: f32 = 56.0;
const BORDERLESS_NAV_BOTTOM_GUARD: f32 = 16.0;
const SVG_MIN_LONG_SIDE: u32 = 1024;
const SVG_MAX_LONG_SIDE: u32 = 4096;
const SLIDER_WIDTH: f32 = 120.0;
const SLIDER_HEIGHT: f32 = 24.0;
const SLIDER_MIN_SCALE: f32 = 0.1;
const SLIDER_MAX_SCALE: f32 = 4.0;
const ZOOM_MENU_RIGHT: f32 = 204.0;
const CONTEXT_MENU_WIDTH: f32 = 236.0;
const CONTEXT_MENU_HEIGHT: f32 = 296.0;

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
    preview: Option<Arc<RenderImage>>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
    format_label: String,
    file_size: u64,
    edited: bool,
}

struct CacheEntry {
    image: Arc<RenderImage>,
    preview: Option<Arc<RenderImage>>,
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
    preview: Option<Arc<RenderImage>>,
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

struct ZoomAnimation {
    from_scale: f32,
    to_scale: f32,
    from_pan: PointF,
    to_pan: PointF,
    target_zoom: ZoomMode,
    start: Instant,
    duration: Duration,
    generation: u64,
}

#[derive(Default)]
struct TileCache {
    entries: HashMap<(usize, u32, u32), (Arc<RenderImage>, u64)>,
    tick: u64,
}

fn cached_tile(
    cache: &Rc<RefCell<TileCache>>,
    image: &Arc<RenderImage>,
    image_width: u32,
    image_height: u32,
    tile_x: u32,
    tile_y: u32,
    window: &mut Window,
) -> Option<Arc<RenderImage>> {
    let key = (image.id.0, tile_x, tile_y);
    {
        let mut cache = cache.borrow_mut();
        cache.tick += 1;
        let tick = cache.tick;
        if let Some((tile, last_used)) = cache.entries.get_mut(&key) {
            *last_used = tick;
            return Some(tile.clone());
        }
    }
    let x = tile_x * TILE_SIZE;
    let y = tile_y * TILE_SIZE;
    if x >= image_width || y >= image_height {
        return None;
    }
    let width = (image_width - x).min(TILE_SIZE);
    let height = (image_height - y).min(TILE_SIZE);
    let bytes = image.as_bytes(0)?;
    let bgra =
        resample::crop_bgra(bytes, image_width, image_height, x, y, width, height).ok()?;
    let tile = raster_to_render_image(RasterImage {
        width,
        height,
        bgra,
        downsampled_from: None,
    })
    .ok()?;
    let evicted = {
        let mut cache = cache.borrow_mut();
        cache.tick += 1;
        let tick = cache.tick;
        let evicted = if cache.entries.len() >= MAX_CACHED_TILES
            && let Some(oldest) = cache
                .entries
                .iter()
                .min_by_key(|(_, (_, last_used))| *last_used)
                .map(|(key, _)| *key)
        {
            cache.entries.remove(&oldest).map(|(tile, _)| tile)
        } else {
            None
        };
        cache.entries.insert(key, (tile.clone(), tick));
        evicted
    };
    if let Some(evicted) = evicted {
        let _ = window.drop_image(evicted);
    }
    Some(tile)
}

struct Preview {
    path: PathBuf,
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy)]
enum StickerAnchor {
    Center,
    Cursor(Point<Pixels>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BorderlessSide {
    Prev,
    Next,
}

struct Notice {
    message: String,
    error: bool,
}

pub struct LumenApp {
    focus_handle: FocusHandle,
    window_handle: WindowHandle<LumenApp>,
    font_names: Vec<String>,
    font_list_open: bool,
    settings: Settings,
    settings_open: bool,
    settings_section: SettingsSection,
    thumb_cache_stats: Option<(usize, u64)>,
    thumb_stats_generation: u64,
    last_viewport_width: f32,
    slider_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    slider_drag: bool,
    filmstrip_visible: bool,
    borderless: bool,
    zoom_menu_open: bool,
    zoom_input: Option<Entity<text_input::TextInput>>,
    zoom_input_error: bool,
    zoom_osd: Option<String>,
    zoom_osd_generation: u64,
    zoom_animation: Option<ZoomAnimation>,
    zoom_animation_generation: u64,
    interaction_until: Option<Instant>,
    interaction_timer_running: bool,
    interaction_generation: u64,
    context_menu: Option<Point<Pixels>>,
    context_edit_submenu: bool,
    rename_dialog: Option<dialogs::RenameDialog>,
    save_dialog: Option<save_dialog::SaveDialog>,
    editor: Option<editor::Editor>,
    edited_paths: HashSet<PathBuf>,
    entries: Vec<PathBuf>,
    dir: Option<PathBuf>,
    index: usize,
    target: Option<PathBuf>,
    displayed: Option<Displayed>,
    preview: Option<Preview>,
    tile_cache: Rc<RefCell<TileCache>>,
    cache: HashMap<PathBuf, CacheEntry>,
    cache_bytes: usize,
    cache_tick: u64,
    in_flight: HashSet<PathBuf>,
    preload_in_flight: Option<PathBuf>,
    preload_skipped: HashSet<PathBuf>,
    nav_direction: isize,
    open_generation: u64,
    notice: Option<Notice>,
    zoom: ZoomMode,
    pan: PointF,
    drag: Option<DragState>,
    anim_frame: usize,
    anim_generation: u64,
    anim_running: bool,
    window_active: bool,
    window_visible: bool,
    menu_open: bool,
    notice_generation: u64,
    borderless_return_bounds: Option<Bounds<Pixels>>,
    borderless_fit_area: Option<SizeF>,
    borderless_was_maximized: bool,
    borderless_pending: bool,
    borderless_chrome: Option<(isize, isize)>,
    sticker_drag: Option<Point<Pixels>>,
    borderless_pinned: bool,
    borderless_hover_side: Option<BorderlessSide>,
    borderless_hover_top: bool,
    sticker_pending_bounds: Option<Bounds<Pixels>>,
    sticker_resize_scheduled: bool,
    borderless_auto_suppressed: bool,
    thumbs: HashMap<PathBuf, Arc<RenderImage>>,
    thumb_failed: HashSet<PathBuf>,
    thumb_queue: VecDeque<PathBuf>,
    thumb_in_flight: Vec<(u64, PathBuf)>,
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
            let bounds = match window.window_bounds() {
                WindowBounds::Fullscreen(restore) => restore,
                _ => window.bounds(),
            };
            let _ = weak.update(cx, |this, _cx| this.persist_window_bounds(bounds));
            true
        });
        let window_handle = window
            .window_handle()
            .downcast::<LumenApp>()
            .expect("window root view is LumenApp");
        let mut app = Self {
            focus_handle,
            window_handle,
            font_names: Vec::new(),
            font_list_open: false,
            settings,
            settings_open: false,
            settings_section: SettingsSection::General,
            thumb_cache_stats: None,
            thumb_stats_generation: 0,
            last_viewport_width: 1120.0,
            slider_bounds: Rc::new(RefCell::new(None)),
            slider_drag: false,
            filmstrip_visible: false,
            borderless: false,
            zoom_menu_open: false,
            zoom_input: None,
            zoom_input_error: false,
            zoom_osd: None,
            zoom_osd_generation: 0,
            zoom_animation: None,
            zoom_animation_generation: 0,
            interaction_until: None,
            interaction_timer_running: false,
            interaction_generation: 0,
            context_menu: None,
            context_edit_submenu: false,
            rename_dialog: None,
            save_dialog: None,
            editor: None,
            edited_paths: HashSet::new(),
            entries: Vec::new(),
            dir: None,
            index: 0,
            target: None,
            displayed: None,
            preview: None,
            tile_cache: Rc::new(RefCell::new(TileCache::default())),
            cache: HashMap::new(),
            cache_bytes: 0,
            cache_tick: 0,
            in_flight: HashSet::new(),
            preload_in_flight: None,
            preload_skipped: HashSet::new(),
            nav_direction: 1,
            open_generation: 0,
            notice: None,
            zoom: ZoomMode::Fit,
            pan: PointF::default(),
            drag: None,
            anim_frame: 0,
            anim_generation: 0,
            anim_running: false,
            window_active: window.is_window_active(),
            window_visible: window.is_visible(),
            menu_open: false,
            notice_generation: 0,
            borderless_return_bounds: None,
            borderless_fit_area: None,
            borderless_was_maximized: false,
            borderless_pending: false,
            borderless_chrome: None,
            sticker_drag: None,
            borderless_pinned: false,
            borderless_hover_side: None,
            borderless_hover_top: false,
            sticker_pending_bounds: None,
            sticker_resize_scheduled: false,
            borderless_auto_suppressed: false,
            thumbs: HashMap::new(),
            thumb_failed: HashSet::new(),
            thumb_queue: VecDeque::new(),
            thumb_in_flight: Vec::new(),
            thumbs_generation: 0,
            thumb_cache_dir: thumbs::default_cache_dir(),
        };
        if let Some(server) = server {
            app.listen_for_instances(server, window, cx);
        }
        cx.observe_window_activation(window, |this, window, cx| {
            this.window_active = window.is_window_active();
            if !this.window_active
                && (this.menu_open || this.context_menu.is_some() || this.zoom_menu_open)
            {
                this.menu_open = false;
                this.close_context_menu(cx);
                this.dismiss_zoom_menu(cx);
                cx.notify();
            }
            this.sync_animation(cx);
        })
        .detach();
        cx.observe_window_visibility(window, |this, visibility, _window, cx| {
            this.window_visible = visibility.is_visible();
            this.sync_animation(cx);
        })
        .detach();
        let starts_borderless = app.settings.borderless_mode && initial.is_some();
        if starts_borderless {
            app.set_borderless(true, window, cx);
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
        let bounds = if self.borderless {
            let size = self
                .borderless_return_bounds
                .map(|saved| saved.size)
                .unwrap_or(bounds.size);
            let dx = (f32::from(bounds.size.width) - f32::from(size.width)) / 2.0;
            let dy = (f32::from(bounds.size.height) - f32::from(size.height)) / 2.0;
            Bounds {
                origin: point(
                    px(f32::from(bounds.origin.x) + dx),
                    px(f32::from(bounds.origin.y) + dy),
                ),
                size,
            }
        } else {
            bounds
        };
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
            while let Ok(batch) = receiver.recv().await {
                let updated = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    this.cancel_editor(window, cx);
                    this.cancel_rename_dialog(window, cx);
                    this.cancel_save_dialog(window, cx);
                    if let Some(path) = batch.into_iter().next() {
                        this.open_any_path(path, cx);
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

    fn show_notice(&mut self, message: String, error: bool, cx: &mut Context<Self>) {
        self.notice_generation += 1;
        let generation = self.notice_generation;
        self.notice = Some(Notice { message, error });
        let delay = if error {
            Duration::from_millis(4200)
        } else {
            Duration::from_millis(2600)
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_generation == generation && this.notice.is_some() {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn set_error_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.show_notice(message, true, cx);
    }

    fn set_info_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.show_notice(message, false, cx);
    }

    fn clear_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = self.preview.take()
            && !self.thumbs.values().any(|thumb| thumb.id == preview.image.id)
        {
            cx.drop_image(preview.image, None);
        }
    }

    fn leave_borderless_if_empty(&mut self, cx: &mut Context<Self>) {
        if self.borderless && self.displayed.is_none() {
            let handle = self.window_handle;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |this, window, cx| {
                    if this.borderless && this.displayed.is_none() {
                        this.set_borderless(false, window, cx);
                    }
                });
            });
        }
    }

    fn restore_target_after_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.target = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.path.clone());
        self.clear_preview(cx);
        self.sync_animation(cx);
        self.leave_borderless_if_empty(cx);
        self.set_error_notice(message, cx);
    }

    fn set_preview(&mut self, path: PathBuf, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        if self.borderless {
            self.clear_preview(cx);
            return;
        }
        let size = image.size(0);
        let width = size.width.0.max(0) as u32;
        let height = size.height.0.max(0) as u32;
        if width == 0 || height == 0 {
            self.clear_preview(cx);
            return;
        }
        let next_id = image.id;
        let previous = self.preview.replace(Preview {
            path,
            image,
            width,
            height,
        });
        if let Some(previous) = previous
            && previous.image.id != next_id
            && !self.thumbs.values().any(|thumb| thumb.id == previous.image.id)
        {
            cx.drop_image(previous.image, None);
        }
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
        if self.modal_open() {
            return;
        }
        self.pick_file(cx);
    }

    fn on_open_folder(&mut self, _: &OpenFolder, _window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.pick_folder(cx);
    }

    fn on_open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.settings_open {
            self.close_settings(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename_dialog.is_some() {
            self.cancel_rename_dialog(window, cx);
        } else if self.save_dialog.is_some() {
            self.cancel_save_dialog(window, cx);
        } else if self.context_menu.is_some() {
            self.close_context_menu(cx);
        } else if self.zoom_menu_open {
            self.close_zoom_menu(window, cx);
        } else if self.menu_open {
            self.menu_open = false;
            cx.notify();
        } else if self.editor.is_some() {
            self.cancel_editor(window, cx);
        } else if self.settings_open {
            if self.font_list_open {
                self.font_list_open = false;
                cx.notify();
            } else {
                self.close_settings(window, cx);
            }
        } else if self.borderless_pending {
            self.borderless_pending = false;
            cx.notify();
        } else if self.borderless {
            self.exit_borderless_by_user(window, cx);
        }
    }

    fn set_borderless(&mut self, borderless: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.borderless == borderless {
            return;
        }
        self.borderless_pending = false;
        self.menu_open = false;
        self.dismiss_zoom_menu(cx);
        self.zoom_osd = None;
        self.cancel_zoom_animation();
        self.context_menu = None;
        self.context_edit_submenu = false;
        self.filmstrip_visible = false;
        self.drag = None;
        self.sticker_drag = None;
        self.slider_drag = false;
        self.sticker_pending_bounds = None;
        self.borderless_hover_side = None;
        self.borderless_hover_top = false;
        if borderless {
            self.clear_preview(cx);
            self.borderless_pinned = false;
            self.borderless_auto_suppressed = false;
            let (return_bounds, maximized) = match window.window_bounds() {
                WindowBounds::Maximized(bounds) => (bounds, true),
                WindowBounds::Windowed(bounds) => (bounds, false),
                WindowBounds::Fullscreen(bounds) => (bounds, false),
            };
            let normal_bounds = window.bounds();
            let normal_viewer = SizeF {
                width: f32::from(normal_bounds.size.width).max(1.0),
                height: (f32::from(normal_bounds.size.height) - TITLEBAR_HEIGHT - BOTTOM_BAR_HEIGHT)
                    .max(1.0),
            };
            let keep_fixed_scale = if matches!(self.zoom, ZoomMode::Fixed(_)) {
                self.displayed.as_ref().map(|displayed| {
                    view::effective_scale(
                        self.view_state(),
                        normal_viewer,
                        SizeF {
                            width: displayed.width as f32,
                            height: displayed.height as f32,
                        },
                        window.scale_factor(),
                        self.settings.fit_allow_upscale,
                    )
                })
            } else {
                None
            };
            self.borderless_return_bounds = Some(return_bounds);
            self.borderless_fit_area = Some(normal_viewer);
            self.borderless_was_maximized = maximized;
            self.borderless_chrome = enter_sticker_chrome(window);
            window.set_background_appearance(WindowBackgroundAppearance::Transparent);
            self.borderless = true;
            self.pan = PointF::default();
            self.notice = None;
            if let Some(scale) = keep_fixed_scale {
                self.zoom = ZoomMode::Fixed(scale);
                let _ = self.set_sticker_zoom(ZoomMode::Fixed(scale), window, cx);
            } else {
                self.zoom = ZoomMode::Fit;
                self.fit_borderless_window(window, cx);
            }
        } else {
            self.borderless = false;
            self.borderless_fit_area = None;
            self.restore_borderless_window(window, cx);
            self.notice = None;
        }
        cx.notify();
    }

    fn fit_borderless_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bounds) = self.sticker_fit_bounds(window, cx) {
            self.apply_sticker_bounds(window, cx, bounds);
        }
    }

    fn sticker_fit_bounds(&self, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        let displayed = self.displayed.as_ref()?;
        let pixel_scale = window.scale_factor();
        if displayed.width == 0 || displayed.height == 0 || pixel_scale <= 0.0 {
            return None;
        }
        let area = window.display(cx)?.visible_bounds();
        let work_area = SizeF {
            width: f32::from(area.size.width).max(1.0),
            height: f32::from(area.size.height).max(1.0),
        };
        let reference = self.borderless_fit_area.unwrap_or(work_area);
        let native = SizeF {
            width: displayed.width as f32 / pixel_scale,
            height: displayed.height as f32 / pixel_scale,
        };
        let max = SizeF {
            width: reference.width.min(work_area.width).max(1.0),
            height: reference.height.min(work_area.height).max(1.0),
        };
        let framed = if self.settings.fit_allow_upscale {
            let image = SizeF {
                width: displayed.width as f32,
                height: displayed.height as f32,
            };
            let scale = view::fit_scale(max, image, pixel_scale, true);
            SizeF {
                width: (image.width * scale / pixel_scale).max(1.0),
                height: (image.height * scale / pixel_scale).max(1.0),
            }
        } else {
            let min = SizeF {
                width: BORDERLESS_MIN_WIDTH,
                height: BORDERLESS_MIN_HEIGHT,
            };
            view::frame_size(native, max, min)
        };
        let current = window.bounds();
        let center_x = f32::from(current.origin.x) + f32::from(current.size.width) / 2.0;
        let center_y = f32::from(current.origin.y) + f32::from(current.size.height) / 2.0;
        let x = clamp_window_origin(
            center_x - framed.width / 2.0,
            f32::from(area.origin.x),
            f32::from(area.size.width),
            framed.width,
        );
        let y = clamp_window_origin(
            center_y - framed.height / 2.0,
            f32::from(area.origin.y),
            f32::from(area.size.height),
            framed.height,
        );
        Some(Bounds {
            origin: point(px(x), px(y)),
            size: size(px(framed.width), px(framed.height)),
        })
    }

    fn apply_sticker_bounds(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        bounds: Bounds<Pixels>,
    ) {
        self.sticker_pending_bounds = None;
        if set_window_client_bounds(window, bounds) {
            window.bounds_changed(cx);
        }
    }

    fn queue_sticker_bounds(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        bounds: Bounds<Pixels>,
    ) {
        self.sticker_pending_bounds = Some(bounds);
        if !self.sticker_resize_scheduled {
            self.sticker_resize_scheduled = true;
            let weak = cx.weak_entity();
            window.on_next_frame(move |window, cx| {
                let bounds = weak
                    .update(cx, |this, _cx| {
                        this.sticker_resize_scheduled = false;
                        if this.borderless {
                            this.sticker_pending_bounds.take()
                        } else {
                            this.sticker_pending_bounds = None;
                            None
                        }
                    })
                    .ok()
                    .flatten();
                if let Some(bounds) = bounds
                    && set_window_client_bounds(window, bounds)
                {
                    window.bounds_changed(cx);
                }
            });
        }
        cx.notify();
    }

    fn sticker_scale_bounds(
        &self,
        window: &Window,
        image: SizeF,
        scale: f32,
        anchor: StickerAnchor,
    ) -> Bounds<Pixels> {
        let pixel_scale = window.scale_factor().max(0.01);
        let current = window.bounds();
        let cur_w = f32::from(current.size.width).max(1.0);
        let cur_h = f32::from(current.size.height).max(1.0);
        let width = (image.width * scale / pixel_scale).max(1.0);
        let height = (image.height * scale / pixel_scale).max(1.0);
        let (x, y) = match anchor {
            StickerAnchor::Center => {
                let center_x = f32::from(current.origin.x) + cur_w / 2.0;
                let center_y = f32::from(current.origin.y) + cur_h / 2.0;
                (center_x - width / 2.0, center_y - height / 2.0)
            }
            StickerAnchor::Cursor(position) => {
                let local_x = f32::from(position.x);
                let local_y = f32::from(position.y);
                let u = local_x / cur_w;
                let v = local_y / cur_h;
                let screen_x = f32::from(current.origin.x) + local_x;
                let screen_y = f32::from(current.origin.y) + local_y;
                (screen_x - u * width, screen_y - v * height)
            }
        };
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    fn set_sticker_zoom(
        &mut self,
        zoom: ZoomMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(image) = self.image_size() else {
            return false;
        };
        let pixel_scale = window.scale_factor();
        if pixel_scale <= 0.0 {
            return false;
        }
        match zoom {
            ZoomMode::Fit => {
                let Some(bounds) = self.sticker_fit_bounds(window, cx) else {
                    return false;
                };
                self.zoom = ZoomMode::Fit;
                self.pan = PointF::default();
                self.apply_sticker_bounds(window, cx, bounds);
                true
            }
            ZoomMode::Fixed(scale) => {
                let (min_scale, max_scale) = sticker_scale_limits(image, pixel_scale);
                let scale = scale.clamp(min_scale, max_scale);
                let bounds = self.sticker_scale_bounds(window, image, scale, StickerAnchor::Center);
                self.zoom = ZoomMode::Fixed(scale);
                self.pan = PointF::default();
                self.apply_sticker_bounds(window, cx, bounds);
                true
            }
        }
    }

    fn zoom_sticker_at(
        &mut self,
        factor: f32,
        cursor: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(image) = self.image_size() else {
            return false;
        };
        let pixel_scale = window.scale_factor();
        if !factor.is_finite() || factor <= 0.0 || pixel_scale <= 0.0 {
            return false;
        }
        let viewport = self.viewer_size(window);
        let current = view::effective_scale(self.view_state(), viewport, image, pixel_scale, true);
        let (min_scale, max_scale) = sticker_scale_limits(image, pixel_scale);
        let scale = (current * factor).clamp(min_scale, max_scale);
        if (scale - current).abs() <= f32::EPSILON {
            return false;
        }
        let anchor = match cursor {
            Some(position) => StickerAnchor::Cursor(position),
            None => StickerAnchor::Center,
        };
        let bounds = self.sticker_scale_bounds(window, image, scale, anchor);
        self.zoom = ZoomMode::Fixed(scale);
        self.pan = PointF::default();
        self.queue_sticker_bounds(window, cx, bounds);
        true
    }

    fn restore_borderless_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self.borderless_return_bounds.take() else {
            return;
        };
        let was_maximized = std::mem::take(&mut self.borderless_was_maximized);
        let current = window.bounds();
        let center_x = f32::from(current.origin.x) + f32::from(current.size.width) / 2.0;
        let center_y = f32::from(current.origin.y) + f32::from(current.size.height) / 2.0;
        leave_sticker_chrome(window, self.borderless_chrome.take());
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        let width = f32::from(saved.size.width).max(1.0);
        let height = f32::from(saved.size.height).max(1.0);
        let (x, y) = match window.display(cx).map(|display| display.visible_bounds()) {
            Some(area) => (
                clamp_window_origin(
                    center_x - width / 2.0,
                    f32::from(area.origin.x),
                    f32::from(area.size.width),
                    width,
                ),
                clamp_window_origin(
                    center_y - height / 2.0,
                    f32::from(area.origin.y),
                    f32::from(area.size.height),
                    height,
                ),
            ),
            None => (center_x - width / 2.0, center_y - height / 2.0),
        };
        if set_window_client_bounds(
            window,
            Bounds {
                origin: point(px(x), px(y)),
                size: size(px(width), px(height)),
            },
        ) {
            window.bounds_changed(cx);
        }
        if was_maximized {
            window.zoom_window();
        }
    }

    fn on_toggle_borderless(
        &mut self,
        _: &ToggleBorderless,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open && !self.modal_open() {
            self.toggle_borderless(window, cx);
        }
    }

    fn toggle_borderless(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.borderless_pending {
            self.borderless_pending = false;
            cx.notify();
        } else if self.borderless {
            self.exit_borderless_by_user(window, cx);
        } else if window.is_fullscreen() {
            window.toggle_fullscreen();
            self.borderless_pending = true;
            self.enter_borderless_when_windowed(window, cx);
        } else {
            self.set_borderless(true, window, cx);
        }
    }

    fn exit_borderless_by_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.borderless_auto_suppressed = true;
        self.set_borderless(false, window, cx);
    }

    fn enter_borderless_when_windowed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..60 {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let done = this.update_in(cx, |this, window, cx| {
                    if !this.borderless_pending {
                        return true;
                    }
                    if window.is_fullscreen() {
                        return false;
                    }
                    this.borderless_pending = false;
                    this.set_borderless(true, window, cx);
                    true
                });
                match done {
                    Ok(true) | Err(_) => return,
                    Ok(false) => continue,
                }
            }
            let _ = this.update_in(cx, |this, _, _| {
                this.borderless_pending = false;
            });
        })
        .detach();
    }

    fn toggle_borderless_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.borderless {
            return;
        }
        self.borderless_pinned = !self.borderless_pinned;
        set_sticker_topmost(window, self.borderless_pinned);
        cx.notify();
    }

    fn on_toggle_fullscreen(
        &mut self,
        _: &ToggleFullscreen,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self.borderless || self.borderless_pending || self.modal_open() {
            return;
        }
        window.toggle_fullscreen();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.borderless_pending = false;
        if self.borderless {
            self.set_borderless(false, window, cx);
        }
        self.settings_open = true;
        self.menu_open = false;
        self.close_zoom_menu(window, cx);
        self.zoom_osd = None;
        self.cancel_zoom_animation();
        self.context_menu = None;
        self.context_edit_submenu = false;
        self.font_list_open = false;
        self.drag = None;
        self.slider_drag = false;
        self.filmstrip_visible = false;
        self.refresh_thumb_cache_stats(cx);
        self.sync_animation(cx);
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
            if let Some(pos) = pool
                .iter()
                .position(|name| name.eq_ignore_ascii_case(&want))
            {
                ordered.push(pool.remove(pos));
            }
        }
        ordered.extend(pool);
        self.font_names = ordered;
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.sync_animation(cx);
        cx.notify();
        if self.settings.borderless_mode
            && !self.borderless
            && !self.borderless_auto_suppressed
            && self.displayed.is_some()
        {
            self.toggle_borderless(window, cx);
        }
    }

    fn refresh_thumb_cache_stats(&mut self, cx: &mut Context<Self>) {
        self.thumb_stats_generation += 1;
        let generation = self.thumb_stats_generation;
        let dir = self.thumb_cache_dir.clone();
        let task = cx
            .background_executor()
            .spawn(async move { thumbs::cache_stats(&dir) });
        cx.spawn(async move |this, cx| {
            let stats = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.thumb_stats_generation != generation {
                    return;
                }
                this.thumb_cache_stats = Some(stats);
                if this.settings_open && this.settings_section == SettingsSection::Performance {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn mutate_settings(&mut self, cx: &mut Context<Self>, mutate: impl FnOnce(&mut Settings)) {
        let old = self.settings.clone();
        mutate(&mut self.settings);
        self.settings.normalize();
        if let Err(err) = self.settings.save() {
            self.show_notice(format!("保存设置失败：{err:#}"), true, cx);
        }
        if old.cache_budget_mb != self.settings.cache_budget_mb {
            self.evict_cache(cx);
            self.preload_skipped.clear();
            self.preload_neighbors(cx);
        }
        if old.autoplay_animation != self.settings.autoplay_animation {
            if !self.settings.autoplay_animation {
                self.anim_generation += 1;
                self.anim_running = false;
                self.anim_frame = 0;
            }
            self.sync_animation(cx);
        }
        if old.preload_neighbors != self.settings.preload_neighbors
            && self.settings.preload_neighbors
        {
            self.preload_skipped.clear();
            self.preload_neighbors(cx);
        }
        if old.borderless_mode != self.settings.borderless_mode {
            self.borderless_auto_suppressed = false;
        }
        if old.interaction_quality != self.settings.interaction_quality {
            self.interaction_until = None;
            self.interaction_timer_running = false;
            self.interaction_generation += 1;
        }
        cx.notify();
    }

    fn clear_thumb_cache(&mut self, cx: &mut Context<Self>) {
        self.thumb_stats_generation += 1;
        let generation = self.thumb_stats_generation;
        let dir = self.thumb_cache_dir.clone();
        let task = cx.background_executor().spawn(async move {
            let removed = thumbs::clear_cache(&dir);
            let stats = thumbs::cache_stats(&dir);
            (removed, stats)
        });
        cx.spawn(async move |this, cx| {
            let (removed, stats) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.thumb_stats_generation != generation {
                    return;
                }
                this.thumb_cache_stats = Some(stats);
                let message = if removed == 0 {
                    "缩略图缓存已是空的".to_string()
                } else {
                    format!("已清理 {removed} 个缩略图缓存文件")
                };
                this.set_info_notice(message, cx);
            });
        })
        .detach();
    }

    fn on_drop_paths(
        &mut self,
        paths: &ExternalPaths,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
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
        self.borderless_auto_suppressed = false;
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
        if self
            .dir
            .as_deref()
            .is_some_and(|current| paths_match(current, &dir))
            && let Some(index) = self
                .entries
                .iter()
                .position(|entry| paths_match(entry, &path))
        {
            self.show_index(index, cx);
            return;
        }

        self.open_generation += 1;
        let generation = self.open_generation;
        self.target = Some(path.clone());
        self.notice = None;
        self.sync_animation(cx);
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
                        let found = entries.iter().position(|entry| paths_match(entry, &path));
                        this.entries = entries;
                        this.dir = Some(dir);
                        this.reset_thumbs(cx);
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
        self.borderless_auto_suppressed = false;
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
                        this.reset_thumbs(cx);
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
        if index != self.index {
            self.nav_direction = if index > self.index { 1 } else { -1 };
        }
        let path = self.entries[index].clone();
        self.index = index;
        self.target = Some(path.clone());
        self.notice = None;
        self.zoom_osd = None;
        self.cancel_zoom_animation();
        self.dismiss_zoom_menu(cx);
        self.context_menu = None;
        self.context_edit_submenu = false;
        self.clear_preview(cx);
        self.sync_animation(cx);
        self.ensure_visible_thumbs(cx);
        if let Some(cached) = self.cache_get(&path) {
            self.apply_displayed(
                path,
                cached.image,
                cached.preview,
                cached.width,
                cached.height,
                cached.downsampled_from,
                cached.format_label,
                cached.file_size,
                cx,
            );
        } else {
            if let Some(thumb) = self.thumbs.get(&path).cloned() {
                self.set_preview(path.clone(), thumb, cx);
            }
            self.request_decode(path, Priority::High, true, cx);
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
        if !self.settings_open && !self.modal_open() {
            self.step(-1, cx);
        }
    }

    fn on_next_image(&mut self, _: &NextImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && !self.modal_open() {
            self.step(1, cx);
        }
    }

    fn on_first_image(&mut self, _: &FirstImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && !self.modal_open() && !self.entries.is_empty() {
            self.show_index(0, cx);
        }
    }

    fn on_last_image(&mut self, _: &LastImage, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && !self.modal_open() && !self.entries.is_empty() {
            self.show_index(self.entries.len() - 1, cx);
        }
    }

    // ----- image decoding -----

    fn request_decode(
        &mut self,
        path: PathBuf,
        priority: Priority,
        stage_animation: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.in_flight.insert(path.clone()) {
            return;
        }
        let svg_renderer = cx.svg_renderer();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let staged = if stage_animation {
                let check_path = path.clone();
                executor
                    .spawn(async move { decode::is_animation_candidate(&check_path) })
                    .await
            } else {
                false
            };
            if staged {
                if formats::is_webm(&path) {
                    let head_path = path.clone();
                    let head_task = executor.spawn_with_priority(Priority::High, async move {
                        load_webm_head_image(&head_path)
                    });
                    let head = head_task.await;
                    let continue_full = match head {
                        Ok((loaded, finished)) => this
                            .update(cx, |this, cx| {
                                this.on_staged_decoded(path.clone(), loaded, finished, cx);
                                !finished
                            })
                            .unwrap_or(false),
                        Err(_) => true,
                    };
                    if !continue_full {
                        return;
                    }
                } else {
                    let still_path = path.clone();
                    let still_svg = svg_renderer.clone();
                    let still_task = executor.spawn_with_priority(Priority::High, async move {
                        load_still_image(&still_path, still_svg)
                    });
                    let still = still_task.await;
                    let updated = this.update(cx, |this, cx| {
                        if let Ok(loaded) = still {
                            this.on_still_decoded(path.clone(), loaded, cx);
                        }
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            }
            let full_path = path.clone();
            let full_svg = svg_renderer;
            let full_task = executor.spawn_with_priority(priority, async move {
                load_image(&full_path, full_svg)
            });
            let result = full_task.await;
            let _ = this.update(cx, |this, cx| this.on_decoded(path, result, cx));
        })
        .detach();
    }

    fn on_staged_decoded(
        &mut self,
        path: PathBuf,
        loaded: LoadedImage,
        finished: bool,
        cx: &mut Context<Self>,
    ) {
        if finished {
            self.in_flight.remove(&path);
        }
        if self.cache.get(&path).is_some_and(|cached| {
            cached.image.frame_count() >= loaded.image.frame_count()
        }) {
            return;
        }
        let is_target = self.target.as_deref() == Some(path.as_path());
        let LoadedImage {
            image,
            preview,
            width,
            height,
            downsampled_from,
            format_label,
            file_size,
        } = loaded;
        self.cache_insert(
            path.clone(),
            image.clone(),
            preview.clone(),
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
                preview,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
                cx,
            );
        }
    }

    fn on_still_decoded(&mut self, path: PathBuf, loaded: LoadedImage, cx: &mut Context<Self>) {
        if self.cache.contains_key(&path)
            || self
                .displayed
                .as_ref()
                .is_some_and(|displayed| displayed.path == path && displayed.image.frame_count() > 1)
        {
            return;
        }
        let is_target = self.target.as_deref() == Some(path.as_path());
        let LoadedImage {
            image,
            preview,
            width,
            height,
            downsampled_from,
            format_label,
            file_size,
        } = loaded;
        self.cache_insert(
            path.clone(),
            image.clone(),
            preview.clone(),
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
                preview,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
                cx,
            );
        }
    }

    fn on_decoded(&mut self, path: PathBuf, result: Result<LoadedImage>, cx: &mut Context<Self>) {
        self.in_flight.remove(&path);
        let is_target = self.target.as_deref() == Some(path.as_path());
        match result {
            Ok(loaded) => {
                let LoadedImage {
                    image,
                    preview,
                    width,
                    height,
                    downsampled_from,
                    format_label,
                    file_size,
                } = loaded;
                self.cache_insert(
                    path.clone(),
                    image.clone(),
                    preview.clone(),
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
                        preview,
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
                if self
                    .cache
                    .get(&path)
                    .is_some_and(|entry| entry.image.frame_count() <= 1)
                    && let Some(entry) = self.cache.remove(&path)
                {
                    self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
                    self.drop_cache_entry(entry, cx);
                }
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
                        self.leave_borderless_if_empty(cx);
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
        preview: Option<Arc<RenderImage>>,
        width: u32,
        height: u32,
        downsampled_from: Option<(u32, u32)>,
        format_label: String,
        file_size: u64,
        cx: &mut Context<Self>,
    ) {
        let path_for_preview = path.clone();
        let same = self
            .displayed
            .as_ref()
            .is_some_and(|displayed| displayed.path == path);
        self.clear_preview(cx);
        if same {
            let new_frame_count = image.frame_count().max(1);
            let upgrade = self
                .displayed
                .as_ref()
                .is_some_and(|displayed| new_frame_count > displayed.image.frame_count());
            if upgrade {
                let resume_frame = self.anim_frame;
                let mut replaced_image = None;
                let mut replaced_preview = None;
                if let Some(displayed) = self.displayed.as_mut() {
                    if displayed.image.id != image.id {
                        replaced_image = Some(std::mem::replace(&mut displayed.image, image));
                    } else {
                        displayed.image = image;
                    }
                    let old_preview = std::mem::replace(&mut displayed.preview, preview);
                    if let Some(old_preview) = old_preview
                        && displayed
                            .preview
                            .as_ref()
                            .is_none_or(|current| current.id != old_preview.id)
                    {
                        replaced_preview = Some(old_preview);
                    }
                    displayed.width = width;
                    displayed.height = height;
                    displayed.downsampled_from = downsampled_from;
                    displayed.format_label = format_label;
                    displayed.file_size = file_size;
                }
                if let Some(old) = replaced_image
                    && !self.cache_uses_image(old.id)
                {
                    cx.drop_image(old, None);
                }
                if let Some(old) = replaced_preview
                    && !self.cache_uses_image(old.id)
                {
                    cx.drop_image(old, None);
                }
                self.anim_frame = resume_frame % new_frame_count;
                self.anim_generation += 1;
                self.anim_running = false;
                self.sync_animation(cx);
            }
        } else {
            let edited = self.edited_paths.contains(&path);
            let previous = self.displayed.replace(Displayed {
                path,
                image,
                preview,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
                edited,
            });
            if let Some(previous) = previous {
                if !self.cache_uses_image(previous.image.id) {
                    cx.drop_image(previous.image, None);
                }
                if let Some(old_preview) = previous.preview
                    && !self.cache_uses_image(old_preview.id)
                {
                    cx.drop_image(old_preview, None);
                }
            }
            self.clear_tile_cache(cx);
            self.sticker_pending_bounds = None;
            let default_zoom = if self.borderless {
                DefaultZoom::Fit
            } else {
                self.settings.default_zoom
            };
            self.zoom = match default_zoom {
                DefaultZoom::Fit => ZoomMode::Fit,
                DefaultZoom::Actual => ZoomMode::Fixed(1.0),
            };
            self.pan = PointF::default();
            self.cancel_zoom_animation();
            self.drag = None;
            self.sticker_drag = None;
            self.notice = None;
            self.dismiss_zoom_menu(cx);
            self.anim_frame = 0;
            self.anim_generation += 1;
            self.anim_running = false;
            self.sync_animation(cx);
            let auto_borderless = !self.borderless
                && self.settings.borderless_mode
                && !self.borderless_auto_suppressed
                && !self.settings_open;
            if self.borderless || auto_borderless {
                let handle = self.window_handle;
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |this, window, cx| {
                        if !this.borderless {
                            if this.settings.borderless_mode
                                && !this.borderless_auto_suppressed
                                && !this.settings_open
                            {
                                this.set_borderless(true, window, cx);
                            }
                            return;
                        }
                        this.fit_borderless_window(window, cx);
                        cx.notify();
                    });
                });
            }
            self.evict_cache(cx);
        }
        let needs_preview = self.displayed.as_ref().is_some_and(|displayed| {
            displayed.preview.is_none() && preview_eligible(&displayed.image)
        });
        if needs_preview {
            let image_for_preview = self
                .displayed
                .as_ref()
                .map(|displayed| displayed.image.clone())
                .expect("displayed image exists");
            self.request_display_preview(path_for_preview, image_for_preview, cx);
        }
        self.preload_skipped.clear();
        self.preload_neighbors(cx);
        self.ensure_visible_thumbs(cx);
        cx.notify();
    }

    fn request_display_preview(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let task_image = image.clone();
        let check_path = path.clone();
        let loader = cx
            .background_executor()
            .spawn_with_priority(Priority::Low, async move {
                if decode::is_animation_candidate(&check_path) {
                    return None;
                }
                build_display_preview(&task_image)
            });
        cx.spawn(async move |this, cx| {
            let Some(preview) = loader.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.on_display_preview_ready(path, image, preview, cx);
            });
        })
        .detach();
    }

    fn on_display_preview_ready(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        preview: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if let Some(displayed) = self.displayed.as_mut()
            && displayed.path == path
            && displayed.image.id == image.id
            && displayed.image.frame_count() == 1
            && displayed.preview.is_none()
        {
            displayed.preview = Some(preview.clone());
            changed = true;
        }
        let mut added_cache_bytes = 0usize;
        if let Some(entry) = self.cache.get_mut(&path)
            && entry.image.id == image.id
            && entry.preview.is_none()
        {
            let bytes = render_image_bytes(&preview);
            entry.preview = Some(preview);
            entry.bytes = entry.bytes.saturating_add(bytes);
            added_cache_bytes = bytes;
        }
        if added_cache_bytes > 0 {
            self.cache_bytes = self.cache_bytes.saturating_add(added_cache_bytes);
            self.evict_cache(cx);
        }
        if changed {
            cx.notify();
        }
    }

    fn sync_animation(&mut self, cx: &mut Context<Self>) {
        let frame_count = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.image.frame_count())
            .unwrap_or(0);
        let target_matches = self.displayed.as_ref().is_some_and(|displayed| {
            self.target.as_deref() == Some(displayed.path.as_path())
        });
        let should_run = frame_count > 1
            && target_matches
            && self.settings.autoplay_animation
            && !self.settings_open
            && self.window_active
            && self.window_visible
            && !cx.reduce_motion();
        if should_run {
            self.start_animation(cx);
        } else if self.anim_running {
            self.anim_generation += 1;
            self.anim_running = false;
        }
    }

    fn start_animation(&mut self, cx: &mut Context<Self>) {
        let frame_count = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.image.frame_count())
            .unwrap_or(0);
        if frame_count <= 1
            || !self.settings.autoplay_animation
            || self.settings_open
            || !self.window_active
            || !self.window_visible
            || cx.reduce_motion()
            || self.anim_running
        {
            return;
        }
        self.anim_running = true;
        let generation = self.anim_generation;
        cx.spawn(async move |this, cx| {
            let mut deadline = match this.update(cx, |this, cx| {
                if this.anim_generation != generation || cx.reduce_motion() {
                    return None;
                }
                let displayed = this.displayed.as_ref()?;
                let count = displayed.image.frame_count();
                if count <= 1 {
                    return None;
                }
                let frame = this.anim_frame % count;
                Some(Duration::from_millis(animation_frame_delay(
                    &displayed.image,
                    frame,
                )))
            }) {
                Ok(Some(delay)) => Instant::now() + delay,
                _ => {
                    let _ = this.update(cx, |this, _| {
                        if this.anim_generation == generation {
                            this.anim_running = false;
                        }
                    });
                    return;
                }
            };
            loop {
                let wait = deadline.saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let now = Instant::now();
                let step = this.update(cx, |this, cx| {
                    if this.anim_generation != generation || cx.reduce_motion() {
                        return None;
                    }
                    let displayed = this.displayed.as_ref()?;
                    let count = displayed.image.frame_count();
                    if count <= 1 {
                        return None;
                    }
                    let mut late = now.saturating_duration_since(deadline);
                    let mut frame = (this.anim_frame + 1) % count;
                    let mut delay = Duration::from_millis(animation_frame_delay(
                        &displayed.image,
                        frame,
                    ));
                    let mut skipped = 0usize;
                    let max_skips = count.min(256);
                    while late >= delay && skipped < max_skips {
                        late -= delay;
                        frame = (frame + 1) % count;
                        delay = Duration::from_millis(animation_frame_delay(
                            &displayed.image,
                            frame,
                        ));
                        skipped += 1;
                    }
                    if skipped == max_skips {
                        late = Duration::ZERO;
                    }
                    this.anim_frame = frame;
                    cx.notify();
                    Some((delay, late))
                });
                match step {
                    Ok(Some((delay, late))) => {
                        deadline = now - late + delay;
                    }
                    _ => {
                        let _ = this.update(cx, |this, _| {
                            if this.anim_generation == generation {
                                this.anim_running = false;
                            }
                        });
                        break;
                    }
                }
            }
        })
        .detach();
    }

    fn preload_neighbors(&mut self, cx: &mut Context<Self>) {
        if !self.settings.preload_neighbors || self.preload_in_flight.is_some() {
            return;
        }
        let Some(current) = self.displayed.as_ref().map(|d| d.path.clone()) else {
            return;
        };
        let Some(index) = self.entries.iter().position(|entry| entry == &current) else {
            return;
        };
        let mut candidates = Vec::with_capacity(2);
        if self.nav_direction >= 0 {
            if index + 1 < self.entries.len() {
                candidates.push(self.entries[index + 1].clone());
            }
            if index > 0 {
                candidates.push(self.entries[index - 1].clone());
            }
        } else {
            if index > 0 {
                candidates.push(self.entries[index - 1].clone());
            }
            if index + 1 < self.entries.len() {
                candidates.push(self.entries[index + 1].clone());
            }
        }
        let budget = self.settings.cache_budget_bytes();
        for path in candidates {
            if self.cache.contains_key(&path)
                || self.in_flight.contains(&path)
                || self.preload_skipped.contains(&path)
            {
                continue;
            }
            self.start_preload(path, budget, cx);
            break;
        }
    }

    fn start_preload(&mut self, path: PathBuf, budget: usize, cx: &mut Context<Self>) {
        if !self.in_flight.insert(path.clone()) {
            return;
        }
        self.preload_in_flight = Some(path.clone());
        let svg_renderer = cx.svg_renderer();
        let task_path = path.clone();
        let loader = cx
            .background_executor()
            .spawn_with_priority(Priority::Medium, async move {
                load_preload_image(&task_path, svg_renderer, budget)
            });
        cx.spawn(async move |this, cx| {
            let result = loader.await;
            let _ = this.update(cx, |this, cx| this.on_preload_done(path, result, cx));
        })
        .detach();
    }

    fn on_preload_done(
        &mut self,
        path: PathBuf,
        result: Result<Option<LoadedImage>>,
        cx: &mut Context<Self>,
    ) {
        self.in_flight.remove(&path);
        if self.preload_in_flight.as_deref() == Some(path.as_path()) {
            self.preload_in_flight = None;
        }
        match result {
            Ok(Some(loaded)) => {
                let is_target = self.target.as_deref() == Some(path.as_path());
                let useful = is_target || self.is_neighbor_of_displayed(&path);
                if useful {
                    let LoadedImage {
                        image,
                        preview,
                        width,
                        height,
                        downsampled_from,
                        format_label,
                        file_size,
                    } = loaded;
                    self.cache_insert(
                        path.clone(),
                        image.clone(),
                        preview.clone(),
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
                            preview,
                            width,
                            height,
                            downsampled_from,
                            format_label,
                            file_size,
                            cx,
                        );
                    }
                }
            }
            Ok(None) | Err(_) => {
                self.preload_skipped.insert(path.clone());
                if self.target.as_deref() == Some(path.as_path()) {
                    self.request_decode(path, Priority::High, true, cx);
                }
            }
        }
        self.preload_neighbors(cx);
    }

    fn is_neighbor_of_displayed(&self, path: &Path) -> bool {
        let Some(current) = self.displayed.as_ref().map(|displayed| &displayed.path) else {
            return false;
        };
        let Some(index) = self.entries.iter().position(|entry| entry == current) else {
            return false;
        };
        (index > 0 && self.entries[index - 1] == path)
            || (index + 1 < self.entries.len() && self.entries[index + 1] == path)
    }

    fn cache_get(&mut self, path: &Path) -> Option<CachedImage> {
        self.cache_tick += 1;
        let tick = self.cache_tick;
        let entry = self.cache.get_mut(path)?;
        entry.last_used = tick;
        Some(CachedImage {
            image: entry.image.clone(),
            preview: entry.preview.clone(),
            width: entry.width,
            height: entry.height,
            downsampled_from: entry.downsampled_from,
            format_label: entry.format_label.clone(),
            file_size: entry.file_size,
        })
    }

    fn cache_uses_image(&self, id: gpui::ImageId) -> bool {
        self.cache.values().any(|entry| {
            entry.image.id == id || entry.preview.as_ref().is_some_and(|preview| preview.id == id)
        })
    }

    fn displayed_uses_image(&self, id: gpui::ImageId) -> bool {
        self.displayed.as_ref().is_some_and(|displayed| {
            displayed.image.id == id
                || displayed
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.id == id)
        })
    }

    pub(super) fn clear_tile_cache(&self, cx: &mut Context<Self>) {
        let tiles: Vec<Arc<RenderImage>> = self
            .tile_cache
            .borrow_mut()
            .entries
            .drain()
            .map(|(_, (tile, _))| tile)
            .collect();
        for tile in tiles {
            cx.drop_image(tile, None);
        }
    }

    fn drop_cache_entry(&self, entry: CacheEntry, cx: &mut Context<Self>) {
        if !self.displayed_uses_image(entry.image.id) {
            cx.drop_image(entry.image, None);
        }
        if let Some(preview) = entry.preview
            && !self.displayed_uses_image(preview.id)
        {
            cx.drop_image(preview, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cache_insert(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        preview: Option<Arc<RenderImage>>,
        width: u32,
        height: u32,
        downsampled_from: Option<(u32, u32)>,
        format_label: String,
        file_size: u64,
        cx: &mut Context<Self>,
    ) {
        let bytes = width as usize * height as usize * 4 * image.frame_count().max(1)
            + preview.as_deref().map_or(0, render_image_bytes);
        if let Some(old) = self.cache.remove(&path) {
            self.cache_bytes = self.cache_bytes.saturating_sub(old.bytes);
            if old.image.id != image.id && !self.displayed_uses_image(old.image.id) {
                cx.drop_image(old.image, None);
            }
            if let Some(old_preview) = old.preview
                && preview
                    .as_ref()
                    .is_none_or(|current| current.id != old_preview.id)
                && !self.displayed_uses_image(old_preview.id)
            {
                cx.drop_image(old_preview, None);
            }
        }
        self.cache_tick += 1;
        self.cache.insert(
            path,
            CacheEntry {
                image,
                preview,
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
        let budget = self.settings.cache_budget_bytes();
        if self.cache_bytes <= budget {
            return;
        }
        let pinned = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.path.clone());
        let mut victims: Vec<(u64, PathBuf)> = self
            .cache
            .iter()
            .filter(|(path, _)| {
                pinned.as_ref() != Some(*path) && self.target.as_ref() != Some(*path)
            })
            .map(|(path, entry)| (entry.last_used, path.clone()))
            .collect();
        victims.sort_unstable_by_key(|(last_used, _)| *last_used);
        for (_, path) in victims {
            if self.cache_bytes <= budget {
                break;
            }
            if let Some(entry) = self.cache.remove(&path) {
                self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
                self.drop_cache_entry(entry, cx);
            }
        }
    }

    // ----- thumbnails -----

    fn reset_thumbs(&mut self, cx: &mut Context<Self>) {
        self.thumbs_generation += 1;
        let preview_id = self.preview.as_ref().map(|preview| preview.image.id);
        let preview_in_thumbs = preview_id
            .is_some_and(|id| self.thumbs.values().any(|thumb| thumb.id == id));
        if let Some(preview) = self.preview.take()
            && !preview_in_thumbs
        {
            cx.drop_image(preview.image, None);
        }
        for (_, thumb) in self.thumbs.drain() {
            cx.drop_image(thumb, None);
        }
        self.thumb_failed.clear();
        self.thumb_queue.clear();
        self.preload_skipped.clear();
    }

    fn thumb_in_range(&self, path: &Path) -> bool {
        let range = self.filmstrip_range();
        self.entries
            .get(range)
            .is_some_and(|slice| slice.iter().any(|entry| entry == path))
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
            self.index.saturating_sub(count / 2).min(len - count)
        };
        start..(start + count).min(len)
    }

    fn ensure_visible_thumbs(&mut self, cx: &mut Context<Self>) {
        let range = self.filmstrip_range();
        self.thumb_queue.clear();
        if range.is_empty() {
            return;
        }
        let padding = range.len().min(16);
        let keep_start = range.start.saturating_sub(padding);
        let keep_end = (range.end + padding).min(self.entries.len());
        let keep: HashSet<PathBuf> = self.entries[keep_start..keep_end].iter().cloned().collect();
        let evicted_thumbs: Vec<Arc<RenderImage>> = self
            .thumbs
            .extract_if(|path, _| !keep.contains(path))
            .map(|(_, image)| image)
            .collect();
        for thumb in evicted_thumbs {
            if self
                .preview
                .as_ref()
                .is_none_or(|preview| preview.image.id != thumb.id)
            {
                cx.drop_image(thumb, None);
            }
        }
        self.thumb_failed.retain(|path| keep.contains(path));

        let center = self.index;
        let mut order: Vec<usize> = range.collect();
        order.sort_by_key(|&i| (i as isize - center as isize).unsigned_abs());
        for i in order {
            let path = self.entries[i].clone();
            if self.thumbs.contains_key(&path) || self.thumb_failed.contains(&path) {
                continue;
            }
            if self.thumb_in_flight.iter().any(|(_, active)| active == &path) {
                continue;
            }
            self.thumb_queue.push_back(path);
        }
        self.pump_thumb_queue(cx);
    }

    fn pump_thumb_queue(&mut self, cx: &mut Context<Self>) {
        while self.thumb_in_flight.len() < THUMB_WORKERS {
            let Some(path) = self.thumb_queue.pop_front() else {
                break;
            };
            if self.thumbs.contains_key(&path)
                || self.thumb_failed.contains(&path)
                || self.thumb_in_flight.iter().any(|(_, active)| active == &path)
            {
                continue;
            }
            let generation = self.thumbs_generation;
            self.thumb_in_flight.push((generation, path.clone()));
            let svg_renderer = cx.svg_renderer();
            let cache_dir = self.thumb_cache_dir.clone();
            let task_path = path.clone();
            let loader = cx
                .background_executor()
                .spawn_with_priority(Priority::Low, async move {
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
        if let Some(pos) = self
            .thumb_in_flight
            .iter()
            .position(|(active_generation, active)| {
                *active_generation == generation && active == &path
            })
        {
            self.thumb_in_flight.remove(pos);
        }
        if generation != self.thumbs_generation {
            self.ensure_visible_thumbs(cx);
            return;
        }
        if self.thumb_in_range(&path) {
            let is_target = self.target.as_deref() == Some(path.as_path())
                && self
                    .displayed
                    .as_ref()
                    .is_none_or(|displayed| displayed.path != path);
            match result {
                Ok(image) => {
                    self.thumbs.insert(path.clone(), image.clone());
                    if is_target {
                        self.set_preview(path, image, cx);
                        cx.notify();
                    } else if self.filmstrip_visible {
                        cx.notify();
                    }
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
        self.dismiss_zoom_menu(cx);
        cx.notify();
    }

    fn register_associations(&mut self, cx: &mut Context<Self>) {
        let selected = self.settings.selected_association_ids();
        let extensions: Vec<&'static str> = formats::all_formats()
            .filter(|format| selected.iter().any(|id| id == format.id))
            .flat_map(|format| format.extensions.iter().copied())
            .collect();
        if extensions.is_empty() {
            self.set_error_notice("请先选择至少一种文件格式".into(), cx);
            return;
        }
        let count = selected.len();
        let task = cx
            .background_executor()
            .spawn(async move { crate::associations::register(&extensions) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice(
                    format!(
                        "已注册 {count} 种格式；如默认应用未切换，请点「设为默认…」或右键选择 Lumen"
                    ),
                    cx,
                ),
                Err(err) => this.set_error_notice(format!("注册文件关联失败：{err:#}"), cx),
            });
        })
        .detach();
    }

    fn open_default_apps(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = crate::associations::open_default_apps_settings() {
            self.set_error_notice(format!("打开默认应用设置失败：{err:#}"), cx);
        }
    }

    fn unregister_associations(&mut self, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { crate::associations::unregister() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice("已取消文件关联注册".into(), cx),
                Err(err) => this.set_error_notice(format!("取消文件关联注册失败：{err:#}"), cx),
            });
        })
        .detach();
    }

    // ----- context menu / file actions -----

    fn current_path(&self) -> Option<&Path> {
        self.target
            .as_deref()
            .or_else(|| self.displayed.as_ref().map(|displayed| displayed.path.as_path()))
    }

    fn modal_open(&self) -> bool {
        self.rename_dialog.is_some()
            || self.save_dialog.is_some()
            || self.editor.is_some()
    }

    fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        self.context_edit_submenu = false;
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    fn collapse_edit_submenu(
        &mut self,
        _: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context_edit_submenu {
            self.context_edit_submenu = false;
            cx.notify();
        }
    }

    fn on_viewer_right_click(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open
            || self.borderless
            || self.rename_dialog.is_some()
            || self.save_dialog.is_some()
            || self.current_path().is_none()
        {
            return;
        }
        self.menu_open = false;
        self.dismiss_zoom_menu(cx);
        self.context_edit_submenu = false;
        self.context_menu = Some(event.position);
        cx.notify();
    }

    fn on_context_backdrop_right(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open
            || self.borderless
            || self.rename_dialog.is_some()
            || self.save_dialog.is_some()
            || self.current_path().is_none()
        {
            self.close_context_menu(cx);
            return;
        }
        let viewport = viewport_size(window);
        let y = f32::from(event.position.y);
        let in_viewer = y >= TITLEBAR_HEIGHT && y <= viewport.height - BOTTOM_BAR_HEIGHT;
        if in_viewer {
            self.context_edit_submenu = false;
            self.context_menu = Some(event.position);
            cx.notify();
        } else {
            self.close_context_menu(cx);
        }
    }

    fn on_copy_image(&mut self, _: &CopyImage, _window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.copy_current_image(cx);
    }

    fn on_save_image_as(&mut self, _: &SaveImageAs, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.open_save_dialog(window, cx);
    }

    fn on_delete_image(&mut self, _: &DeleteImage, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.delete_current_image(window, cx);
    }

    fn on_rename_image(&mut self, _: &RenameImage, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.open_rename_dialog(window, cx);
    }

    fn on_edit_image(&mut self, _: &EditImage, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.open_editor(editor::EditTool::None, window, cx);
    }

    fn on_confirm_rename(
        &mut self,
        _: &ConfirmRename,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rename_dialog.is_some() {
            self.confirm_rename_dialog(window, cx);
        } else if self.save_dialog.is_some() {
            self.confirm_save_dialog(cx);
        } else if self.zoom_menu_open && self.zoom_input.is_some() {
            self.apply_zoom_input(window, cx);
        }
    }

    fn copy_current_image(&mut self, cx: &mut Context<Self>) {
        let Some(displayed) = self.displayed.as_ref() else {
            return;
        };
        let frame_count = displayed.image.frame_count().max(1);
        let frame = if frame_count > 1 {
            self.anim_frame % frame_count
        } else {
            0
        };
        let image = displayed.image.clone();
        let size = image.size(frame);
        let width = size.width.0.max(0) as u32;
        let height = size.height.0.max(0) as u32;
        let task = cx.background_executor().spawn(async move {
            let bytes = image.as_bytes(frame).context("读取像素失败")?;
            let dib = fileops::clipboard_dib(width, height, bytes)?;
            let png = fileops::clipboard_png(width, height, bytes)?;
            crate::platform::copy_image_to_clipboard(&dib, &png)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice("已复制图片".into(), cx),
                Err(err) => this.set_error_notice(format!("复制图片失败：{err:#}"), cx),
            });
        })
        .detach();
    }

    fn copy_current_path(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_path() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
        self.set_info_notice("已复制文件路径".into(), cx);
    }

    fn reveal_current_in_explorer(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        cx.reveal_path(&path);
    }

    fn delete_current_image(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        self.menu_open = false;
        self.dismiss_zoom_menu(cx);
        self.context_menu = None;
        self.context_edit_submenu = false;
        let task_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { crate::platform::recycle_path(&task_path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.on_current_image_deleted(path, result, cx);
            });
        })
        .detach();
    }

    fn on_current_image_deleted(
        &mut self,
        path: PathBuf,
        result: Result<()>,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = result {
            let message = format!("删除 {} 失败：{err:#}", display_name(&path));
            self.set_error_notice(message, cx);
            return;
        }
        let removed = self.entries.iter().position(|entry| entry == &path);
        if let Some(entry) = self.cache.remove(&path) {
            self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
            self.drop_cache_entry(entry, cx);
        }
        if let Some(thumb) = self.thumbs.remove(&path)
            && self
                .preview
                .as_ref()
                .is_none_or(|preview| preview.image.id != thumb.id)
        {
            cx.drop_image(thumb, None);
        }
        self.thumb_failed.remove(&path);
        self.preload_skipped.remove(&path);
        self.edited_paths.remove(&path);
        self.in_flight.remove(&path);
        let Some(index) = removed else {
            self.set_info_notice(format!("已删除 {}", display_name(&path)), cx);
            return;
        };
        self.entries.remove(index);
        if self.entries.is_empty() {
            if let Some(displayed) = self.displayed.take() {
                if !self.cache_uses_image(displayed.image.id) {
                    cx.drop_image(displayed.image, None);
                }
                if let Some(preview) = displayed.preview
                    && !self.cache_uses_image(preview.id)
                {
                    cx.drop_image(preview, None);
                }
            }
            self.target = None;
            self.clear_preview(cx);
            self.dir = None;
            self.index = 0;
            self.filmstrip_visible = false;
            self.drag = None;
            self.sticker_drag = None;
            self.clear_tile_cache(cx);
            self.reset_thumbs(cx);
            for (_, entry) in self.cache.drain() {
                cx.drop_image(entry.image, None);
                if let Some(preview) = entry.preview {
                    cx.drop_image(preview, None);
                }
            }
            self.cache_bytes = 0;
            self.anim_frame = 0;
            self.anim_generation += 1;
            self.anim_running = false;
            self.sync_animation(cx);
            if self.borderless {
                self.leave_borderless_if_empty(cx);
            }
            self.set_info_notice(
                format!("已删除 {}，文件夹已没有图片", display_name(&path)),
                cx,
            );
            cx.notify();
            return;
        }
        let next = index.min(self.entries.len() - 1);
        self.show_index(next, cx);
        self.set_info_notice(format!("已删除 {}", display_name(&path)), cx);
        cx.notify();
    }

    fn set_current_wallpaper(&mut self, cx: &mut Context<Self>) {
        let Some(displayed) = self.displayed.as_ref() else {
            return;
        };
        let frame_count = displayed.image.frame_count().max(1);
        let frame = if frame_count > 1 {
            self.anim_frame % frame_count
        } else {
            0
        };
        let image = displayed.image.clone();
        let size = image.size(frame);
        let width = size.width.0.max(0) as u32;
        let height = size.height.0.max(0) as u32;
        let task = cx.background_executor().spawn(async move {
            let bytes = image.as_bytes(frame).context("读取像素失败")?;
            let bmp = fileops::wallpaper_bmp(width, height, bytes)?;
            let dir = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("lumen");
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("创建目录失败：{}", dir.display()))?;
            let target = dir.join("wallpaper.bmp");
            std::fs::write(&target, bmp)
                .with_context(|| format!("写入壁纸失败：{}", target.display()))?;
            crate::platform::set_wallpaper(&target)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice("已设为桌面壁纸".into(), cx),
                Err(err) => this.set_error_notice(format!("设置壁纸失败：{err:#}"), cx),
            });
        })
        .detach();
    }

    // ----- viewport / zoom / pan -----

    fn fit_allow_upscale(&self) -> bool {
        self.borderless || self.settings.fit_allow_upscale
    }

    fn view_state(&self) -> ViewState {
        ViewState {
            zoom: self.zoom,
            pan: self.pan,
        }
    }

    fn image_size(&self) -> Option<SizeF> {
        if let Some(editor) = self.editor.as_ref() {
            let (width, height) = editor.dimensions();
            return Some(SizeF {
                width: width as f32,
                height: height as f32,
            });
        }
        self.displayed.as_ref().map(|displayed| SizeF {
            width: displayed.width as f32,
            height: displayed.height as f32,
        })
    }

    fn viewer_size(&self, window: &Window) -> SizeF {
        let total = viewport_size(window);
        let chrome = if self.borderless {
            0.0
        } else {
            TITLEBAR_HEIGHT + BOTTOM_BAR_HEIGHT
        };
        SizeF {
            width: total.width,
            height: (total.height - chrome).max(1.0),
        }
    }

    fn viewer_origin(&self, _window: &Window) -> PointF {
        PointF {
            x: 0.0,
            y: if self.borderless {
                0.0
            } else {
                TITLEBAR_HEIGHT
            },
        }
    }

    fn zoom_at_point(&mut self, factor: f32, cursor: Point<Pixels>, window: &Window) -> bool {
        self.cancel_zoom_animation();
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
            self.fit_allow_upscale(),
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

    fn zoom_at_center(&mut self, factor: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.borderless {
            if self.zoom_sticker_at(factor, None, window, cx) {
                cx.notify();
            }
            return;
        }
        let viewport = self.viewer_size(window);
        let origin = self.viewer_origin(window);
        let center = point(
            px(origin.x + viewport.width / 2.0),
            px(origin.y + viewport.height / 2.0),
        );
        if self.zoom_at_point(factor, center, window) {
            self.mark_interaction(cx);
            self.show_zoom_osd(window, cx);
            cx.notify();
        }
    }

    fn set_zoom_scale(&mut self, target: f32, window: &Window, cx: &mut Context<Self>) {
        self.cancel_zoom_animation();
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
            self.fit_allow_upscale(),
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
            self.fit_allow_upscale(),
            PointF::default(),
            factor,
        );
        self.zoom = next.zoom;
        self.pan = next.pan;
        self.mark_interaction(cx);
        self.show_zoom_osd(window, cx);
        cx.notify();
    }

    fn zoom_in_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(ZOOM_KEY_FACTOR, window, cx);
    }

    fn zoom_out_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(1.0 / ZOOM_KEY_FACTOR, window, cx);
    }

    fn current_zoom_percent(&self, window: &Window) -> String {
        let Some(image_size) = self.image_size() else {
            return "100".into();
        };
        let viewer = self.viewer_size(window);
        let scale = view::effective_scale(
            self.view_state(),
            viewer,
            image_size,
            window.scale_factor(),
            self.fit_allow_upscale(),
        );
        format!("{}", (scale * 100.0).round().max(1.0) as i32)
    }

    fn open_zoom_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.borderless || self.displayed.is_none() {
            return;
        }
        self.menu_open = false;
        self.context_menu = None;
        self.context_edit_submenu = false;
        self.zoom_menu_open = true;
        self.zoom_input_error = false;
        let percent = self.current_zoom_percent(window);
        let input = cx.new(|cx| text_input::TextInput::new(cx, percent));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.zoom_input = Some(input);
        cx.notify();
    }

    fn close_zoom_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_menu_open = false;
        self.zoom_input = None;
        self.zoom_input_error = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn dismiss_zoom_menu(&mut self, cx: &mut Context<Self>) {
        let had_input = self.zoom_input.take().is_some();
        self.zoom_menu_open = false;
        self.zoom_input_error = false;
        if had_input {
            let handle = self.window_handle;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |this, window, cx| {
                    if !this.modal_open() && !this.settings_open && !this.borderless {
                        window.focus(&this.focus_handle, cx);
                    }
                });
            });
        }
    }

    fn apply_zoom_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.zoom_input.as_ref() else {
            return;
        };
        let text = {
            let input = input.read(cx);
            if input.is_composing() {
                return;
            }
            input.text().trim().to_string()
        };
        let cleaned = text.trim_end_matches('%').trim();
        match cleaned.parse::<f32>() {
            Ok(percent) if percent.is_finite() && percent > 0.0 => {
                let scale = (percent / 100.0).clamp(view::MIN_SCALE, view::MAX_SCALE);
                self.close_zoom_menu(window, cx);
                self.animate_zoom_to(ZoomMode::Fixed(scale), window, cx);
            }
            _ => {
                self.zoom_input_error = true;
                cx.notify();
            }
        }
    }

    fn show_zoom_osd(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.borderless
            || !self.settings.zoom_osd
            || self.settings_open
            || self.displayed.is_none()
        {
            return;
        }
        let percent = format!("{}%", self.current_zoom_percent(window));
        self.show_zoom_osd_text(percent, cx);
    }

    fn show_zoom_osd_text(&mut self, text: String, cx: &mut Context<Self>) {
        if self.borderless || !self.settings.zoom_osd || self.settings_open {
            return;
        }
        self.zoom_osd_generation += 1;
        let generation = self.zoom_osd_generation;
        self.zoom_osd = Some(text);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(950))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.zoom_osd_generation == generation && this.zoom_osd.is_some() {
                    this.zoom_osd = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_zoom_animation(&mut self) {
        if self.zoom_animation.take().is_some() {
            self.zoom_animation_generation += 1;
        }
    }

    fn animate_zoom_to(&mut self, target: ZoomMode, window: &Window, cx: &mut Context<Self>) {
        self.cancel_zoom_animation();
        let Some(image_size) = self.image_size() else {
            return;
        };
        let viewport = self.viewer_size(window);
        let pixel_scale = window.scale_factor();
        let allow_upscale = self.fit_allow_upscale();
        let current_state = self.view_state();
        let target_state = match target {
            ZoomMode::Fit => ViewState {
                zoom: ZoomMode::Fit,
                pan: PointF::default(),
            },
            ZoomMode::Fixed(scale) => {
                let current = view::effective_scale(
                    current_state,
                    viewport,
                    image_size,
                    pixel_scale,
                    allow_upscale,
                );
                if current <= 0.0 {
                    return;
                }
                view::zoom_at(
                    current_state,
                    viewport,
                    image_size,
                    pixel_scale,
                    allow_upscale,
                    PointF::default(),
                    scale / current,
                )
            }
        };
        self.drag = None;
        let from = view::resolve(current_state, viewport, image_size, pixel_scale, allow_upscale);
        let to = view::resolve(
            target_state,
            viewport,
            image_size,
            pixel_scale,
            allow_upscale,
        );
        let settled = (from.scale - to.scale).abs() <= f32::EPSILON
            && (from.pan.x - to.pan.x).abs() <= 0.01
            && (from.pan.y - to.pan.y).abs() <= 0.01;
        if self.borderless || settled || cx.reduce_motion() {
            self.zoom = target_state.zoom;
            self.pan = target_state.pan;
            self.show_zoom_osd_text(
                format!("{}%", (to.scale * 100.0).round().max(1.0) as i32),
                cx,
            );
            cx.notify();
            return;
        }
        self.zoom_animation_generation += 1;
        let generation = self.zoom_animation_generation;
        self.zoom_animation = Some(ZoomAnimation {
            from_scale: from.scale,
            to_scale: to.scale,
            from_pan: from.pan,
            to_pan: to.pan,
            target_zoom: target_state.zoom,
            start: Instant::now(),
            duration: Duration::from_millis(180),
            generation,
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| this.step_zoom_animation(generation, cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn step_zoom_animation(&mut self, generation: u64, cx: &mut Context<Self>) -> bool {
        let Some(anim) = self.zoom_animation.as_ref() else {
            return false;
        };
        if anim.generation != generation {
            return false;
        }
        let duration = anim.duration.as_secs_f32().max(f32::EPSILON);
        let progress = (anim.start.elapsed().as_secs_f32() / duration).clamp(0.0, 1.0);
        if progress >= 1.0 {
            let target_zoom = anim.target_zoom;
            let to_pan = anim.to_pan;
            let to_scale = anim.to_scale;
            self.zoom_animation = None;
            self.zoom = target_zoom;
            self.pan = to_pan;
            self.mark_interaction(cx);
            self.show_zoom_osd_text(
                format!("{}%", (to_scale * 100.0).round().max(1.0) as i32),
                cx,
            );
            cx.notify();
            return false;
        }
        let eased = 1.0 - (1.0 - progress).powi(3);
        let scale = anim.from_scale + (anim.to_scale - anim.from_scale) * eased;
        let pan = PointF {
            x: anim.from_pan.x + (anim.to_pan.x - anim.from_pan.x) * eased,
            y: anim.from_pan.y + (anim.to_pan.y - anim.from_pan.y) * eased,
        };
        self.zoom = ZoomMode::Fixed(scale);
        self.pan = pan;
        self.mark_interaction(cx);
        cx.notify();
        true
    }

    fn mark_interaction(&mut self, cx: &mut Context<Self>) {
        if self.borderless || self.settings.interaction_quality == InteractionQuality::High {
            return;
        }
        self.interaction_until = Some(Instant::now() + Duration::from_millis(140));
        if self.interaction_timer_running {
            return;
        }
        self.interaction_timer_running = true;
        self.interaction_generation += 1;
        let generation = self.interaction_generation;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.interaction_generation != generation {
                            this.interaction_timer_running = false;
                            return false;
                        }
                        if let Some(until) = this.interaction_until
                            && Instant::now() < until
                        {
                            return true;
                        }
                        this.interaction_until = None;
                        this.interaction_timer_running = false;
                        if this.settings.interaction_quality == InteractionQuality::Auto {
                            cx.notify();
                        }
                        false
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn fit_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.animate_zoom_to(ZoomMode::Fit, window, cx);
        }
    }

    fn actual_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.animate_zoom_to(ZoomMode::Fixed(1.0), window, cx);
        }
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && (!self.modal_open() || self.editor.is_some()) {
            self.zoom_in_step(window, cx);
        }
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && (!self.modal_open() || self.editor.is_some()) {
            self.zoom_out_step(window, cx);
        }
    }

    fn on_zoom_fit(&mut self, _: &ZoomFit, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || (self.modal_open() && self.editor.is_none()) {
            return;
        }
        if self.borderless {
            if self.set_sticker_zoom(ZoomMode::Fit, window, cx) {
                cx.notify();
            }
        } else {
            self.fit_view(window, cx);
        }
    }

    fn on_zoom_actual(&mut self, _: &ZoomActual, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || (self.modal_open() && self.editor.is_none()) {
            return;
        }
        if self.borderless {
            if self.set_sticker_zoom(ZoomMode::Fixed(1.0), window, cx) {
                cx.notify();
            }
        } else {
            self.actual_view(window, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_open || self.zoom_menu_open || self.context_menu.is_some() {
            self.menu_open = false;
            self.dismiss_zoom_menu(cx);
            self.close_context_menu(cx);
            cx.notify();
            return;
        }
        if self.displayed.is_none() || event.button != MouseButton::Left {
            return;
        }
        if let Some(tool) = self.editor.as_ref().map(|editor| editor.tool())
            && tool != editor::EditTool::None
        {
            if tool == editor::EditTool::Text {
                window.prevent_default();
            }
            self.cancel_zoom_animation();
            self.drag = None;
            self.begin_editor_pointer(event, window, cx);
            return;
        }
        if self.borderless {
            if event.click_count >= 2 {
                let target = match self.zoom {
                    ZoomMode::Fit => ZoomMode::Fixed(1.0),
                    ZoomMode::Fixed(_) => ZoomMode::Fit,
                };
                if self.set_sticker_zoom(target, window, cx) {
                    cx.notify();
                }
                return;
            }
            if event.modifiers.alt {
                begin_window_move(window);
                return;
            }
            self.sticker_drag = Some(event.position);
            return;
        }
        if event.click_count >= 2 {
            let target = match self.zoom {
                ZoomMode::Fit => ZoomMode::Fixed(1.0),
                ZoomMode::Fixed(_) => ZoomMode::Fit,
            };
            self.animate_zoom_to(target, window, cx);
            return;
        }
        self.cancel_zoom_animation();
        let Some(image_size) = self.image_size() else {
            return;
        };
        let start_pan = view::resolve(
            self.view_state(),
            self.viewer_size(window),
            image_size,
            window.scale_factor(),
            self.fit_allow_upscale(),
        )
        .pan;
        self.drag = Some(DragState {
            start_pointer: event.position,
            start_pan,
        });
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag_editor(event, window, cx) {
            return;
        }
        if self.borderless {
            let Some(start) = self.sticker_drag else {
                return;
            };
            if event.pressed_button != Some(MouseButton::Left) {
                self.sticker_drag = None;
                return;
            }
            let dx = f32::from(event.position.x) - f32::from(start.x);
            let dy = f32::from(event.position.y) - f32::from(start.y);
            if dx * dx + dy * dy > 9.0 {
                self.sticker_drag = None;
                begin_window_move(window);
            }
            return;
        }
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
            self.fit_allow_upscale(),
        );
        let pan = view::clamp_pan(candidate, scale, viewport, image_size, pixel_scale);
        if pan != self.pan {
            self.pan = pan;
            self.mark_interaction(cx);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let dragged = self.drag.take().is_some();
        let sticker = self.sticker_drag.take().is_some();
        self.finish_editor_drag(cx);
        if dragged || sticker {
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
        let changed = if self.borderless {
            self.zoom_sticker_at(factor, Some(event.position), window, cx)
        } else {
            self.zoom_at_point(factor, event.position, window)
        };
        if changed {
            self.mark_interaction(cx);
            self.show_zoom_osd(window, cx);
            cx.notify();
        }
    }

    fn on_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let factor = (1.0 + event.delta).clamp(0.1, 10.0);
        let changed = if self.borderless {
            self.zoom_sticker_at(factor, Some(event.position), window, cx)
        } else {
            self.zoom_at_point(factor, event.position, window)
        };
        if changed {
            self.mark_interaction(cx);
            self.show_zoom_osd(window, cx);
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
        if self.drag_editor(event, window, cx) {
            return;
        }
        if self.editor.is_some() {
            return;
        }
        if self.drag_save_dialog_quality(event, cx) {
            return;
        }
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
        if self.borderless {
            if self.filmstrip_visible {
                self.filmstrip_visible = false;
            }
            let viewport = window.viewport_size();
            let width = f32::from(viewport.width);
            let height = f32::from(viewport.height);
            let x = f32::from(event.position.x);
            let y = f32::from(event.position.y);
            let in_vertical_range =
                y >= BORDERLESS_NAV_TOP_GUARD && y <= height - BORDERLESS_NAV_BOTTOM_GUARD;
            let side = if in_vertical_range && x <= BORDERLESS_NAV_HOT_ZONE {
                Some(BorderlessSide::Prev)
            } else if in_vertical_range && x >= width - BORDERLESS_NAV_HOT_ZONE {
                Some(BorderlessSide::Next)
            } else {
                None
            };
            let top = y <= BORDERLESS_TOP_HOT_ZONE;
            if side != self.borderless_hover_side || top != self.borderless_hover_top {
                self.borderless_hover_side = side;
                self.borderless_hover_top = top;
                cx.notify();
            }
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

    fn on_root_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slider_drag = false;
        self.end_save_dialog_quality_drag();
        self.finish_editor_drag(cx);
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
            div().flex().items_center().child(icon_button(
                "title-back",
                ICON_CHEVRON_LEFT,
                cx.listener(|this, _: &ClickEvent, window, cx| this.close_settings(window, cx)),
            ))
        } else if let Some(editor) = self.editor.as_ref() {
            div().flex().items_center().h_full().pl(px(6.)).child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(palette().text_secondary))
                    .child(format!("编辑中 · {}", editor.active_tool_label())),
            )
        } else {
            div().flex().items_center().child(icon_button(
                "title-menu",
                ICON_MORE,
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.menu_open = !this.menu_open;
                    this.dismiss_zoom_menu(cx);
                    this.context_menu = None;
                    this.context_edit_submenu = false;
                    cx.notify();
                }),
            ))
        };

        let mut right = div().flex().items_center().h_full();
        right = right
            .child(window_control_button(
                "win-min",
                ICON_MINIMIZE,
                WindowControlArea::Min,
                false,
                cx.listener(|_, _: &ClickEvent, window, _cx| window.minimize_window()),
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
                cx.listener(|_, _: &ClickEvent, window, _cx| {
                    if window.is_fullscreen() {
                        window.toggle_fullscreen();
                    } else {
                        window.zoom_window();
                    }
                }),
            ))
            .child(window_control_button(
                "win-close",
                ICON_CLOSE,
                WindowControlArea::Close,
                true,
                cx.listener(|_, _: &ClickEvent, window, _cx| close_window(window)),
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
            .occlude()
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

        if !self.borderless && self.editor.is_some() && self.displayed.is_some() {
            return self.render_editor_viewer(window, cx);
        }

        if !self.borderless
            && let Some(preview) = self.preview.as_ref()
            && self.target.as_deref() == Some(preview.path.as_path())
        {
            let image = preview.image.clone();
            let image_size = SizeF {
                width: preview.width as f32,
                height: preview.height as f32,
            };
            let original_is_small = preview.width < thumbs::THUMB_MAX_WIDTH
                && preview.height < thumbs::THUMB_MAX_HEIGHT;
            let allow_upscale = if original_is_small {
                self.fit_allow_upscale()
            } else {
                true
            };
            return div()
                .id("lumen-viewer")
                .size_full()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Right, cx.listener(Self::on_viewer_right_click))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let pixel_scale = window.scale_factor();
                            let viewport = SizeF {
                                width: f32::from(bounds.size.width),
                                height: f32::from(bounds.size.height),
                            };
                            let scale =
                                view::fit_scale(viewport, image_size, pixel_scale, allow_upscale);
                            let width = image_size.width * scale / pixel_scale;
                            let height = image_size.height * scale / pixel_scale;
                            let origin_x = f32::from(bounds.origin.x)
                                + f32::from(bounds.size.width) / 2.0
                                - width / 2.0;
                            let origin_y = f32::from(bounds.origin.y)
                                + f32::from(bounds.size.height) / 2.0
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
                .into_any_element();
        }

        if let Some(displayed) = &self.displayed {
            let allow_upscale = self.fit_allow_upscale();
            let image_size = SizeF {
                width: displayed.width as f32,
                height: displayed.height as f32,
            };
            let state = self.view_state();
            let viewer = self.viewer_size(window);
            let resolved = view::resolve(state, viewer, image_size, pixel_scale, allow_upscale);
            let logical_width = image_size.width * resolved.scale / pixel_scale;
            let logical_height = image_size.height * resolved.scale / pixel_scale;
            let pannable =
                logical_width > viewer.width + 0.5 || logical_height > viewer.height + 0.5;
            let cursor = if self.borderless {
                if self.sticker_drag.is_some() {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                }
            } else if self.drag.is_some() {
                CursorStyle::ClosedHand
            } else if pannable {
                CursorStyle::OpenHand
            } else {
                CursorStyle::Arrow
            };
            let full_image = displayed.image.clone();
            let frame_count = full_image.frame_count();
            let mut tiled = false;
            let interaction_quality = self.settings.interaction_quality;
            let fast_interaction = !self.borderless
                && (self.drag.is_some()
                    || self
                        .interaction_until
                        .is_some_and(|until| Instant::now() < until));
            let (render_image, frame_index) = if frame_count > 1 {
                (full_image.clone(), self.anim_frame % frame_count)
            } else if let Some(preview) = &displayed.preview {
                let preview_size = preview.size(0);
                let use_preview = view::preview_sufficient(
                    displayed.width as f32 * resolved.scale,
                    displayed.height as f32 * resolved.scale,
                    preview_size.width.0.max(0) as u32,
                    preview_size.height.0.max(0) as u32,
                ) || match interaction_quality {
                    InteractionQuality::High => false,
                    InteractionQuality::Auto => fast_interaction,
                    InteractionQuality::Smooth => !self.borderless,
                };
                if use_preview {
                    (preview.clone(), 0)
                } else {
                    let scale = resolved.scale.max(f32::EPSILON);
                    let visible_source_width = (viewer.width * pixel_scale / scale)
                        .min(displayed.width as f32)
                        .max(1.0);
                    let visible_source_height = (viewer.height * pixel_scale / scale)
                        .min(displayed.height as f32)
                        .max(1.0);
                    let tiles_x = (visible_source_width / TILE_SIZE as f32).ceil() as u32;
                    let tiles_y = (visible_source_height / TILE_SIZE as f32).ceil() as u32;
                    tiled = !self.borderless
                        && tiles_x.saturating_mul(tiles_y) <= MAX_TILED_VISIBLE;
                    (full_image.clone(), 0)
                }
            } else {
                (full_image.clone(), 0)
            };
            let canvas_element = if tiled {
                let source_width = displayed.width;
                let source_height = displayed.height;
                let tile_cache = self.tile_cache.clone();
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
                        if width <= 0.0 || height <= 0.0 {
                            return;
                        }
                        let left = f32::from(bounds.origin.x)
                            + f32::from(bounds.size.width) / 2.0
                            + resolved.pan.x
                            - width / 2.0;
                        let top = f32::from(bounds.origin.y)
                            + f32::from(bounds.size.height) / 2.0
                            + resolved.pan.y
                            - height / 2.0;
                        let right = left + width;
                        let bottom = top + height;
                        let canvas_left = f32::from(bounds.origin.x);
                        let canvas_top = f32::from(bounds.origin.y);
                        let canvas_right = canvas_left + f32::from(bounds.size.width);
                        let canvas_bottom = canvas_top + f32::from(bounds.size.height);
                        let visible_left = left.max(canvas_left);
                        let visible_top = top.max(canvas_top);
                        let visible_right = right.min(canvas_right);
                        let visible_bottom = bottom.min(canvas_bottom);
                        if visible_right <= visible_left || visible_bottom <= visible_top {
                            return;
                        }
                        let image_width = source_width as f32;
                        let image_height = source_height as f32;
                        let src_x0 = (((visible_left - left) / width) * image_width)
                            .floor()
                            .clamp(0.0, image_width) as u32;
                        let src_x1 = (((visible_right - left) / width) * image_width)
                            .ceil()
                            .clamp(0.0, image_width) as u32;
                        let src_y0 = (((visible_top - top) / height) * image_height)
                            .floor()
                            .clamp(0.0, image_height) as u32;
                        let src_y1 = (((visible_bottom - top) / height) * image_height)
                            .ceil()
                            .clamp(0.0, image_height) as u32;
                        if src_x1 <= src_x0 || src_y1 <= src_y0 {
                            return;
                        }
                        let tile_x0 = src_x0 / TILE_SIZE;
                        let tile_x1 = (src_x1 - 1) / TILE_SIZE;
                        let tile_y0 = src_y0 / TILE_SIZE;
                        let tile_y1 = (src_y1 - 1) / TILE_SIZE;
                        for tile_y in tile_y0..=tile_y1 {
                            for tile_x in tile_x0..=tile_x1 {
                                let Some(tile) = cached_tile(
                                    &tile_cache,
                                    &full_image,
                                    source_width,
                                    source_height,
                                    tile_x,
                                    tile_y,
                                    window,
                                ) else {
                                    continue;
                                };
                                let tile_px_x = tile_x * TILE_SIZE;
                                let tile_px_y = tile_y * TILE_SIZE;
                                let tile_width = (source_width - tile_px_x).min(TILE_SIZE);
                                let tile_height = (source_height - tile_px_y).min(TILE_SIZE);
                                let tile_left =
                                    left + (tile_px_x as f32 / image_width) * width;
                                let tile_right = left
                                    + ((tile_px_x + tile_width) as f32 / image_width) * width;
                                let tile_top = top + (tile_px_y as f32 / image_height) * height;
                                let tile_bottom = top
                                    + ((tile_px_y + tile_height) as f32 / image_height) * height;
                                let tile_bounds = Bounds {
                                    origin: point(px(tile_left), px(tile_top)),
                                    size: size(
                                        px(tile_right - tile_left),
                                        px(tile_bottom - tile_top),
                                    ),
                                };
                                let _ = window.paint_image(
                                    tile_bounds,
                                    tile_bounds,
                                    Corners::default(),
                                    tile,
                                    0,
                                    false,
                                );
                            }
                        }
                    },
                )
                .size_full()
                .into_any_element()
            } else {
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
                            render_image,
                            frame_index,
                            false,
                        );
                    },
                )
                .size_full()
                .into_any_element()
            };
            div()
                .id("lumen-viewer")
                .size_full()
                .overflow_hidden()
                .cursor(cursor)
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::on_viewer_right_click))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_scroll(cx.listener(Self::on_scroll))
                .on_pinch(cx.listener(Self::on_pinch))
                .child(canvas_element)
                .into_any_element()
        } else {
            let content: AnyElement = if let Some(notice) = &self.notice {
                empty_state(
                    notice.message.clone(),
                    Some("把图片或 SVG 拖到这里 · 或按 Ctrl+O 打开文件"),
                    None,
                    if notice.error {
                        palette().danger
                    } else {
                        palette().text
                    },
                )
                .into_any_element()
            } else if let Some(target) = &self.target {
                empty_state(
                    format!("正在打开 {}", display_name(target)),
                    None,
                    None,
                    palette().text,
                )
                .into_any_element()
            } else {
                empty_state(
                    "拖入图片或文件夹".into(),
                    Some("或按 Ctrl+O 打开文件、Ctrl+Shift+O 打开文件夹"),
                    None,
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
        let editing = self.editor.is_some();
        let dims = self
            .editor
            .as_ref()
            .map(|editor| editor.dimensions())
            .or_else(|| {
                self.displayed
                    .as_ref()
                    .map(|displayed| (displayed.width, displayed.height))
            });
        let scale = self
            .displayed
            .as_ref()
            .map(|displayed| {
                let (width, height) = dims.unwrap_or((displayed.width, displayed.height));
                view::effective_scale(
                    self.view_state(),
                    viewer,
                    SizeF {
                        width: width as f32,
                        height: height as f32,
                    },
                    pixel_scale,
                    self.fit_allow_upscale(),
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
                .child(
                    svg()
                        .path(ICON_IMAGE)
                        .size(px(14.))
                        .text_color(rgb(palette().text_muted)),
                )
                .child(div().flex_none().child(displayed.format_label.clone()));
            if let Some((width, height)) = dims {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format!("{} × {}", width, height)),
                );
            }
            if displayed.edited {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().accent))
                        .child("已编辑（未保存）"),
                );
            } else {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format_bytes(displayed.file_size)),
                );
            }
            if !editing
                && let Some((source_width, source_height)) = displayed.downsampled_from
            {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format!("已降采样 {source_width}×{source_height}")),
                );
            }
        }

        let center: AnyElement = if let Some(editor) = self.editor.as_ref() {
            let (text, color) = match editor.error_text() {
                Some(error) => (error.to_string(), palette().danger),
                None => (editor.hint().to_string(), palette().text_secondary),
            };
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .px(px(140.))
                .child(
                    div()
                        .max_w(px(560.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(rgb(color))
                        .child(text),
                )
                .into_any_element()
        } else if self.entries.is_empty() {
            div().into_any_element()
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
                .into_any_element()
        };

        let right = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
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
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        if this.zoom_menu_open {
                            this.close_zoom_menu(window, cx);
                        } else {
                            this.open_zoom_menu(window, cx);
                        }
                    }))
                    .child(percent)
                    .child(
                        svg()
                            .path(ICON_CHEVRON_DOWN)
                            .size(px(12.))
                            .text_color(rgb(palette().text_muted)),
                    ),
            )
            .child(
                div()
                    .id("bb-fit")
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .occlude()
                    .text_size(px(12.))
                    .text_color(rgb(if matches!(self.zoom, ZoomMode::Fit) {
                        palette().accent
                    } else {
                        palette().text_secondary
                    }))
                    .hover(|style| style.bg(rgb(palette().surface_hover)))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.fit_view(window, cx)
                    }))
                    .child("适应"),
            )
            .child(self.render_zoom_slider(scale, cx))
            .child(icon_button(
                "bb-fullscreen",
                ICON_FULLSCREEN,
                cx.listener(|this, _: &ClickEvent, window, _cx| {
                    if !this.borderless && !this.borderless_pending && !this.modal_open() {
                        window.toggle_fullscreen();
                    }
                }),
            ));

        div()
            .id("lumen-bottombar")
            .relative()
            .h(px(BOTTOM_BAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(rgb(palette().surface))
            .border_t_1()
            .border_color(rgb(palette().border))
            .occlude()
            .flex()
            .items_center()
            .justify_between()
            .pl(px(14.))
            .pr(px(8.))
            .child(left)
            .child(center)
            .child(right)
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

    fn render_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let backdrop = div()
            .id("lumen-menu-backdrop")
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| this.close_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| this.close_menu(cx)),
            );
        let menu = div()
            .id("lumen-menu")
            .absolute()
            .top(px(TITLEBAR_HEIGHT + 4.))
            .left(px(8.))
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
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_menu(cx);
                    this.open_settings(window, cx);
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
            ));
        div()
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .child(backdrop)
            .child(menu)
            .into_any_element()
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
            .w(px(160.))
            .py(px(4.))
            .flex()
            .flex_col()
            .rounded(px(6.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_lg()
            .occlude();
        if let Some(input) = self.zoom_input.clone() {
            let invalid = self.zoom_input_error;
            menu = menu
                .child(
                    div()
                        .mx(px(6.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .h(px(28.))
                                        .px(px(7.))
                                        .rounded(px(4.))
                                        .bg(rgb(palette().control_bg))
                                        .border_1()
                                        .border_color(rgb(if invalid {
                                            palette().danger
                                        } else {
                                            palette().border_strong
                                        }))
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.5))
                                        .line_height(px(18.))
                                        .text_color(rgb(palette().text))
                                        .child(input),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(12.))
                                        .text_color(rgb(palette().text_secondary))
                                        .child("%"),
                                ),
                        )
                        .when(invalid, |element| {
                            element.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette().danger))
                                    .child("请输入 1–6400 的数值"),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette().text_muted))
                                .child("输入百分比后回车"),
                        ),
                )
                .child(horizontal_divider());
        }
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
                        this.close_zoom_menu(window, cx);
                        match target {
                            None => this.fit_view(window, cx),
                            Some(scale) => this.animate_zoom_to(ZoomMode::Fixed(scale), window, cx),
                        }
                    }))
                    .child(label),
            );
        }
        menu
    }

    fn render_context_menu(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(position) = self.context_menu else {
            return div().into_any_element();
        };
        let viewport = window.viewport_size();
        let backdrop = div()
            .id("context-menu-backdrop")
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| this.close_context_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(Self::on_context_backdrop_right),
            );
        let mut overlay = div()
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .child(backdrop);
        if self.editor.is_some() {
            overlay = overlay.child(editor::render_edit_menu(self, window, cx));
            return overlay.into_any_element();
        }
        let max_x = (f32::from(viewport.width) - CONTEXT_MENU_WIDTH - 4.0).max(4.0);
        let max_y = (f32::from(viewport.height) - CONTEXT_MENU_HEIGHT - 4.0).max(4.0);
        let x = f32::from(position.x).clamp(4.0, max_x);
        let y = f32::from(position.y).clamp(4.0, max_y);
        let submenu_open = self.context_edit_submenu;
        let edit_item = div()
            .id("ctx-edit")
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
            .when(submenu_open, |element| {
                element.bg(rgb(palette().surface_active))
            })
            .hover(|style| style.bg(rgb(palette().surface_hover)))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _window, cx| {
                if !this.context_edit_submenu {
                    this.context_edit_submenu = true;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.context_edit_submenu = true;
                cx.notify();
            }))
            .child(
                svg()
                    .path(ICON_CROP)
                    .size(px(14.))
                    .text_color(rgb(palette().text_muted)),
            )
            .child(div().flex_1().child("编辑"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child("Ctrl+E"),
            )
            .child(
                svg()
                    .path(ICON_CHEVRON_RIGHT)
                    .size(px(12.))
                    .text_color(rgb(palette().text_muted)),
            );
        let menu = div()
            .id("lumen-context-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(CONTEXT_MENU_WIDTH))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .child(
                menu_item(
                    "ctx-copy-image",
                    ICON_COPY,
                    "复制图片",
                    "Ctrl+C",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.copy_current_image(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-copy-path",
                    ICON_LINK,
                    "复制路径",
                    "",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.copy_current_path(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-save-as",
                    ICON_FILE,
                    "另存为…",
                    "Ctrl+Shift+S",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.open_save_dialog(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(edit_item)
            .child(horizontal_divider())
            .child(
                menu_item(
                    "ctx-reveal",
                    ICON_FOLDER,
                    "在资源管理器中显示",
                    "",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.reveal_current_in_explorer(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-wallpaper",
                    ICON_IMAGE,
                    "设为桌面壁纸",
                    "",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.set_current_wallpaper(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-borderless",
                    ICON_MAXIMIZE,
                    "无边框模式",
                    "F10",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.toggle_borderless(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(horizontal_divider())
            .child(
                menu_item(
                    "ctx-rename",
                    ICON_PENCIL,
                    "重命名",
                    "F2",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.open_rename_dialog(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-delete",
                    ICON_TRASH,
                    "删除到回收站",
                    "Delete",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.delete_current_image(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            );
        overlay = overlay.child(menu);
        if submenu_open {
            let sub_width = editor::TOOL_SUBMENU_WIDTH;
            let sub_height = editor::TOOL_SUBMENU_HEIGHT;
            let right_edge = x + CONTEXT_MENU_WIDTH - 2.0;
            let sub_x = if right_edge + sub_width <= f32::from(viewport.width) - 4.0 {
                right_edge
            } else {
                (x - sub_width + 2.0).max(4.0)
            };
            let row_top = y + 4.0 + 3.0 * 30.0;
            let sub_y = (row_top - 4.0)
                .clamp(4.0, (f32::from(viewport.height) - sub_height - 4.0).max(4.0));
            overlay = overlay.child(editor::render_tool_submenu(sub_x, sub_y, cx));
        }
        overlay.into_any_element()
    }
}

impl Render for LumenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = if self.settings_open {
            Some(palette().surface)
        } else if self.borderless {
            None
        } else {
            Some(canvas_color(self.settings.canvas))
        };
        let mut root = div()
            .id("lumen-root")
            .relative()
            .size_full()
            .text_color(rgb(palette().text))
            .font_family(self.settings.ui_font.clone())
            .track_focus(&self.focus_handle)
            .on_drop(cx.listener(Self::on_drop_paths))
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_toggle_fullscreen))
            .on_action(cx.listener(Self::on_toggle_borderless))
            .on_action(cx.listener(Self::on_prev_image))
            .on_action(cx.listener(Self::on_next_image))
            .on_action(cx.listener(Self::on_first_image))
            .on_action(cx.listener(Self::on_last_image))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_fit))
            .on_action(cx.listener(Self::on_zoom_actual))
            .on_action(cx.listener(Self::on_copy_image))
            .on_action(cx.listener(Self::on_save_image_as))
            .on_action(cx.listener(Self::on_delete_image))
            .on_action(cx.listener(Self::on_rename_image))
            .on_action(cx.listener(Self::on_edit_image))
            .on_action(cx.listener(Self::on_confirm_rename))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .flex()
            .flex_col();
        root = match background {
            Some(background) => root.bg(rgb(background)),
            None => root.bg(transparent_black()),
        };
        if !self.borderless {
            let titlebar = self.render_titlebar(window, cx);
            root = root.child(titlebar);
        }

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
            if !self.borderless
                && self.editor.is_none()
                && self.entries.len() > 1
                && self.filmstrip_visible
            {
                viewer_area = viewer_area.child(self.render_filmstrip(cx));
            }
            root = root.child(viewer_area);
            if self.editor.is_some() {
                root = root.child(editor::render_toolbar(self, cx));
                root = root.child(editor::render_text_overlay(self, cx));
            }
            if self.borderless {
                if self.displayed.is_some()
                    && window.is_window_hovered()
                    && self.borderless_hover_top
                {
                    let name = self
                        .target
                        .as_ref()
                        .or_else(|| self.displayed.as_ref().map(|displayed| &displayed.path))
                        .map(|path| display_name(path))
                        .unwrap_or_else(|| "Lumen".into());
                    let zoom_text = self.displayed.as_ref().map(|displayed| {
                        let viewer = self.viewer_size(window);
                        let scale = view::effective_scale(
                            self.view_state(),
                            viewer,
                            SizeF {
                                width: displayed.width as f32,
                                height: displayed.height as f32,
                            },
                            window.scale_factor(),
                            self.fit_allow_upscale(),
                        );
                        format!("{}%", (scale * 100.0).round() as i32)
                    });
                    let mut label = div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(1.))
                        .min_w(px(0.))
                        .max_w(px(444.))
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(4.))
                        .bg(rgb(0x101010).opacity(0.72))
                        .border_1()
                        .border_color(rgb(0xFFFFFF).opacity(0.1))
                        .child(
                            div()
                                .max_w(px(420.))
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(palette().text))
                                .child(name),
                        );
                    if let Some(zoom_text) = zoom_text {
                        label = label.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(palette().text))
                                .child(zoom_text),
                        );
                    }
                    let control_bg = rgb(0x000000).opacity(0.45);
                    let control_hover = rgb(0x000000).opacity(0.7);
                    root = root.child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .left_0()
                            .right_0()
                            .pl(px(92.))
                            .pr(px(112.))
                            .flex()
                            .justify_center()
                            .child(label),
                    );
                    root = root.child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .right(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("borderless-pin")
                                    .size(px(30.))
                                    .rounded(px(4.))
                                    .bg(control_bg)
                                    .hover(|style| style.bg(control_hover))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .occlude()
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.toggle_borderless_pin(window, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path(ICON_PIN)
                                            .size(px(14.))
                                            .text_color(rgb(if self.borderless_pinned {
                                                palette().accent
                                            } else {
                                                palette().text_secondary
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .id("borderless-minimize")
                                    .size(px(30.))
                                    .rounded(px(4.))
                                    .bg(control_bg)
                                    .hover(|style| style.bg(control_hover))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .occlude()
                                    .on_click(cx.listener(|_, _: &ClickEvent, window, _cx| {
                                        window.minimize_window();
                                    }))
                                    .child(
                                        svg()
                                            .path(ICON_MINIMIZE)
                                            .size(px(14.))
                                            .text_color(rgb(palette().text)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("borderless-exit")
                                    .size(px(30.))
                                    .rounded(px(4.))
                                    .bg(control_bg)
                                    .hover(|style| style.bg(control_hover))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .occlude()
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        if this.settings.borderless_mode {
                                            close_window(window);
                                        } else {
                                            this.exit_borderless_by_user(window, cx);
                                        }
                                    }))
                                    .child(
                                        svg()
                                            .path(ICON_CLOSE)
                                            .size(px(14.))
                                            .text_color(rgb(palette().text)),
                                    ),
                            ),
                    );
                }
                if self.displayed.is_some() && window.is_window_hovered() {
                    let has_multiple = self.entries.len() > 1;
                    let show_prev = has_multiple
                        && self.index > 0
                        && matches!(self.borderless_hover_side, Some(BorderlessSide::Prev));
                    let show_next = has_multiple
                        && self.index + 1 < self.entries.len()
                        && matches!(self.borderless_hover_side, Some(BorderlessSide::Next));
                    if show_prev {
                        root = root.child(borderless_nav_button(
                            "borderless-prev",
                            ICON_CHEVRON_LEFT,
                            -1,
                            true,
                            cx,
                        ));
                    }
                    if show_next {
                        root = root.child(borderless_nav_button(
                            "borderless-next",
                            ICON_CHEVRON_RIGHT,
                            1,
                            false,
                            cx,
                        ));
                    }
                }
            } else {
                let bottom_bar = self.render_bottom_bar(window, cx);
                root = root.child(bottom_bar);
                if self.menu_open && self.editor.is_none() {
                    root = root.child(self.render_menu(cx));
                }
                if self.zoom_menu_open && self.displayed.is_some() {
                    root = root.child(self.render_zoom_menu(cx));
                }
                if self.context_menu.is_some() {
                    root = root.child(self.render_context_menu(window, cx));
                }
                if let Some(text) = &self.zoom_osd {
                    let bottom = BOTTOM_BAR_HEIGHT
                        + 14.0
                        + if self.filmstrip_visible && self.entries.len() > 1 {
                            FILMSTRIP_HEIGHT
                        } else {
                            0.0
                        };
                    root = root.child(render_zoom_osd(text, bottom));
                }
            }
        }

        if self.rename_dialog.is_some() {
            root = root.child(dialogs::render(self, cx));
        }
        if self.save_dialog.is_some() {
            root = root.child(save_dialog::render(self, cx));
        }
        if self.editor.as_ref().is_some_and(|editor| editor.dragging()) {
            root = root.child(editor::render_drag_layer(cx));
        }

        if let Some(notice) = &self.notice {
            let bottom = if self.settings_open || self.borderless {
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

fn clamp_window_origin(desired: f32, area_start: f32, area_extent: f32, extent: f32) -> f32 {
    if area_extent <= extent {
        area_start
    } else {
        desired.clamp(area_start, area_start + area_extent - extent)
    }
}

fn sticker_scale_limits(image: SizeF, pixel_scale: f32) -> (f32, f32) {
    let longest = image.width.max(image.height).max(1.0);
    let max_scale =
        (BORDERLESS_MAX_WINDOW_PX / longest).clamp(view::MIN_SCALE, view::MAX_SCALE);
    let min_scale = ((BORDERLESS_MIN_WINDOW_SIDE * pixel_scale) / longest)
        .clamp(view::MIN_SCALE, max_scale);
    (min_scale, max_scale)
}

fn set_sticker_topmost(window: &Window, pinned: bool) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        };
        let Some(hwnd) = window_hwnd(window) else {
            return;
        };
        let insert_after = if pinned {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, pinned);
    }
}

fn enter_sticker_chrome(window: &Window) -> Option<(isize, isize)> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Dwm::{
            DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND, DwmSetWindowAttribute,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, IsZoomed, SW_RESTORE, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
            ShowWindow, WS_CAPTION, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
            WS_SYSMENU, WS_THICKFRAME,
        };
        let hwnd = window_hwnd(window)?;
        unsafe {
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let old_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let old_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let remove = (WS_THICKFRAME.0
                | WS_MAXIMIZEBOX.0
                | WS_MINIMIZEBOX.0
                | WS_SYSMENU.0
                | WS_CAPTION.0) as isize;
            let style = (old_style & !remove) | WS_POPUP.0 as isize;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                old_ex_style | WS_EX_TOOLWINDOW.0 as isize,
            );
            let corner = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as _,
                std::mem::size_of_val(&corner) as u32,
            );
            let nonclient = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                &nonclient as *const _ as _,
                std::mem::size_of_val(&nonclient) as u32,
            );
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
            Some((old_style, old_ex_style))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

fn leave_sticker_chrome(window: &Window, saved: Option<(isize, isize)>) {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Dwm::{
            DWMNCRP_ENABLED, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DEFAULT, DwmSetWindowAttribute,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, SetWindowLongPtrW, SetWindowPos,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        let Some(hwnd) = window_hwnd(window) else {
            return;
        };
        unsafe {
            let corner = DWMWCP_DEFAULT;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as _,
                std::mem::size_of_val(&corner) as u32,
            );
            let nonclient = DWMNCRP_ENABLED;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                &nonclient as *const _ as _,
                std::mem::size_of_val(&nonclient) as u32,
            );
            if let Some((style, ex_style)) = saved {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style);
            }
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, saved);
    }
}

#[cfg(windows)]
fn window_hwnd(window: &Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(windows::Win32::Foundation::HWND(
            handle.hwnd.get() as *mut core::ffi::c_void
        )),
        _ => None,
    }
}

/// Resizes and moves the window so its client area matches `bounds` (logical
/// pixels), keeping non-client offsets and DPI in sync.
fn set_window_client_bounds(window: &mut Window, bounds: Bounds<Pixels>) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowInfo, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
            ShowWindow, WINDOWINFO,
        };
        let Some(hwnd) = window_hwnd(window) else {
            window.resize(bounds.size);
            return false;
        };
        let scale = window.scale_factor();
        if scale <= 0.0 {
            return false;
        }
        unsafe {
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let mut info = WINDOWINFO {
                cbSize: std::mem::size_of::<WINDOWINFO>() as u32,
                ..Default::default()
            };
            if GetWindowInfo(hwnd, &mut info).is_err() {
                return false;
            }
            let frame_left = info.rcClient.left - info.rcWindow.left;
            let frame_top = info.rcClient.top - info.rcWindow.top;
            let frame_right = info.rcWindow.right - info.rcClient.right;
            let frame_bottom = info.rcWindow.bottom - info.rcClient.bottom;
            let left = (f32::from(bounds.origin.x) * scale).round() as i32;
            let top = (f32::from(bounds.origin.y) * scale).round() as i32;
            let width = (f32::from(bounds.size.width) * scale).round() as i32;
            let height = (f32::from(bounds.size.height) * scale).round() as i32;
            let outer_x = left - frame_left;
            let outer_y = top - frame_top;
            let outer_w = (width + frame_left + frame_right).max(1);
            let outer_h = (height + frame_top + frame_bottom).max(1);
            // WM_SIZE/WM_MOVE callbacks cannot re-enter GPUI while the window is
            // borrowed, so callers refresh the viewport via `Window::bounds_changed`.
            SetWindowPos(
                hwnd,
                None,
                outer_x,
                outer_y,
                outer_w,
                outer_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .is_ok()
        }
    }
    #[cfg(not(windows))]
    {
        window.resize(bounds.size);
        false
    }
}

fn begin_window_move(window: &Window) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
        use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, PostMessageW, WM_NCLBUTTONDOWN};
        let Some(hwnd) = window_hwnd(window) else {
            return;
        };
        unsafe {
            let _ = ReleaseCapture();
            let _ = PostMessageW(
                Some(hwnd),
                WM_NCLBUTTONDOWN,
                WPARAM(HTCAPTION as usize),
                LPARAM(0),
            );
        }
    }
    #[cfg(not(windows))]
    {
        window.start_window_move();
    }
}

fn close_window(window: &mut Window) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        if let Some(hwnd) = window_hwnd(window) {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
    }
    window.remove_window();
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
        .child(
            svg()
                .path(icon)
                .size(px(15.))
                .text_color(rgb(palette().text_secondary)),
        )
}

fn borderless_nav_button(
    id: &'static str,
    icon: &'static str,
    delta: isize,
    left: bool,
    cx: &mut Context<LumenApp>,
) -> Div {
    let container = if left {
        div().absolute().top_0().bottom_0().left(px(10.))
    } else {
        div().absolute().top_0().bottom_0().right(px(10.))
    };
    container.flex().items_center().child(
        div()
            .id(id)
            .w(px(34.))
            .h(px(60.))
            .rounded(px(5.))
            .bg(rgb(0x000000).opacity(0.45))
            .hover(|style| style.bg(rgb(0x000000).opacity(0.7)))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .occlude()
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.step(delta, cx);
            }))
            .child(
                svg()
                    .path(icon)
                    .size(px(18.))
                    .text_color(rgb(palette().text)),
            ),
    )
}

fn window_control_button(
    id: &'static str,
    icon: &'static str,
    area: WindowControlArea,
    close: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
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
        .on_click(on_click)
        .when(close, |el| {
            el.hover(|style| style.bg(rgb(palette().close_hover)))
        })
        .when(!close, |el| {
            el.hover(|style| style.bg(rgb(palette().surface_hover)))
        })
        .child(
            svg()
                .path(icon)
                .size(px(14.))
                .text_color(rgb(palette().text)),
        )
}

fn horizontal_divider() -> Div {
    div()
        .h(px(1.))
        .mx(px(8.))
        .my(px(4.))
        .bg(rgb(palette().border))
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
        .child(
            svg()
                .path(icon)
                .size(px(14.))
                .text_color(rgb(palette().text_muted)),
        )
        .child(div().flex_1().child(label))
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child(shortcut),
        )
}

fn render_zoom_osd(text: &str, bottom: f32) -> AnyElement {
    div()
        .absolute()
        .bottom(px(bottom))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .px(px(14.))
                .h(px(32.))
                .rounded(px(4.))
                .bg(rgb(0x101010).opacity(0.82))
                .border_1()
                .border_color(rgb(0xFFFFFF).opacity(0.1))
                .flex()
                .items_center()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(palette().text))
                .child(text.to_owned()),
        )
        .into_any_element()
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
    preview: Option<Arc<RenderImage>>,
    width: u32,
    height: u32,
    downsampled_from: Option<(u32, u32)>,
    format_label: String,
    file_size: u64,
}

fn loaded_from_raster(
    raster: RasterImage,
    format_label: String,
    file_size: u64,
) -> Result<LoadedImage> {
    let downsampled_from = raster.downsampled_from;
    let width = raster.width;
    let height = raster.height;
    Ok(LoadedImage {
        image: raster_to_render_image(raster)?,
        preview: None,
        width,
        height,
        downsampled_from,
        format_label,
        file_size,
    })
}

fn loaded_from_svg(
    bytes: &[u8],
    svg_renderer: &SvgRenderer,
    format_label: String,
    file_size: u64,
) -> Result<LoadedImage> {
    let parsed = svg_renderer.parse_svg(bytes)?;
    let mut image = svg_renderer.render_parsed(&parsed, 1.0)?;
    let image_size = image.size(0);
    let longest = (image_size.width.0.max(0) as u32).max(image_size.height.0.max(0) as u32);
    let scale = if longest > 0 && longest < SVG_MIN_LONG_SIDE {
        SVG_MIN_LONG_SIDE as f32 / longest as f32
    } else if longest > SVG_MAX_LONG_SIDE {
        SVG_MAX_LONG_SIDE as f32 / longest as f32
    } else {
        1.0
    };
    if (scale - 1.0).abs() > f32::EPSILON {
        image = svg_renderer.render_parsed(&parsed, scale)?;
    }
    let image_size = image.size(0);
    Ok(LoadedImage {
        image,
        preview: None,
        width: image_size.width.0.max(0) as u32,
        height: image_size.height.0.max(0) as u32,
        downsampled_from: None,
        format_label,
        file_size,
    })
}

fn animation_frame_delay(image: &RenderImage, frame: usize) -> u64 {
    let (numer, denom) = image.delay(frame).numer_denom_ms();
    if denom == 0 {
        100
    } else {
        (numer as u64 / denom as u64).max(20)
    }
}

fn render_image_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    (size.width.0.max(0) as usize)
        .saturating_mul(size.height.0.max(0) as usize)
        .saturating_mul(4)
        .saturating_mul(image.frame_count().max(1))
}

fn preview_eligible(image: &RenderImage) -> bool {
    if image.frame_count() != 1 {
        return false;
    }
    let size = image.size(0);
    let width = size.width.0.max(0) as u64;
    let height = size.height.0.max(0) as u64;
    width.saturating_mul(height) > DISPLAY_PREVIEW_MIN_PIXELS
        && (width > DISPLAY_PREVIEW_MAX_SIDE as u64 || height > DISPLAY_PREVIEW_MAX_SIDE as u64)
}

fn build_display_preview(image: &RenderImage) -> Option<Arc<RenderImage>> {
    if !preview_eligible(image) {
        return None;
    }
    let size = image.size(0);
    let width = size.width.0.max(0) as u32;
    let height = size.height.0.max(0) as u32;
    let bgra = image.as_bytes(0)?;
    let (preview_width, preview_height, bgra) = resample::area_downscale_bgra(
        bgra,
        width,
        height,
        DISPLAY_PREVIEW_MAX_SIDE,
        DISPLAY_PREVIEW_MAX_SIDE,
    )
    .ok()?;
    raster_to_render_image(RasterImage {
        width: preview_width,
        height: preview_height,
        bgra,
        downsampled_from: None,
    })
    .ok()
}

fn load_preload_image(
    path: &Path,
    svg_renderer: SvgRenderer,
    budget: usize,
) -> Result<Option<LoadedImage>> {
    if decode::is_animation_candidate(path) {
        return Ok(None);
    }
    if let Some((width, height)) = decode::probe_dimensions(path) {
        let estimated_bytes = width as u64 * height as u64 * 4;
        if estimated_bytes > (budget / 2).max(1) as u64 {
            return Ok(None);
        }
    }
    let mut loaded = load_image(path, svg_renderer)?;
    if preview_eligible(&loaded.image) {
        loaded.preview = build_display_preview(&loaded.image);
    }
    Ok(Some(loaded))
}

fn loaded_from_animation(
    animation: decode::Animation,
    format_label: String,
    file_size: u64,
) -> Result<LoadedImage> {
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
        preview: None,
        width,
        height,
        downsampled_from: None,
        format_label,
        file_size,
    })
}

fn load_webm_head_image(path: &Path) -> Result<(LoadedImage, bool)> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    let file_size = metadata.len();
    let format_label = format_label(path);
    let (decoded, finished) = decode::decode_webm_head(path, WEBM_HEAD_FRAMES)?;
    let loaded = match decoded {
        DecodedFile::Raster(raster) => loaded_from_raster(raster, format_label, file_size)?,
        DecodedFile::Animation(animation) => {
            loaded_from_animation(animation, format_label, file_size)?
        }
        DecodedFile::Svg(_) => anyhow::bail!("WebM 不应解码为 SVG"),
    };
    Ok((loaded, finished))
}

fn load_still_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    let file_size = metadata.len();
    let format_label = format_label(path);
    match decode::decode_still_file(path)? {
        DecodedFile::Raster(raster) => loaded_from_raster(raster, format_label, file_size),
        DecodedFile::Svg(bytes) => {
            loaded_from_svg(&bytes, &svg_renderer, format_label, file_size)
        }
        DecodedFile::Animation(_) => anyhow::bail!("首帧解码不应返回动画"),
    }
}

fn load_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    let file_size = metadata.len();
    let format_label = format_label(path);
    match decode::decode_file(path)? {
        DecodedFile::Raster(raster) => loaded_from_raster(raster, format_label, file_size),
        DecodedFile::Animation(animation) => {
            loaded_from_animation(animation, format_label, file_size)
        }
        DecodedFile::Svg(bytes) => {
            loaded_from_svg(&bytes, &svg_renderer, format_label, file_size)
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

    let decoded = decode::decode_still_file_fit(
        path,
        thumbs::THUMB_MAX_WIDTH,
        thumbs::THUMB_MAX_HEIGHT,
    )?;
    let raster = match decoded {
        DecodedFile::Raster(raster) => raster,
        DecodedFile::Svg(bytes) => {
            let parsed = svg_renderer.parse_svg(&bytes)?;
            let mut image = svg_renderer.render_parsed(&parsed, 1.0)?;
            let image_size = image.size(0);
            let longest = (image_size.width.0.max(0) as u32).max(image_size.height.0.max(0) as u32);
            if longest > 0 && longest < thumbs::THUMB_MAX_WIDTH {
                let scale = (thumbs::THUMB_MAX_WIDTH as f32 / longest as f32).min(8.0);
                image = svg_renderer.render_parsed(&parsed, scale)?;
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
    let width = raster.width;
    let height = raster.height;
    let thumb = thumbs::resize_bgra(
        raster.bgra,
        width,
        height,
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

fn paths_match(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        fileops::same_path_ignore_case(a, b)
    } else {
        a == b
    }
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
        Some("cur") => "CUR".into(),
        Some("tif" | "tiff") => "TIFF".into(),
        Some("pbm" | "pgm" | "ppm" | "pnm") => "Netpbm".into(),
        Some("hdr") => "HDR".into(),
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
        .child(
            svg()
                .path(ICON_IMAGE)
                .size(px(30.))
                .text_color(rgb(palette().text_muted)),
        )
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
