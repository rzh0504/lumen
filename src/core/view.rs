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

/// Whether a downscaled preview layer has enough pixels for the current
/// displayed image size (both measured in device pixels).
pub fn preview_sufficient(
    required_width: f32,
    required_height: f32,
    preview_width: u32,
    preview_height: u32,
) -> bool {
    required_width <= preview_width as f32 + 0.5 && required_height <= preview_height as f32 + 0.5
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

pub fn fit_scale(viewport: SizeF, image: SizeF, pixel_scale: f32, allow_upscale: bool) -> f32 {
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

/// Chooses a borderless window size around an image, expressed in logical
/// pixels. Small images stay at their native size, large ones shrink to fit
/// `max`, and tiny ones grow to at least `min`, always preserving aspect ratio
/// and staying within `max`.
pub fn frame_size(native: SizeF, max: SizeF, min: SizeF) -> SizeF {
    if native.width <= 0.0 || native.height <= 0.0 || max.width <= 0.0 || max.height <= 0.0 {
        return native;
    }
    let fit = (max.width / native.width).min(max.height / native.height);
    let mut scale = fit.min(1.0);
    let min_w = min.width.min(max.width).max(1.0);
    let min_h = min.height.min(max.height).max(1.0);
    let min_scale = (min_w / native.width).max(min_h / native.height);
    if min_scale > scale {
        scale = min_scale.min(fit);
    }
    let width = (native.width * scale).max(1.0).min(max.width);
    let height = (native.height * scale).max(1.0).min(max.height);
    SizeF { width, height }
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
