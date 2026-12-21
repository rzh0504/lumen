use std::time::{Duration, Instant};

use gpui::{Context, Focusable, Pixels, Point, Window, point, prelude::*, px};
use lumen::core::settings::InteractionQuality;
use lumen::core::view::{self, PointF, SizeF, ViewState, ZoomMode};

use super::{
    BOTTOM_BAR_HEIGHT, LumenApp, Popover, TITLEBAR_HEIGHT, ZOOM_KEY_FACTOR, ZoomActual,
    ZoomAnimation, ZoomFit, ZoomIn, ZoomOut, text_input, viewport_size,
};

impl LumenApp {
    // ----- viewport / zoom / pan -----

    pub(super) fn fit_allow_upscale(&self) -> bool {
        self.borderless || self.settings.fit_allow_upscale
    }

    pub(super) fn view_state(&self) -> ViewState {
        ViewState {
            zoom: self.zoom,
            pan: self.pan,
        }
    }

    pub(super) fn image_size(&self) -> Option<SizeF> {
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

    pub(super) fn viewer_size(&self, window: &Window) -> SizeF {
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

    pub(super) fn viewer_origin(&self, _window: &Window) -> PointF {
        PointF {
            x: 0.0,
            y: if self.borderless {
                0.0
            } else {
                TITLEBAR_HEIGHT
            },
        }
    }

    pub(super) fn zoom_at_point(
        &mut self,
        factor: f32,
        cursor: Point<Pixels>,
        window: &Window,
    ) -> bool {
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

    pub(super) fn zoom_at_center(
        &mut self,
        factor: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn set_zoom_scale(&mut self, target: f32, window: &Window, cx: &mut Context<Self>) {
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

    pub(super) fn zoom_in_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(ZOOM_KEY_FACTOR, window, cx);
    }

    pub(super) fn zoom_out_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at_center(1.0 / ZOOM_KEY_FACTOR, window, cx);
    }

    pub(super) fn current_zoom_percent(&self, window: &Window) -> String {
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

    pub(super) fn open_zoom_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.borderless || self.displayed.is_none() {
            return;
        }
        self.popover = None;
        let percent = self.current_zoom_percent(window);
        let input = cx.new(|cx| text_input::TextInput::new(cx, percent));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.popover = Some(Popover::Zoom {
            input,
            input_error: false,
        });
        cx.notify();
    }

    pub(super) fn close_zoom_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_zoom_menu_open() {
            self.popover = None;
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn dismiss_zoom_menu(&mut self, cx: &mut Context<Self>) {
        if matches!(self.popover, Some(Popover::Zoom { .. })) {
            self.popover = None;
            self.restore_focus_after_zoom_menu(cx);
        }
    }

    pub(super) fn apply_zoom_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Popover::Zoom { input, .. }) = self.popover.as_ref() else {
            return;
        };
        let input = input.clone();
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
                if let Some(Popover::Zoom { input_error, .. }) = self.popover.as_mut() {
                    *input_error = true;
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn show_zoom_osd(&mut self, window: &Window, cx: &mut Context<Self>) {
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

    pub(super) fn show_zoom_osd_text(&mut self, text: String, cx: &mut Context<Self>) {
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

    pub(super) fn cancel_zoom_animation(&mut self) {
        if self.zoom_animation.take().is_some() {
            self.zoom_animation_generation += 1;
        }
    }

    pub(super) fn animate_zoom_to(
        &mut self,
        target: ZoomMode,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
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
        let from = view::resolve(
            current_state,
            viewport,
            image_size,
            pixel_scale,
            allow_upscale,
        );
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

    pub(super) fn step_zoom_animation(&mut self, generation: u64, cx: &mut Context<Self>) -> bool {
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

    pub(super) fn mark_interaction(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn fit_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.animate_zoom_to(ZoomMode::Fit, window, cx);
        }
    }

    pub(super) fn actual_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.displayed.is_some() {
            self.animate_zoom_to(ZoomMode::Fixed(1.0), window, cx);
        }
    }

    pub(super) fn on_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && (!self.modal_open() || self.editor.is_some()) {
            self.zoom_in_step(window, cx);
        }
    }

    pub(super) fn on_zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && (!self.modal_open() || self.editor.is_some()) {
            self.zoom_out_step(window, cx);
        }
    }

    pub(super) fn on_zoom_fit(&mut self, _: &ZoomFit, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn on_zoom_actual(
        &mut self,
        _: &ZoomActual,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
}
