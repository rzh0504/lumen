use std::fs;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, RgbImage, Frames,
    imageops::FilterType,
};

use super::formats;

/// Images above this many pixels are decoded downscaled to keep memory bounded.
pub const MAX_DECODED_PIXELS: u64 = 64 * 1024 * 1024;
const NON_JPEG_HARD_LIMIT: u64 = 160 * 1024 * 1024;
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
    let mut frames = super::webm::decode_frames(path, max_frames)?;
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
    let format = image::guess_format(bytes).map_err(|_| anyhow!("无法识别的图片格式"))?;
    if let Some(animation) = decode_animation(bytes, format)? {
        return Ok(DecodedFile::Animation(animation));
    }
    decode_still_with_format(bytes, format).map(DecodedFile::Raster)
}

pub fn decode_still_bytes(bytes: &[u8]) -> Result<RasterImage> {
    let format = image::guess_format(bytes).map_err(|_| anyhow!("无法识别的图片格式"))?;
    decode_still_with_format(bytes, format)
}

pub fn decode_raster(bytes: &[u8]) -> Result<RasterImage> {
    decode_still_bytes(bytes)
}

fn decode_animation(bytes: &[u8], format: ImageFormat) -> Result<Option<Animation>> {
    match format {
        ImageFormat::Gif => {
            let decoder = GifDecoder::new(Cursor::new(bytes)).context("创建 GIF 解码器失败")?;
            collect_animation(decoder.into_frames())
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes)).context("创建 WebP 解码器失败")?;
            if decoder.has_animation() {
                collect_animation(decoder.into_frames())
            } else {
                Ok(None)
            }
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes)).context("创建 PNG 解码器失败")?;
            if decoder.is_apng().context("读取 APNG 信息失败")? {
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
        let frame_bytes = width as usize * height as usize * 4;
        if collected.len() >= MAX_ANIMATION_FRAMES
            || total_bytes.saturating_add(frame_bytes) > MAX_ANIMATION_BYTES
        {
            return Ok(None);
        }
        total_bytes += frame_bytes;
        let mut bgra = buffer.into_raw();
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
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
    match format {
        ImageFormat::Gif => {
            let decoder = GifDecoder::new(Cursor::new(bytes))?;
            if let Some(frame) = decoder.into_frames().next() {
                return frame_to_raster(frame.context("解码 GIF 帧失败")?);
            }
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation()
                && let Some(frame) = decoder.into_frames().next()
            {
                return frame_to_raster(frame.context("解码 WebP 帧失败")?);
            }
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes))?;
            if decoder.is_apng()?
                && let Some(frame) = decoder.apng()?.into_frames().next()
            {
                return frame_to_raster(frame.context("解码 APNG 帧失败")?);
            }
        }
        ImageFormat::Jpeg => {
            if let Some(raster) = decode_jpeg_if_huge(bytes)? {
                return Ok(raster);
            }
        }
        _ => {}
    }

    let (width, height) = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .context("读取图片尺寸失败")?;
    let pixels = width as u64 * height as u64;
    if format != ImageFormat::Jpeg && pixels > NON_JPEG_HARD_LIMIT {
        bail!("图片尺寸过大（{width}×{height}）");
    }

    let mut decoder = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .context("创建解码器失败")?;
    let orientation = decoder.orientation().context("读取方向信息失败")?;
    let mut image = DynamicImage::from_decoder(decoder).context("解码图片失败")?;
    image.apply_orientation(orientation);

    let mut downsampled_from = None;
    if format != ImageFormat::Jpeg && pixels > MAX_DECODED_PIXELS {
        let oriented_width = image.width();
        let oriented_height = image.height();
        let (target_width, target_height) =
            fit_pixel_budget(oriented_width, oriented_height, MAX_DECODED_PIXELS);
        if (target_width, target_height) != (oriented_width, oriented_height) {
            image = image.resize_exact(target_width, target_height, FilterType::Triangle);
            downsampled_from = Some((oriented_width, oriented_height));
        }
    }

    let mut rgba = image.into_rgba8();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let (width, height) = rgba.dimensions();
    Ok(RasterImage {
        width,
        height,
        bgra: rgba.into_raw(),
        downsampled_from,
    })
}

/// Decodes oversized JPEGs with reduced-IDCT scaling instead of allocating the full frame.
fn decode_jpeg_if_huge(bytes: &[u8]) -> Result<Option<RasterImage>> {
    use zune_jpeg::JpegScale;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    let (width, height) = image::ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg)
        .into_dimensions()
        .context("读取 JPEG 尺寸失败")?;
    if width as u64 * height as u64 <= MAX_DECODED_PIXELS {
        return Ok(None);
    }

    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder
        .decode_headers()
        .map_err(|err| anyhow!("JPEG 头部解析失败：{err:?}"))?;
    let orientation = decoder
        .exif()
        .and_then(|chunk| Orientation::from_exif_chunk(chunk))
        .unwrap_or(Orientation::NoTransforms);

    const SCALES: [JpegScale; 7] = [
        JpegScale::SevenEighths,
        JpegScale::ThreeQuarters,
        JpegScale::FiveEighths,
        JpegScale::Half,
        JpegScale::ThreeEighths,
        JpegScale::Quarter,
        JpegScale::Eighth,
    ];
    let scale = SCALES
        .into_iter()
        .find(|scale| {
            decoder
                .scaled_dimensions(*scale)
                .is_some_and(|(w, h)| w as u64 * h as u64 <= MAX_DECODED_PIXELS)
        })
        .unwrap_or(JpegScale::Eighth);
    let (scaled_width, scaled_height) = decoder
        .scaled_dimensions(scale)
        .context("无法计算 JPEG 缩放尺寸")?;
    let buffer_len = decoder
        .scaled_output_buffer_size(scale)
        .context("无法计算 JPEG 输出缓冲区")?;
    let mut buffer = vec![0u8; buffer_len];
    decoder
        .decode_scaled_into(scale, &mut buffer)
        .map_err(|err| anyhow!("JPEG 降采样解码失败：{err:?}"))?;

    let rgb = RgbImage::from_raw(scaled_width as u32, scaled_height as u32, buffer)
        .ok_or_else(|| anyhow!("JPEG 像素缓冲区尺寸不符"))?;
    let mut dynamic = DynamicImage::ImageRgb8(rgb);
    dynamic.apply_orientation(orientation);
    let swaps_axes = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    let (source_width, source_height) = if swaps_axes {
        (height, width)
    } else {
        (width, height)
    };
    let mut rgba = dynamic.into_rgba8();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let (out_width, out_height) = rgba.dimensions();
    Ok(Some(RasterImage {
        width: out_width,
        height: out_height,
        bgra: rgba.into_raw(),
        downsampled_from: Some((source_width, source_height)),
    }))
}

fn frame_to_raster(frame: Frame) -> Result<RasterImage> {
    let buffer = frame.into_buffer();
    let (width, height) = buffer.dimensions();
    let mut bgra = buffer.into_raw();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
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

    #[test]
    fn decodes_png_to_bgra() {
        let decoded = decode_raster(&png_bytes([10, 20, 30, 255])).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 3));
        assert_eq!(decoded.bgra.len(), 2 * 3 * 4);
        assert_eq!(&decoded.bgra[0..4], &[30, 20, 10, 255]);
        assert!(decoded.downsampled_from.is_none());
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
}
