use super::*;

impl LumenApp {
    pub(super) fn set_borderless(
        &mut self,
        borderless: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.borderless == borderless {
            return;
        }
        self.borderless_pending = false;
        self.close_all_popovers(cx);
        self.zoom_osd = None;
        self.cancel_zoom_animation();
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
                height: (f32::from(normal_bounds.size.height)
                    - TITLEBAR_HEIGHT
                    - BOTTOM_BAR_HEIGHT)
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

    pub(super) fn fit_borderless_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bounds) = self.sticker_fit_bounds(window, cx) {
            self.apply_sticker_bounds(window, cx, bounds);
        }
    }

    pub(super) fn sticker_fit_bounds(&self, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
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

    pub(super) fn apply_sticker_bounds(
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

    pub(super) fn queue_sticker_bounds(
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

    pub(super) fn sticker_scale_bounds(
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

    pub(super) fn set_sticker_zoom(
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

    pub(super) fn zoom_sticker_at(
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

    pub(super) fn restore_borderless_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn on_toggle_borderless(
        &mut self,
        _: &ToggleBorderless,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open && !self.modal_open() {
            self.toggle_borderless(window, cx);
        }
    }

    pub(super) fn toggle_borderless(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn exit_borderless_by_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.borderless_auto_suppressed = true;
        self.set_borderless(false, window, cx);
    }

    pub(super) fn enter_borderless_when_windowed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn toggle_borderless_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.borderless {
            return;
        }
        self.borderless_pinned = !self.borderless_pinned;
        set_sticker_topmost(window, self.borderless_pinned);
        cx.notify();
    }

    pub(super) fn on_toggle_fullscreen(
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
    let max_scale = (BORDERLESS_MAX_WINDOW_PX / longest).clamp(view::MIN_SCALE, view::MAX_SCALE);
    let min_scale =
        ((BORDERLESS_MIN_WINDOW_SIDE * pixel_scale) / longest).clamp(view::MIN_SCALE, max_scale);
    (min_scale, max_scale)
}
