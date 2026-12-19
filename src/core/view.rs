//! Zoom/pan math for the viewer canvas.
//!
//! `scale` is always expressed in device pixels per image pixel, so 100% zoom
//! means `scale == 1.0` regardless of the window's DPI scale factor. Logical
//! layout sizes are obtained by dividing by `pixel_scale`.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SizeF {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoomMode {
    Fit,
    Fixed(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewState {
    pub zoom: ZoomMode,
    pub pan: PointF,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: ZoomMode::Fit,
            pan: PointF::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedView {
    pub scale: f32,
    pub pan: PointF,
}

pub const MIN_SCALE: f32 = 0.01;
pub const MAX_SCALE: f32 = 64.0;

pub fn fit_scale(
    viewport: SizeF,
    image: SizeF,
    pixel_scale: f32,
    allow_upscale: bool,
) -> f32 {
    if image.width <= 0.0
        || image.height <= 0.0
        || viewport.width <= 0.0
        || viewport.height <= 0.0
        || pixel_scale <= 0.0
    {
        return 1.0;
    }
    let fit_x = viewport.width * pixel_scale / image.width;
    let fit_y = viewport.height * pixel_scale / image.height;
    let fit = fit_x.min(fit_y);
    if allow_upscale {
        fit.min(MAX_SCALE)
    } else {
        fit.min(1.0)
    }
}

pub fn effective_scale(
    state: ViewState,
    viewport: SizeF,
    image: SizeF,
    pixel_scale: f32,
    allow_upscale: bool,
) -> f32 {
    match state.zoom {
        ZoomMode::Fit => fit_scale(viewport, image, pixel_scale, allow_upscale),
        ZoomMode::Fixed(scale) => scale.clamp(MIN_SCALE, MAX_SCALE),
    }
}

pub fn clamp_pan(
    pan: PointF,
    scale: f32,
    viewport: SizeF,
    image: SizeF,
    pixel_scale: f32,
) -> PointF {
    if pixel_scale <= 0.0 {
        return PointF::default();
    }
    let logical_width = image.width * scale / pixel_scale;
    let logical_height = image.height * scale / pixel_scale;
    let max_x = ((logical_width - viewport.width) / 2.0).max(0.0);
    let max_y = ((logical_height - viewport.height) / 2.0).max(0.0);
    PointF {
        x: pan.x.clamp(-max_x, max_x),
        y: pan.y.clamp(-max_y, max_y),
    }
}

pub fn resolve(
    state: ViewState,
    viewport: SizeF,
    image: SizeF,
    pixel_scale: f32,
    allow_upscale: bool,
) -> ResolvedView {
    let scale = effective_scale(state, viewport, image, pixel_scale, allow_upscale);
    let pan = match state.zoom {
        ZoomMode::Fit => PointF::default(),
        ZoomMode::Fixed(_) => clamp_pan(state.pan, scale, viewport, image, pixel_scale),
    };
    ResolvedView { scale, pan }
}

/// Zooms around a point expressed in logical pixels relative to the viewport center.
#[allow(clippy::too_many_arguments)]
pub fn zoom_at(
    state: ViewState,
    viewport: SizeF,
    image: SizeF,
    pixel_scale: f32,
    allow_upscale: bool,
    cursor_from_center: PointF,
    factor: f32,
) -> ViewState {
    if !factor.is_finite() || factor <= 0.0 || pixel_scale <= 0.0 {
        return state;
    }
    let current = resolve(state, viewport, image, pixel_scale, allow_upscale);
    let new_scale = (current.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
    let old_logical = current.scale / pixel_scale;
    if old_logical <= 0.0 {
        return state;
    }
    let new_logical = new_scale / pixel_scale;
    let image_x = (cursor_from_center.x - current.pan.x) / old_logical;
    let image_y = (cursor_from_center.y - current.pan.y) / old_logical;
    let pan = PointF {
        x: cursor_from_center.x - image_x * new_logical,
        y: cursor_from_center.y - image_y * new_logical,
    };
    ViewState {
        zoom: ZoomMode::Fixed(new_scale),
        pan: clamp_pan(pan, new_scale, viewport, image, pixel_scale),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    const VIEWPORT: SizeF = SizeF {
        width: 1000.0,
        height: 800.0,
    };

    #[test]
    fn fit_scales_down_but_never_upscales_by_default() {
        let big = SizeF {
            width: 4000.0,
            height: 1600.0,
        };
        assert!(close(fit_scale(VIEWPORT, big, 1.0, false), 0.25));

        let small = SizeF {
            width: 200.0,
            height: 100.0,
        };
        assert!(close(fit_scale(VIEWPORT, small, 1.0, false), 1.0));

        let hires_viewport = SizeF {
            width: 1000.0,
            height: 800.0,
        };
        let image = SizeF {
            width: 2500.0,
            height: 2000.0,
        };
        assert!(close(fit_scale(hires_viewport, image, 2.0, false), 0.8));
    }

    #[test]
    fn fit_can_upscale_when_enabled() {
        let small = SizeF {
            width: 200.0,
            height: 100.0,
        };
        assert!(close(fit_scale(VIEWPORT, small, 1.0, true), 5.0));
    }

    #[test]
    fn fixed_zoom_is_in_device_pixels() {
        let state = ViewState {
            zoom: ZoomMode::Fixed(1.0),
            pan: PointF::default(),
        };
        let image = SizeF {
            width: 500.0,
            height: 500.0,
        };
        let resolved = resolve(state, VIEWPORT, image, 1.5, false);
        assert!(close(resolved.scale, 1.0));
    }

    #[test]
    fn clamp_pan_centers_small_images_and_bounds_large_ones() {
        let small = SizeF {
            width: 200.0,
            height: 100.0,
        };
        let pan = clamp_pan(PointF { x: 50.0, y: -30.0 }, 1.0, VIEWPORT, small, 1.0);
        assert_eq!(pan, PointF::default());

        let large = SizeF {
            width: 2000.0,
            height: 1600.0,
        };
        let pan = clamp_pan(PointF { x: 900.0, y: -900.0 }, 1.0, VIEWPORT, large, 1.0);
        assert!(close(pan.x, 500.0));
        assert!(close(pan.y, -400.0));
    }

    #[test]
    fn zoom_at_keeps_cursor_point_fixed() {
        let image = SizeF {
            width: 2000.0,
            height: 1600.0,
        };
        let cursor = PointF { x: 100.0, y: 50.0 };
        let before = resolve(ViewState::default(), VIEWPORT, image, 1.0, false);
        let old_logical = before.scale;
        let image_point = PointF {
            x: (cursor.x - before.pan.x) / old_logical,
            y: (cursor.y - before.pan.y) / old_logical,
        };

        let next = zoom_at(
            ViewState::default(),
            VIEWPORT,
            image,
            1.0,
            false,
            cursor,
            2.0,
        );
        let after = resolve(next, VIEWPORT, image, 1.0, false);
        let new_logical = after.scale;
        let image_point_after = PointF {
            x: (cursor.x - after.pan.x) / new_logical,
            y: (cursor.y - after.pan.y) / new_logical,
        };
        assert!(close(image_point.x, image_point_after.x));
        assert!(close(image_point.y, image_point_after.y));
        assert_eq!(next.zoom, ZoomMode::Fixed(1.0));
    }
}
