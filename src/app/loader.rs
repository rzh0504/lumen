use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow};
use gpui::{RenderImage, SvgRenderer};
use lumen::core::decode::{self, DecodedFile, RasterImage};
use lumen::core::{resample, thumbs};

use super::{
    DISPLAY_PREVIEW_MAX_SIDE, DISPLAY_PREVIEW_MIN_PIXELS, SVG_MAX_LONG_SIDE, SVG_MIN_LONG_SIDE,
    format_label,
};

pub(super) struct LoadedImage {
    pub(super) image: Arc<RenderImage>,
    pub(super) preview: Option<Arc<RenderImage>>,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) downsampled_from: Option<(u32, u32)>,
    pub(super) format_label: String,
    pub(super) file_size: u64,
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

pub(super) fn animation_frame_delay(image: &RenderImage, frame: usize) -> u64 {
    let (numer, denom) = image.delay(frame).numer_denom_ms();
    if denom == 0 {
        100
    } else {
        (numer as u64 / denom as u64).max(20)
    }
}

pub(super) fn render_image_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    (size.width.0.max(0) as usize)
        .saturating_mul(size.height.0.max(0) as usize)
        .saturating_mul(4)
        .saturating_mul(image.frame_count().max(1))
}

pub(super) fn preview_eligible(image: &RenderImage) -> bool {
    if image.frame_count() != 1 {
        return false;
    }
    let size = image.size(0);
    let width = size.width.0.max(0) as u64;
    let height = size.height.0.max(0) as u64;
    width.saturating_mul(height) > DISPLAY_PREVIEW_MIN_PIXELS
        && (width > DISPLAY_PREVIEW_MAX_SIDE as u64 || height > DISPLAY_PREVIEW_MAX_SIDE as u64)
}

pub(super) fn build_display_preview(image: &RenderImage) -> Option<Arc<RenderImage>> {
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

pub(super) fn load_preload_image(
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

fn loaded_from_webm_decoded(
    decoded: DecodedFile,
    format_label: String,
    file_size: u64,
) -> Result<LoadedImage> {
    match decoded {
        DecodedFile::Raster(raster) => loaded_from_raster(raster, format_label, file_size),
        DecodedFile::Animation(animation) => {
            loaded_from_animation(animation, format_label, file_size)
        }
        DecodedFile::Svg(_) => anyhow::bail!("WebM 不应解码为 SVG"),
    }
}

pub(super) fn load_webm_progressive(
    path: &Path,
    head_frames: usize,
    head_sender: async_channel::Sender<Result<(LoadedImage, bool)>>,
) -> Result<Option<LoadedImage>> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    let file_size = metadata.len();
    let format_label = format_label(path);
    let head_format_label = format_label.clone();
    let head_finished = Arc::new(AtomicBool::new(false));
    let finished_flag = head_finished.clone();
    let decoded = decode::decode_webm_progressive(path, head_frames, usize::MAX, move |head| {
        let result = head.and_then(|(decoded, finished)| {
            if finished {
                finished_flag.store(true, Ordering::Relaxed);
            }
            loaded_from_webm_decoded(decoded, head_format_label.clone(), file_size)
                .map(|loaded| (loaded, finished))
        });
        let _ = head_sender.try_send(result);
    })?;
    if head_finished.load(Ordering::Relaxed) {
        return Ok(None);
    }
    loaded_from_webm_decoded(decoded, format_label, file_size).map(Some)
}

pub(super) fn load_still_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    let file_size = metadata.len();
    let format_label = format_label(path);
    match decode::decode_still_file(path)? {
        DecodedFile::Raster(raster) => loaded_from_raster(raster, format_label, file_size),
        DecodedFile::Svg(bytes) => loaded_from_svg(&bytes, &svg_renderer, format_label, file_size),
        DecodedFile::Animation(_) => anyhow::bail!("首帧解码不应返回动画"),
    }
}

pub(super) fn load_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("读取文件信息失败：{}", path.display()))?;
    let file_size = metadata.len();
    let format_label = format_label(path);
    match decode::decode_file(path)? {
        DecodedFile::Raster(raster) => loaded_from_raster(raster, format_label, file_size),
        DecodedFile::Animation(animation) => {
            loaded_from_animation(animation, format_label, file_size)
        }
        DecodedFile::Svg(bytes) => loaded_from_svg(&bytes, &svg_renderer, format_label, file_size),
    }
}

pub(super) fn load_thumbnail(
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

    let decoded =
        decode::decode_still_file_fit(path, thumbs::THUMB_MAX_WIDTH, thumbs::THUMB_MAX_HEIGHT)?;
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

pub(super) fn raster_to_render_image(raster: RasterImage) -> Result<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(raster.width, raster.height, raster.bgra)
        .ok_or_else(|| anyhow!("像素缓冲区尺寸不符"))?;
    let frame = image::Frame::new(buffer);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}
