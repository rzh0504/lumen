use super::*;

impl LumenApp {
    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popover.is_some() {
            self.close_all_popovers(cx);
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

    pub(super) fn on_mouse_move(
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

    pub(super) fn on_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dragged = self.drag.take().is_some();
        let sticker = self.sticker_drag.take().is_some();
        self.finish_editor_drag(cx);
        if dragged || sticker {
            cx.notify();
        }
    }

    pub(super) fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn on_pinch(
        &mut self,
        event: &PinchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn on_slider_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slider_drag = true;
        self.update_slider_zoom(f32::from(event.position.x), window, cx);
    }

    pub(super) fn on_slider_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.slider_drag {
            return;
        }
        if event.pressed_button == Some(MouseButton::Left) {
            self.update_slider_zoom(f32::from(event.position.x), window, cx);
        } else {
            self.end_slider_drag(cx);
        }
    }

    pub(super) fn end_slider_drag(&mut self, cx: &mut Context<Self>) {
        if self.slider_drag {
            self.slider_drag = false;
            cx.notify();
        }
    }

    pub(super) fn on_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.save_dialog.is_some() {
            self.drag_save_dialog_quality(event, cx);
            return;
        }
        if self.drag_editor(event, window, cx) {
            return;
        }
        if self.editor.is_some() || self.settings_open || self.displayed.is_none() {
            return;
        }
        if self.borderless {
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
        let mut changed = false;
        let side = if in_viewer && x <= origin.x + BORDERLESS_NAV_HOT_ZONE {
            Some(BorderlessSide::Prev)
        } else if in_viewer && x >= origin.x + viewer.width - BORDERLESS_NAV_HOT_ZONE {
            Some(BorderlessSide::Next)
        } else {
            None
        };
        if side != self.borderless_hover_side {
            self.borderless_hover_side = side;
            changed = true;
        }
        let show = self.settings.filmstrip == FilmstripMode::Auto
            && self.entries.len() > 1
            && self.drag.is_none()
            && in_viewer
            && y >= origin.y + viewer.height - FILMSTRIP_HOT_ZONE;
        if show != self.filmstrip_hovered {
            self.filmstrip_hovered = show;
            if !show && self.filmstrip_start.take().is_some() {
                self.ensure_visible_thumbs(cx);
            }
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn on_root_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_slider_drag(cx);
        self.end_save_dialog_quality_drag();
        self.finish_editor_drag(cx);
    }

    pub(super) fn update_slider_zoom(
        &mut self,
        pointer_x: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = *self.slider_bounds.borrow() else {
            return;
        };
        let left = f32::from(bounds.origin.x) + 7.0;
        let right = f32::from(bounds.origin.x) + f32::from(bounds.size.width) - 7.0;
        let t = ((pointer_x - left) / (right - left).max(1.0)).clamp(0.0, 1.0);
        let scale = SLIDER_MIN_SCALE * (SLIDER_MAX_SCALE / SLIDER_MIN_SCALE).powf(t);
        self.set_zoom_scale(scale, window, cx);
    }
}
