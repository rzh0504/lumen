use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{Context, Result};
use heifer::image_crate::HeifSequenceDecoder;
use heifer::{FileTypeResult, ImageInfo, Options, PreviewOptions};
use image::{AnimationDecoder, DynamicImage, RgbaImage};

use super::{
    Animation, MAX_ANIMATION_FRAMES, MAX_STILL_DECODE_BYTES, NON_JPEG_HARD_LIMIT, RasterImage,
    animation_frame_within_limit, check_still_decode_budget, collect_animation, finish_still,
    fit_still_target,
};

const OPTIONS: Options = Options::new()
    .with_max_pixels(NON_JPEG_HARD_LIMIT)
    .with_max_memory_bytes(MAX_STILL_DECODE_BYTES)
    .with_fallback_to_coded_color(true);

pub(super) fn matches_header(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    // Generic HEIF brands need container inspection. AVIF sequences use a separate brand.
    matches!(
        heifer::check_file_type(bytes),
        FileTypeResult::Supported | FileTypeResult::MayBe
    ) || matches!(&bytes[8..12], b"avis" | b"heim" | b"heis")
}

pub(super) fn probe(path: &Path) -> Option<ImageInfo> {
    heifer::read_info_reader(BufReader::new(File::open(path).ok()?)).ok()
}

pub(super) fn decode_animation(bytes: &[u8], info: &ImageInfo) -> Result<Option<Animation>> {
    if !info.has_sequence || !animation_frame_within_limit(info.width, info.height) {
        return Ok(None);
    }
    let decoder =
        HeifSequenceDecoder::from_bytes(bytes, &OPTIONS).context("读取 AVIF / HEIF 动图失败")?;
    if !(2..=MAX_ANIMATION_FRAMES).contains(&decoder.len()) {
        return Ok(None);
    }
    collect_animation(decoder.into_frames())
}

pub(super) fn decode_still(
    bytes: &[u8],
    info: &ImageInfo,
    fit: Option<(u32, u32)>,
) -> Result<RasterImage> {
    let source = (info.width, info.height);
    let pixels = u64::from(info.width) * u64::from(info.height);
    check_still_decode_budget(info.width, info.height, pixels.saturating_mul(4))?;

    // Some sequences have no separate primary image for the poster or thumbnail.
    if !info.has_primary_image {
        let frame = heifer::decode_sequence_frame_with_options(bytes, 0, &OPTIONS)
            .context("解码 AVIF / HEIF 首帧失败")?;
        let rgba = RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba8())
            .context("AVIF / HEIF 首帧尺寸不符")?;
        return finish_still(DynamicImage::ImageRgba8(rgba), fit);
    }

    let target = fit_still_target(info.width, info.height, fit);
    let image = if target == source {
        heifer::decode_srgb_rgba8(bytes, &OPTIONS)
    } else {
        // Decode tiled photos directly into the smaller preview canvas.
        let preview = PreviewOptions::new(target.0, target.1)
            .with_decode_options(OPTIONS.with_max_threads(1))
            .with_max_canvas_pixels(NON_JPEG_HARD_LIMIT);
        heifer::decode_preview_rgba8(bytes, &preview)
    }
    .context("解码 AVIF / HEIF 图片失败")?;
    let mut bgra = image.data;
    super::resample::swap_red_blue(&mut bgra);
    Ok(RasterImage {
        width: image.width,
        height: image.height,
        bgra,
        downsampled_from: (fit.is_none() && target != source).then_some(source),
    })
}
