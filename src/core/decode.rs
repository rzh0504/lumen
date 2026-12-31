use std::fs;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, Frame, Frames, ImageDecoder, ImageFormat, RgbaImage,
    imageops::FilterType,
};

use super::{formats, resample};

/// Images above this many pixels are decoded downscaled to keep memory bounded.
pub const MAX_DECODED_PIXELS: u64 = 64 * 1024 * 1024;
const NON_JPEG_HARD_LIMIT: u64 = 160 * 1024 * 1024;
const MAX_STILL_DECODE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ANIMATION_BYTES: usize = 256 * 1024 * 1024;
const MAX_ANIMATION_FRAMES: usize = 4000;
const MIN_FRAME_DELAY_MS: u32 = 20;

pub enum DecodedFile {
    Raster(RasterImage),
    Animation(Animation),
    Svg(Vec<u8>),
}

pub struct Animation {
    pub frames: Vec<AnimationFrame>,
}

pub struct AnimationFrame {
    pub image: RasterImage,
    pub delay_ms: u32,
}

#[derive(Clone)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    /// BGRA8 pixels, ready for GPU upload.
    pub bgra: Vec<u8>,
    /// Original dimensions when the image was downscaled during decode.
    pub downsampled_from: Option<(u32, u32)>,
}

pub fn decode_file(path: &Path) -> Result<DecodedFile> {
    decode_file_inner(path, true)
}

/// Decodes only the first frame; used for thumbnails of animated files.
pub fn decode_still_file(path: &Path) -> Result<DecodedFile> {
    decode_file_inner(path, false)
}

/// Decodes a still scaled down to roughly `max_width` x `max_height` when the
/// format supports fast reduced decoding (JPEG); other formats decode at full size.
pub fn decode_still_file_fit(path: &Path, max_width: u32, max_height: u32) -> Result<DecodedFile> {
    if formats::is_webm(path) {
        return decode_webm_file(path, false);
    }
    let bytes = fs::read(path).with_context(|| format!("读取文件失败：{}", path.display()))?;
    if formats::is_svg(path) {
        return Ok(DecodedFile::Svg(bytes));
    }
    decode_still_bytes_fit(&bytes, max_width, max_height).map(DecodedFile::Raster)
}

/// Whether the file may contain multiple frames worth decoding after showing
/// the first frame (GIF/WebM always, WebP/PNG by header flags).
pub fn is_animation_candidate(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    if ext.eq_ignore_ascii_case("gif") || ext.eq_ignore_ascii_case("webm") {
        return true;
    }
    if ext.eq_ignore_ascii_case("webp") {
        return is_animated_webp(path);
    }
    if ext.eq_ignore_ascii_case("png") {
        return is_apng(path);
    }
    false
}

fn is_animated_webp(path: &Path) -> bool {
    use std::io::Read;

    let mut header = [0u8; 30];
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    &header[0..4] == b"RIFF"
        && &header[8..12] == b"WEBP"
        && &header[12..16] == b"VP8X"
        && header[20] & 0x02 != 0
}

fn is_apng(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut signature = [0u8; 8];
    if file.read_exact(&mut signature).is_err() || signature != *b"\x89PNG\r\n\x1a\n" {
        return false;
    }
    for _ in 0..64 {
        let mut chunk = [0u8; 8];
        if file.read_exact(&mut chunk).is_err() {
            return false;
        }
        let length = u32::from_be_bytes(chunk[0..4].try_into().unwrap()) as i64;
        let kind = &chunk[4..8];
        if kind == b"acTL" {
            return true;
        }
        if kind == b"IDAT" || kind == b"IEND" {
            return false;
        }
        if file
            .seek(SeekFrom::Current(length.saturating_add(4)))
            .is_err()
        {
            return false;
        }
    }
    false
}

fn decode_file_inner(path: &Path, allow_animation: bool) -> Result<DecodedFile> {
    if formats::is_webm(path) {
        return decode_webm_file(path, allow_animation);
    }
    let bytes = fs::read(path).with_context(|| format!("读取文件失败：{}", path.display()))?;
    if formats::is_svg(path) {
        return Ok(DecodedFile::Svg(bytes));
    }
    if allow_animation {
        decode_bytes(&bytes)
    } else {
        decode_still_bytes(&bytes).map(DecodedFile::Raster)
    }
}

fn decode_webm_file(path: &Path, allow_animation: bool) -> Result<DecodedFile> {
    let max_frames = if allow_animation {
        MAX_ANIMATION_FRAMES
    } else {
        1
    };
    let frames = super::webm::decode_frames(path, max_frames)?;
    decoded_from_webm_frames(frames)
}

/// Decodes WebM in one pass, delivering the leading `head_frames` once for
/// early display and returning the complete film without re-reading the head.
pub fn decode_webm_progressive(
    path: &Path,
    head_frames: usize,
    max_frames: usize,
    on_head: impl FnOnce(Result<(DecodedFile, bool)>) + Send,
) -> Result<DecodedFile> {
    let chunk = super::webm::decode_chunk_with_head(path, head_frames, max_frames, move |head| {
        let finished = head.reached_end;
        on_head(decoded_from_webm_frames(head.frames).map(|decoded| (decoded, finished)));
    })?;
    decoded_from_webm_frames(chunk.frames)
}

fn decoded_from_webm_frames(mut frames: Vec<(RasterImage, u32)>) -> Result<DecodedFile> {
    if frames.is_empty() {
        bail!("没有可解码的视频帧");
    }
    if frames.len() == 1 {
        let (image, _) = frames.remove(0);
        return Ok(DecodedFile::Raster(image));
    }
    Ok(DecodedFile::Animation(Animation {
        frames: frames
            .into_iter()
            .map(|(image, delay_ms)| AnimationFrame { image, delay_ms })
            .collect(),
    }))
}

pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedFile> {
    let format = detect_format(bytes)?;
    if let Some(animation) = decode_animation(bytes, format)? {
        return Ok(DecodedFile::Animation(animation));
    }
    decode_still_with_format(bytes, format).map(DecodedFile::Raster)
}

pub fn decode_still_bytes(bytes: &[u8]) -> Result<RasterImage> {
    let format = detect_format(bytes)?;
    decode_still_with_format(bytes, format)
}

pub fn decode_still_bytes_fit(
    bytes: &[u8],
    max_width: u32,
    max_height: u32,
) -> Result<RasterImage> {
    let format = detect_format(bytes)?;
    decode_still_with_format_fit(bytes, format, Some((max_width, max_height)))
}

fn detect_format(bytes: &[u8]) -> Result<ImageFormat> {
    // CUR shares the ICO layout with type 2 and decodes through the ICO decoder.
    if bytes.starts_with(&[0, 0, 2, 0]) {
        return Ok(ImageFormat::Ico);
    }
    image::guess_format(bytes).map_err(|_| anyhow!("无法识别的图片格式"))
}

pub fn decode_raster(bytes: &[u8]) -> Result<RasterImage> {
    decode_still_bytes(bytes)
}

/// Reads only the image header to estimate dimensions without decoding pixels.
pub fn probe_dimensions(path: &Path) -> Option<(u32, u32)> {
    if let Ok(dimensions) = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
    {
        return Some(dimensions);
    }
    if formats::is_cur(path) {
        let file = std::io::BufReader::new(fs::File::open(path).ok()?);
        return image::ImageReader::with_format(file, ImageFormat::Ico)
            .into_dimensions()
            .ok();
    }
    None
}

fn animation_frame_within_limit(width: u32, height: u32) -> bool {
    let pixels = (width as u64).saturating_mul(height as u64);
    pixels > 0
        && pixels <= NON_JPEG_HARD_LIMIT
        && pixels
            .checked_mul(4)
            .is_some_and(|bytes| bytes <= MAX_ANIMATION_BYTES as u64)
}

fn decode_animation(bytes: &[u8], format: ImageFormat) -> Result<Option<Animation>> {
    match format {
        ImageFormat::Gif => {
            let decoder = GifDecoder::new(Cursor::new(bytes)).context("创建 GIF 解码器失败")?;
            let (width, height) = decoder.dimensions();
            if !animation_frame_within_limit(width, height) {
                return Ok(None);
            }
            collect_animation(decoder.into_frames())
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes)).context("创建 WebP 解码器失败")?;
            let (width, height) = decoder.dimensions();
            if decoder.has_animation() && animation_frame_within_limit(width, height) {
                collect_animation(decoder.into_frames())
            } else {
                Ok(None)
            }
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes)).context("创建 PNG 解码器失败")?;
            let (width, height) = decoder.dimensions();
            if decoder.is_apng().context("读取 APNG 信息失败")?
                && animation_frame_within_limit(width, height)
            {
                let apng = decoder.apng().context("创建 APNG 解码器失败")?;
                collect_animation(apng.into_frames())
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}

fn collect_animation(frames: Frames<'_>) -> Result<Option<Animation>> {
    let mut collected = Vec::new();
    let mut total_bytes = 0usize;
    for frame in frames {
        let Ok(frame) = frame else {
            break;
        };
        let delay = frame.delay();
        let buffer = frame.into_buffer();
        let (width, height) = buffer.dimensions();
        let Some(frame_bytes) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
        else {
            return Ok(None);
        };
        if collected.len() >= MAX_ANIMATION_FRAMES
            || total_bytes.saturating_add(frame_bytes) > MAX_ANIMATION_BYTES
        {
            return Ok(None);
        }
        total_bytes += frame_bytes;
        let mut bgra = buffer.into_raw();
        resample::swap_red_blue(&mut bgra);
        collected.push(AnimationFrame {
            image: RasterImage {
                width,
                height,
                bgra,
                downsampled_from: None,
            },
            delay_ms: frame_delay_ms(delay),
        });
    }
    if collected.len() <= 1 {
        return Ok(None);
    }
    Ok(Some(Animation { frames: collected }))
}

fn frame_delay_ms(delay: image::Delay) -> u32 {
    let (numer, denom) = delay.numer_denom_ms();
    if denom == 0 {
        return 100;
    }
    ((numer as f32 / denom as f32).round() as u32).max(MIN_FRAME_DELAY_MS)
}

fn decode_still_with_format(bytes: &[u8], format: ImageFormat) -> Result<RasterImage> {
    decode_still_with_format_fit(bytes, format, None)
}

fn decode_still_with_format_fit(
    bytes: &[u8],
    format: ImageFormat,
    fit: Option<(u32, u32)>,
) -> Result<RasterImage> {
    if format == ImageFormat::Jpeg {
        return decode_jpeg_bgra(bytes, fit);
    }
    if format == ImageFormat::Hdr {
        return decode_hdr_bgra(bytes, fit);
    }
    match format {
        ImageFormat::Gif => {
            let decoder = GifDecoder::new(Cursor::new(bytes))?;
            let (width, height) = decoder.dimensions();
            if (width as u64).saturating_mul(height as u64) > NON_JPEG_HARD_LIMIT {
                bail!("图片尺寸过大（{width}×{height}）");
            }
            if let Some(frame) = decoder.into_frames().next() {
                return frame_to_raster(frame.context("解码 GIF 帧失败")?);
            }
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                let (width, height) = decoder.dimensions();
                if (width as u64).saturating_mul(height as u64) > NON_JPEG_HARD_LIMIT {
                    bail!("图片尺寸过大（{width}×{height}）");
                }
                if let Some(frame) = decoder.into_frames().next() {
                    return frame_to_raster(frame.context("解码 WebP 帧失败")?);
                }
            }
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes))?;
            if decoder.is_apng()? {
                let (width, height) = decoder.dimensions();
                if (width as u64).saturating_mul(height as u64) > NON_JPEG_HARD_LIMIT {
                    bail!("图片尺寸过大（{width}×{height}）");
                }
                if let Some(frame) = decoder.apng()?.into_frames().next() {
                    return frame_to_raster(frame.context("解码 APNG 帧失败")?);
                }
            }
        }
        _ => {}
    }

    let mut decoder = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .context("创建解码器失败")?;
    let (width, height) = decoder.dimensions();
    let orientation = decoder.orientation().context("读取方向信息失败")?;
    check_still_decode_budget(width, height, decoder.total_bytes())?;

    let mut image = DynamicImage::from_decoder(decoder).context("解码图片失败")?;
    image.apply_orientation(orientation);
    let (oriented_width, oriented_height) = (image.width(), image.height());
    let (target_width, target_height) = fit_still_target(oriented_width, oriented_height, fit);
    let mut downsampled_from = None;
    if (target_width, target_height) != (oriented_width, oriented_height) {
        image = image.resize_exact(target_width, target_height, FilterType::Triangle);
        if fit.is_none() {
            downsampled_from = Some((oriented_width, oriented_height));
        }
    }

    let mut rgba = image.into_rgba8();
    resample::swap_red_blue(&mut rgba);
    let (width, height) = rgba.dimensions();
    Ok(RasterImage {
        width,
        height,
        bgra: rgba.into_raw(),
        downsampled_from,
    })
}

fn check_still_decode_budget(width: u32, height: u32, total_bytes: u64) -> Result<()> {
    if width as u64 * height as u64 > NON_JPEG_HARD_LIMIT || total_bytes > MAX_STILL_DECODE_BYTES {
        bail!("图片尺寸过大（{width}×{height}）");
    }
    Ok(())
}

fn fit_still_target(width: u32, height: u32, fit: Option<(u32, u32)>) -> (u32, u32) {
    match fit {
        Some((max_width, max_height)) => {
            resample::fit_dimensions(width, height, max_width, max_height)
        }
        None => fit_pixel_budget(width, height, MAX_DECODED_PIXELS),
    }
}

/// Decodes Radiance HDR and tone maps linear floats into 8-bit BGRA for display.
fn decode_hdr_bgra(bytes: &[u8], fit: Option<(u32, u32)>) -> Result<RasterImage> {
    let decoder = image::ImageReader::with_format(Cursor::new(bytes), ImageFormat::Hdr)
        .into_decoder()
        .context("创建 HDR 解码器失败")?;
    let (source_width, source_height) = decoder.dimensions();
    check_still_decode_budget(source_width, source_height, decoder.total_bytes())?;
    let image = DynamicImage::from_decoder(decoder).context("解码 HDR 失败")?;
    let rgb = image.into_rgb32f();
    let (width, height) = rgb.dimensions();
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for pixel in rgb.pixels() {
        let [r, g, b] = pixel.0;
        rgba.extend_from_slice(&[tone_map_hdr(r), tone_map_hdr(g), tone_map_hdr(b), 255]);
    }
    drop(rgb);
    let mut image = DynamicImage::ImageRgba8(
        RgbaImage::from_raw(width, height, rgba).context("HDR 像素缓冲区尺寸不符")?,
    );
    let (target_width, target_height) = fit_still_target(width, height, fit);
    let mut downsampled_from = None;
    if (target_width, target_height) != (width, height) {
        image = image.resize_exact(target_width, target_height, FilterType::Triangle);
        if fit.is_none() {
            downsampled_from = Some((width, height));
        }
    }
    let mut rgba = image.into_rgba8();
    resample::swap_red_blue(&mut rgba);
    let (width, height) = rgba.dimensions();
    Ok(RasterImage {
        width,
        height,
        bgra: rgba.into_raw(),
        downsampled_from,
    })
}

fn tone_map_hdr(value: f32) -> u8 {
    let linear = if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    };
    let mapped = linear / (1.0 + linear);
    let srgb = mapped.powf(1.0 / 2.2);
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Decodes JPEG directly to BGRA with zune-jpeg, optionally at a reduced IDCT
/// scale no smaller than the requested fit box (used by thumbnails).
fn decode_jpeg_bgra(bytes: &[u8], fit: Option<(u32, u32)>) -> Result<RasterImage> {
    use zune_jpeg::JpegScale;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    const SCALES_SMALLEST_FIRST: [JpegScale; 7] = [
        JpegScale::Eighth,
        JpegScale::Quarter,
        JpegScale::ThreeEighths,
        JpegScale::Half,
        JpegScale::FiveEighths,
        JpegScale::ThreeQuarters,
        JpegScale::SevenEighths,
    ];

    enum PixelLayout {
        Bgra,
        Rgba,
        Rgb,
    }

    fn jpeg_decoder(
        bytes: &[u8],
        colorspace: ColorSpace,
    ) -> zune_jpeg::JpegDecoder<ZCursor<&[u8]>> {
        let options = DecoderOptions::default()
            .set_strict_mode(false)
            .set_max_width(usize::MAX)
            .set_max_height(usize::MAX)
            .jpeg_set_out_colorspace(colorspace);
        zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options)
    }

    let mut decoder = jpeg_decoder(bytes, ColorSpace::BGRA);
    decoder
        .decode_headers()
        .map_err(|err| anyhow!("JPEG 头部解析失败：{err:?}"))?;
    let input_colorspace = decoder.input_colorspace().unwrap_or(ColorSpace::YCbCr);
    let layout = match input_colorspace {
        ColorSpace::YCbCr => PixelLayout::Bgra,
        ColorSpace::RGB => {
            decoder = jpeg_decoder(bytes, ColorSpace::RGB);
            decoder
                .decode_headers()
                .map_err(|err| anyhow!("JPEG 头部解析失败：{err:?}"))?;
            PixelLayout::Rgb
        }
        _ => {
            decoder = jpeg_decoder(bytes, ColorSpace::RGBA);
            decoder
                .decode_headers()
                .map_err(|err| anyhow!("JPEG 头部解析失败：{err:?}"))?;
            PixelLayout::Rgba
        }
    };
    let (source_width, source_height) = decoder
        .dimensions()
        .ok_or_else(|| anyhow!("读取 JPEG 尺寸失败"))?;
    let (source_width, source_height) = (source_width as u32, source_height as u32);
    let orientation = decoder
        .exif()
        .and_then(|chunk| Orientation::from_exif_chunk(chunk))
        .unwrap_or(Orientation::NoTransforms);
    let swaps_axes = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    let (oriented_width, oriented_height) = if swaps_axes {
        (source_height, source_width)
    } else {
        (source_width, source_height)
    };

    let mut chosen_scale = None;
    let mut downsampled_from = None;
    if let Some((max_width, max_height)) = fit {
        let (target_width, target_height) =
            resample::fit_dimensions(oriented_width, oriented_height, max_width, max_height);
        if (target_width, target_height) != (oriented_width, oriented_height) {
            chosen_scale = SCALES_SMALLEST_FIRST.into_iter().find(|scale| {
                decoder.scaled_dimensions(*scale).is_some_and(|(w, h)| {
                    let (w, h) = if swaps_axes {
                        (h as u32, w as u32)
                    } else {
                        (w as u32, h as u32)
                    };
                    w >= target_width && h >= target_height
                })
            });
        }
    } else if oriented_width as u64 * oriented_height as u64 > MAX_DECODED_PIXELS {
        let scale = SCALES_SMALLEST_FIRST
            .into_iter()
            .rev()
            .find(|scale| {
                decoder
                    .scaled_dimensions(*scale)
                    .is_some_and(|(w, h)| w as u64 * h as u64 <= MAX_DECODED_PIXELS)
            })
            .unwrap_or(JpegScale::Eighth);
        chosen_scale = Some(scale);
        downsampled_from = Some((oriented_width, oriented_height));
    }

    let (width, height, buffer) = if let Some(scale) = chosen_scale {
        let (width, height) = decoder
            .scaled_dimensions(scale)
            .context("无法计算 JPEG 缩放尺寸")?;
        if (width as u64).saturating_mul(height as u64) > NON_JPEG_HARD_LIMIT {
            bail!("图片尺寸过大（{oriented_width}×{oriented_height}）");
        }
        let buffer_len = decoder
            .scaled_output_buffer_size(scale)
            .context("无法计算 JPEG 输出缓冲区")?;
        let mut buffer = vec![0u8; buffer_len];
        decoder
            .decode_scaled_into(scale, &mut buffer)
            .map_err(|err| anyhow!("JPEG 降采样解码失败：{err:?}"))?;
        (width as u32, height as u32, buffer)
    } else {
        if (source_width as u64).saturating_mul(source_height as u64) > NON_JPEG_HARD_LIMIT {
            bail!("图片尺寸过大（{oriented_width}×{oriented_height}）");
        }
        let buffer_len = decoder
            .output_buffer_size()
            .context("无法计算 JPEG 输出缓冲区")?;
        let mut buffer = vec![0u8; buffer_len];
        decoder
            .decode_into(&mut buffer)
            .map_err(|err| anyhow!("JPEG 解码失败：{err:?}"))?;
        (source_width, source_height, buffer)
    };

    let mut bgra = match layout {
        PixelLayout::Bgra => buffer,
        PixelLayout::Rgba => {
            let mut buffer = buffer;
            resample::swap_red_blue(&mut buffer);
            buffer
        }
        PixelLayout::Rgb => {
            let mut out = vec![0u8; width as usize * height as usize * 4];
            let src_pixels = buffer.as_chunks::<3>().0;
            let dst_pixels = out.as_chunks_mut::<4>().0;
            for (src, dst) in src_pixels.iter().zip(dst_pixels.iter_mut()) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
            out
        }
    };

    let (mut width, mut height) = (width, height);
    if orientation != Orientation::NoTransforms {
        // The buffer is already BGRA; orientation only moves pixels, so the
        // RgbaImage container can be used purely for its geometry transforms.
        let image = RgbaImage::from_raw(width, height, bgra)
            .ok_or_else(|| anyhow!("JPEG 像素缓冲区尺寸不符"))?;
        let mut dynamic = DynamicImage::ImageRgba8(image);
        dynamic.apply_orientation(orientation);
        let oriented = dynamic.into_rgba8();
        let dims = oriented.dimensions();
        width = dims.0;
        height = dims.1;
        bgra = oriented.into_raw();
    }
    Ok(RasterImage {
        width,
        height,
        bgra,
        downsampled_from,
    })
}

fn frame_to_raster(frame: Frame) -> Result<RasterImage> {
    let buffer = frame.into_buffer();
    let (width, height) = buffer.dimensions();
    let mut bgra = buffer.into_raw();
    resample::swap_red_blue(&mut bgra);
    Ok(RasterImage {
        width,
        height,
        bgra,
        downsampled_from: None,
    })
}

pub fn fit_pixel_budget(width: u32, height: u32, max_pixels: u64) -> (u32, u32) {
    let pixels = width as u64 * height as u64;
    if pixels <= max_pixels || pixels == 0 {
        return (width, height);
    }
    let ratio = (max_pixels as f64 / pixels as f64).sqrt();
    let mut target_width = ((width as f64 * ratio).floor() as u32).max(1);
    let mut target_height = ((height as f64 * ratio).floor() as u32).max(1);
    while target_width as u64 * target_height as u64 > max_pixels
        && (target_width > 1 || target_height > 1)
    {
        if target_width >= target_height {
            target_width -= 1;
        } else {
            target_height -= 1;
        }
    }
    (target_width.max(1), target_height.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Rgba, RgbaImage};

    fn png_bytes(color: [u8; 4]) -> Vec<u8> {
        let image = RgbaImage::from_pixel(2, 3, Rgba(color));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn gif_bytes(colors: &[[u8; 4]], delay_ms: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for color in colors {
                let frame = Frame::from_parts(
                    RgbaImage::from_pixel(2, 2, Rgba(*color)),
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay_ms, 1),
                );
                encoder.encode_frame(frame).unwrap();
            }
        }
        bytes
    }

    fn jpeg_bytes(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb(color));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgb8(image)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
            .unwrap();
        bytes
    }

    fn gray_jpeg_bytes(width: u32, height: u32, luma: u8) -> Vec<u8> {
        let image = image::GrayImage::from_pixel(width, height, image::Luma([luma]));
        let mut bytes = Vec::new();
        DynamicImage::ImageLuma8(image)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
            .unwrap();
        bytes
    }

    fn with_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());

        let mut app1 = Vec::new();
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);

        let mut out = Vec::with_capacity(jpeg.len() + app1.len() + 4);
        out.extend_from_slice(&jpeg[..2]);
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn decodes_png_to_bgra() {
        let decoded = decode_raster(&png_bytes([10, 20, 30, 255])).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 3));
        assert_eq!(decoded.bgra.len(), 2 * 3 * 4);
        assert_eq!(&decoded.bgra[0..4], &[30, 20, 10, 255]);
        assert!(decoded.downsampled_from.is_none());
    }

    #[test]
    fn decodes_jpeg_directly_to_bgra() {
        let decoded = decode_raster(&jpeg_bytes(32, 24, [200, 40, 60])).unwrap();
        assert_eq!((decoded.width, decoded.height), (32, 24));
        let pixel = &decoded.bgra[0..4];
        assert_eq!(pixel[3], 255);
        assert!(pixel[0] < 110, "blue channel should be low: {pixel:?}");
        assert!(pixel[1] < 100, "green channel should be low: {pixel:?}");
        assert!(pixel[2] > 150, "red channel should be high: {pixel:?}");
    }

    #[test]
    fn decodes_grayscale_and_exif_rotated_jpeg() {
        let gray = decode_raster(&gray_jpeg_bytes(24, 16, 128)).unwrap();
        assert_eq!((gray.width, gray.height), (24, 16));
        let pixel = &gray.bgra[0..4];
        assert_eq!(pixel[3], 255);
        assert!(
            pixel[0].abs_diff(128) <= 8
                && pixel[1].abs_diff(128) <= 8
                && pixel[2].abs_diff(128) <= 8,
            "expected mid gray: {pixel:?}"
        );

        let rotated = with_exif_orientation(&jpeg_bytes(32, 16, [200, 40, 60]), 6);
        let decoded = decode_raster(&rotated).unwrap();
        assert_eq!((decoded.width, decoded.height), (16, 32));
        let pixel = &decoded.bgra[0..4];
        assert_eq!(pixel[3], 255);
        assert!(pixel[2] > 150, "red channel should be high: {pixel:?}");
    }

    #[test]
    fn jpeg_fit_uses_reduced_scale() {
        let bytes = jpeg_bytes(256, 192, [120, 140, 160]);
        let thumb = decode_still_bytes_fit(&bytes, 64, 48).unwrap();
        assert_eq!((thumb.width, thumb.height), (64, 48));
        assert_eq!(thumb.bgra.len(), 64 * 48 * 4);
        assert_eq!(thumb.bgra[3], 255);
        assert!(thumb.downsampled_from.is_none());

        let small = jpeg_bytes(64, 48, [120, 140, 160]);
        let full = decode_still_bytes_fit(&small, 144, 96).unwrap();
        assert_eq!((full.width, full.height), (64, 48));

        let gray = gray_jpeg_bytes(256, 192, 128);
        let gray_thumb = decode_still_bytes_fit(&gray, 64, 48).unwrap();
        assert_eq!((gray_thumb.width, gray_thumb.height), (64, 48));
        assert_eq!(gray_thumb.bgra[3], 255);
    }

    #[test]
    fn non_jpeg_fit_scales_png_and_hdr_to_target_dimensions() {
        let image = RgbaImage::from_pixel(256, 128, Rgba([120, 140, 160, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let png_thumb = decode_still_bytes_fit(&png, 64, 48).unwrap();
        assert_eq!((png_thumb.width, png_thumb.height), (64, 32));
        assert_eq!(png_thumb.bgra.len(), 64 * 32 * 4);
        assert!(png_thumb.downsampled_from.is_none());

        let rgb = vec![image::Rgb([0.5_f32, 0.25, 0.125]); 64 * 32];
        let mut hdr = Vec::new();
        image::codecs::hdr::HdrEncoder::new(&mut hdr)
            .encode(&rgb, 64, 32)
            .unwrap();
        let hdr_thumb = decode_still_bytes_fit(&hdr, 32, 32).unwrap();
        assert_eq!((hdr_thumb.width, hdr_thumb.height), (32, 16));
        assert!(hdr_thumb.downsampled_from.is_none());
    }

    #[test]
    fn still_decode_budget_rejects_byte_heavy_images_before_hard_pixel_limit() {
        assert!(check_still_decode_budget(10000, 10000, 400_000_000).is_ok());
        assert!(check_still_decode_budget(12000, 12000, 576_000_000).is_err());
        assert!(
            check_still_decode_budget(14000, 13000, 14000 * 13000).is_err(),
            "pixel hard limit still applies to 1-byte-per-pixel images"
        );
    }

    #[test]
    fn rejects_unknown_bytes() {
        assert!(decode_raster(b"not an image").is_err());
    }

    #[test]
    fn animated_gif_decodes_all_frames_with_delays() {
        let bytes = gif_bytes(&[[255, 0, 0, 255], [0, 255, 0, 255]], 50);
        match decode_bytes(&bytes).unwrap() {
            DecodedFile::Animation(animation) => {
                assert_eq!(animation.frames.len(), 2);
                assert_eq!(animation.frames[0].delay_ms, 50);
                assert_eq!(&animation.frames[0].image.bgra[0..4], &[0, 0, 255, 255]);
                assert_eq!(&animation.frames[1].image.bgra[0..4], &[0, 255, 0, 255]);
            }
            _ => panic!("expected animation"),
        }
    }

    #[test]
    fn still_decode_takes_first_animated_frame() {
        let bytes = gif_bytes(&[[255, 0, 0, 255], [0, 255, 0, 255]], 50);
        let still = decode_still_bytes(&bytes).unwrap();
        assert_eq!(&still.bgra[0..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn single_frame_gif_is_static() {
        let bytes = gif_bytes(&[[255, 0, 0, 255]], 50);
        assert!(matches!(
            decode_bytes(&bytes).unwrap(),
            DecodedFile::Raster(_)
        ));
    }

    #[test]
    fn pixel_budget_preserves_aspect_and_limit() {
        let (w, h) = fit_pixel_budget(20000, 10000, 64 * 1024 * 1024);
        assert!(w as u64 * h as u64 <= 64 * 1024 * 1024);
        assert!((11000..=12000).contains(&w));
        assert!((w as f64 / h as f64 - 2.0).abs() < 0.01);
        assert_eq!(fit_pixel_budget(100, 100, 64 * 1024 * 1024), (100, 100));
    }

    #[test]
    fn detects_animation_candidates_from_headers() {
        let root = std::env::temp_dir().join(format!(
            "lumen-anim-candidate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();

        let mut webp = [0u8; 30];
        webp[0..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        webp[12..16].copy_from_slice(b"VP8X");
        webp[20] = 0x02;
        let animated_webp = root.join("anim.webp");
        fs::write(&animated_webp, webp).unwrap();
        webp[20] = 0;
        let still_webp = root.join("still.webp");
        fs::write(&still_webp, webp).unwrap();

        let mut apng = Vec::new();
        apng.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        apng.extend_from_slice(&13u32.to_be_bytes());
        apng.extend_from_slice(b"IHDR");
        apng.extend_from_slice(&[0u8; 13]);
        apng.extend_from_slice(&[0u8; 4]);
        apng.extend_from_slice(&8u32.to_be_bytes());
        apng.extend_from_slice(b"acTL");
        let apng_path = root.join("anim.png");
        fs::write(&apng_path, apng).unwrap();

        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IDAT");
        let png_path = root.join("still.png");
        fs::write(&png_path, png).unwrap();

        let gif = root.join("x.gif");
        fs::write(&gif, b"GIF89a").unwrap();
        let webm = root.join("x.webm");
        fs::write(&webm, b"").unwrap();
        let jpg = root.join("x.jpg");
        fs::write(&jpg, b"x").unwrap();

        assert!(is_animation_candidate(&animated_webp));
        assert!(!is_animation_candidate(&still_webp));
        assert!(is_animation_candidate(&apng_path));
        assert!(!is_animation_candidate(&png_path));
        assert!(is_animation_candidate(&gif));
        assert!(is_animation_candidate(&webm));
        assert!(!is_animation_candidate(&jpg));

        fs::remove_dir_all(&root).unwrap();
    }

    fn cur_png_bytes(png: &[u8], width: u8, height: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&[width, height, 0, 0]);
        bytes.extend_from_slice(&3u16.to_le_bytes());
        bytes.extend_from_slice(&5u16.to_le_bytes());
        bytes.extend_from_slice(&(png.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&22u32.to_le_bytes());
        bytes.extend_from_slice(png);
        bytes
    }

    #[test]
    fn decodes_netpbm_ppm_to_bgra() {
        let bytes = b"P3\n2 1\n255\n255 0 0 0 255 0\n";
        let raster = decode_still_bytes(bytes).unwrap();
        assert_eq!((raster.width, raster.height), (2, 1));
        assert_eq!(&raster.bgra[0..4], &[0, 0, 255, 255]);
        assert_eq!(&raster.bgra[4..8], &[0, 255, 0, 255]);
    }

    #[test]
    fn decodes_radiance_hdr_with_tone_mapping() {
        let pixels = [image::Rgb([1.0f32, 0.0, 0.0])];
        let mut bytes = Vec::new();
        image::codecs::hdr::HdrEncoder::new(&mut bytes)
            .encode(&pixels, 1, 1)
            .unwrap();
        assert_eq!(&bytes[0..10], b"#?RADIANCE");
        let raster = decode_still_bytes(&bytes).unwrap();
        assert_eq!((raster.width, raster.height), (1, 1));
        assert!(raster.bgra[2] > 150, "red channel: {:?}", raster.bgra);
        assert_eq!(raster.bgra[0], 0);
        assert_eq!(raster.bgra[3], 255);
        assert_eq!(tone_map_hdr(0.0), 0);
        assert!(tone_map_hdr(1.0) > tone_map_hdr(0.25));
        assert_eq!(tone_map_hdr(f32::INFINITY), 0);
    }

    #[test]
    fn decodes_cur_png_entry() {
        let bytes = cur_png_bytes(&png_bytes([10, 20, 30, 255]), 2, 3);
        let raster = decode_still_bytes(&bytes).unwrap();
        assert_eq!((raster.width, raster.height), (2, 3));
        assert_eq!(&raster.bgra[0..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn decodes_cur_bitmap_entry_with_hotspot() {
        let width = 8u32;
        let height = 8u32;
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&(width as i32).to_le_bytes());
        dib.extend_from_slice(&((height * 2) as i32).to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());
        dib.extend_from_slice(&(width * height * 4).to_le_bytes());
        dib.extend_from_slice(&[0u8; 16]);
        for _ in 0..(width * height) {
            dib.extend_from_slice(&[50, 100, 150, 255]);
        }
        for _ in 0..height {
            dib.extend_from_slice(&[0u8; 4]);
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&[width as u8, height as u8, 0, 0]);
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&3u16.to_le_bytes());
        bytes.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&22u32.to_le_bytes());
        bytes.extend_from_slice(&dib);
        let raster = decode_still_bytes(&bytes).unwrap();
        assert_eq!((raster.width, raster.height), (8, 8));
        assert_eq!(&raster.bgra[0..4], &[50, 100, 150, 255]);
    }
}
