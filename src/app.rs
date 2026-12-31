mod actions;
mod cache;
mod decoding;
mod dialogs;
mod editor;
mod input;
mod loader;
mod navigation;
mod render;
mod save_dialog;
mod settings_page;
mod sticker;
mod text_input;
mod thumbnails;
mod update;
mod util;
mod viewer_bar;
mod viewport;
mod widgets;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, ClipboardItem, Context, Corners, CursorStyle,
    Div, Edges, Entity, ExternalPaths, FocusHandle, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathPromptOptions, PinchEvent, Pixels, Point, Priority, Render,
    RenderImage, ScrollDelta, ScrollEvent, Stateful, Window, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowHandle, actions, canvas, div, point, prelude::*, px,
    quad, rgb, size, svg, transparent_black,
};
use lumen::core::decode;
use lumen::core::settings::{
    DefaultZoom, FilmstripMode, InteractionQuality, Settings, StoredWindowBounds,
};
use lumen::core::thumbs;
use lumen::core::view::{self, PointF, SizeF, ViewState, ZoomMode};
use lumen::core::{fileops, formats, scan};

use crate::assets::*;
use crate::platform::{
    begin_window_move, close_window, enter_sticker_chrome, leave_sticker_chrome,
    set_sticker_topmost, set_window_client_bounds,
};
use crate::single_instance::InstanceServer;
use crate::theme::*;
use cache::{CacheEntry, TileCache, lookup_tile, schedule_tiles, tiles_ready, visible_tile_coords};
use loader::{
    LoadedImage, animation_frame_delay, build_display_preview, load_image, load_preload_image,
    load_still_image, load_webm_progressive, preview_eligible,
};
use util::*;
use widgets::*;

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

pub(super) const TITLEBAR_HEIGHT: f32 = 40.0;
pub(super) const BOTTOM_BAR_HEIGHT: f32 = 40.0;
pub(super) const FILMSTRIP_HEIGHT: f32 = 60.0;
const ZOOM_KEY_FACTOR: f32 = 1.25;
const THUMB_WORKERS: usize = 2;
const WEBM_HEAD_FRAMES: usize = 90;
const DISPLAY_PREVIEW_MAX_SIDE: u32 = 2560;
const DISPLAY_PREVIEW_MIN_PIXELS: u64 = 17_000_000;
const TILE_SIZE: u32 = 512;
const MAX_CACHED_TILES: usize = 64;
const MAX_TILED_VISIBLE: u32 = 48;
const MAX_TILE_TASKS: usize = 8;
const THUMB_WIDTH: f32 = 60.0;
const THUMB_HEIGHT: f32 = 40.0;
const THUMB_OUTER_WIDTH: f32 = THUMB_WIDTH + 6.0;
const THUMB_GAP: f32 = 6.0;
const FILMSTRIP_HOT_ZONE: f32 = FILMSTRIP_HEIGHT + 8.;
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
const CONTEXT_MENU_WIDTH: f32 = 236.0;
const CONTEXT_MENU_HEIGHT: f32 = menu_height(9, 2);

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
    saved_path: Option<PathBuf>,
}

enum Popover {
    Main,
    Zoom {
        input: Entity<text_input::TextInput>,
        input_error: bool,
    },
    Context {
        position: Point<Pixels>,
        edit_submenu: bool,
    },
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
    filmstrip_hovered: bool,
    filmstrip_start: Option<f32>,
    borderless: bool,
    zoom_osd: Option<String>,
    zoom_osd_generation: u64,
    zoom_animation: Option<ZoomAnimation>,
    zoom_animation_generation: u64,
    interaction_until: Option<Instant>,
    interaction_timer_running: bool,
    interaction_generation: u64,
    popover: Option<Popover>,
    rename_dialog: Option<dialogs::RenameDialog>,
    save_dialog: Option<save_dialog::SaveDialog>,
    editor: Option<editor::Editor>,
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
    update_dialog: Option<update::UpdateDialog>,
    update_checking: bool,
    update_generation: u64,
    latest_release: Option<lumen::core::update::ReleaseInfo>,
    downloaded_update: Option<PathBuf>,
    update_status: Option<String>,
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
            filmstrip_hovered: false,
            filmstrip_start: None,
            borderless: false,
            zoom_osd: None,
            zoom_osd_generation: 0,
            zoom_animation: None,
            zoom_animation_generation: 0,
            interaction_until: None,
            interaction_timer_running: false,
            interaction_generation: 0,
            popover: None,
            rename_dialog: None,
            save_dialog: None,
            editor: None,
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
            update_dialog: None,
            update_checking: false,
            update_generation: 0,
            latest_release: None,
            downloaded_update: None,
            update_status: None,
        };
        if let Some(server) = server {
            app.listen_for_instances(server, window, cx);
        }
        cx.observe_window_activation(window, |this, window, cx| {
            this.window_active = window.is_window_active();
            if !this.window_active {
                this.end_slider_drag(cx);
                if this.popover.is_some() {
                    this.close_all_popovers(cx);
                    cx.notify();
                }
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
        app.schedule_startup_update_check(cx);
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
                    if this.editor.as_ref().is_some_and(editor::Editor::is_dirty) {
                        this.set_info_notice("请先保存或取消当前编辑，再打开其他图片".into(), cx);
                        return;
                    }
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

    fn show_notice(
        &mut self,
        message: String,
        error: bool,
        saved_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.notice_generation += 1;
        let generation = self.notice_generation;
        let delay = if error || saved_path.is_some() {
            Duration::from_millis(4200)
        } else {
            Duration::from_millis(2600)
        };
        self.notice = Some(Notice {
            message,
            error,
            saved_path,
        });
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
        self.show_notice(message, true, None, cx);
    }

    fn set_info_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.show_notice(message, false, None, cx);
    }

    fn clear_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = self.preview.take()
            && !self
                .thumbs
                .values()
                .any(|thumb| thumb.id == preview.image.id)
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
            && !self
                .thumbs
                .values()
                .any(|thumb| thumb.id == previous.image.id)
        {
            cx.drop_image(previous.image, None);
        }
    }
}
