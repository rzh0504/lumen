use std::path::Path;

use anyhow::{Context, Result, bail};
use image::{ExtendedColorType, ImageEncoder};

use super::resample;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OutputFormat {
    Original,
    Jpeg,
    Png,
    WebP,
    Bmp,
}

impl OutputFormat {
    pub const ALL: [OutputFormat; 5] = [
        OutputFormat::Original,
        OutputFormat::Jpeg,
        OutputFormat::Png,
        OutputFormat::WebP,
        OutputFormat::Bmp,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OutputFormat::Original => "原格式",
            OutputFormat::Jpeg => "JPEG",
            OutputFormat::Png => "PNG",
            OutputFormat::WebP => "WebP",
            OutputFormat::Bmp => "BMP",
        }
    }

    /// File extension (without the dot) written for this output choice.
    pub fn extension(self, source: &Path) -> String {
        match self {
            OutputFormat::Original => source
                .extension()
                .map(|ext| ext.to_string_lossy().into_owned())
                .filter(|ext| !ext.is_empty())
                .unwrap_or_else(|| "bin".into()),
            OutputFormat::Jpeg => "jpg".into(),
            OutputFormat::Png => "png".into(),
            OutputFormat::WebP => "webp".into(),
            OutputFormat::Bmp => "bmp".into(),
        }
    }

    pub fn supports_quality(self) -> bool {
        matches!(self, OutputFormat::Jpeg)
    }

    pub fn uses_fill(self) -> bool {
        matches!(self, OutputFormat::Jpeg | OutputFormat::Bmp)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PngCompression {
    Fast,
    #[default]
    Standard,
    Best,
}

impl PngCompression {
    pub fn label(self) -> &'static str {
        match self {
            PngCompression::Fast => "最快",
            PngCompression::Standard => "标准",
            PngCompression::Best => "最小",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FillColor {
    #[default]
    White,
    Black,
}

impl FillColor {
    pub fn label(self) -> &'static str {
        match self {
            FillColor::White => "白色",
            FillColor::Black => "黑色",
        }
    }

    fn rgb(self) -> [u8; 3] {
        match self {
            FillColor::White => [255, 255, 255],
            FillColor::Black => [0, 0, 0],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EncodeOptions {
    pub format: OutputFormat,
    pub quality: u8,
    pub png_compression: PngCompression,
    pub fill: FillColor,
}

/// Encodes the first frame of a BGRA8 buffer into `options.format`.
pub fn encode_bgra(
    width: u32,
    height: u32,
    bgra: &[u8],
    options: EncodeOptions,
) -> Result<Vec<u8>> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || bgra.len() != expected {
        bail!("像素缓冲区尺寸不符");
    }
    match options.format {
        OutputFormat::Original => bail!("原格式不重新编码"),
        OutputFormat::Jpeg => {
            let rgb = flatten_to_rgb(bgra, options.fill.rgb());
            let mut out = Vec::new();
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut out,
                options.quality.clamp(1, 100),
            );
            encoder
                .encode(&rgb, width, height, ExtendedColorType::Rgb8)
                .context("JPEG 编码失败")?;
            Ok(out)
        }
        OutputFormat::Png => {
            let (data, color) = pack_with_alpha(bgra);
            let compression = match options.png_compression {
                PngCompression::Fast => image::codecs::png::CompressionType::Fast,
                PngCompression::Standard => image::codecs::png::CompressionType::Default,
                PngCompression::Best => image::codecs::png::CompressionType::Best,
            };
            let mut out = Vec::new();
            image::codecs::png::PngEncoder::new_with_quality(
                &mut out,
                compression,
                image::codecs::png::FilterType::Adaptive,
            )
            .write_image(&data, width, height, color)
            .context("PNG 编码失败")?;
            Ok(out)
        }
        OutputFormat::WebP => {
            let (data, color) = pack_with_alpha(bgra);
            let mut out = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut out)
                .write_image(&data, width, height, color)
                .context("WebP 编码失败")?;
            Ok(out)
        }
        OutputFormat::Bmp => {
            let rgb = flatten_to_rgb(bgra, options.fill.rgb());
            let mut out = Vec::new();
            image::codecs::bmp::BmpEncoder::new(&mut out)
                .encode(&rgb, width, height, ExtendedColorType::Rgb8)
                .context("BMP 编码失败")?;
            Ok(out)
        }
    }
}

fn flatten_to_rgb(bgra: &[u8], fill: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgra.len() / 4 * 3);
    for pixel in bgra.as_chunks::<4>().0 {
        let alpha = pixel[3] as u32;
        let inverse = 255 - alpha;
        for (channel, fill_channel) in [pixel[2], pixel[1], pixel[0]].into_iter().zip(fill) {
            out.push(((channel as u32 * alpha + fill_channel as u32 * inverse + 127) / 255) as u8);
        }
    }
    out
}

fn pack_with_alpha(bgra: &[u8]) -> (Vec<u8>, ExtendedColorType) {
    let opaque = bgra.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255);
    if opaque {
        let mut out = Vec::with_capacity(bgra.len() / 4 * 3);
        for pixel in bgra.as_chunks::<4>().0 {
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        (out, ExtendedColorType::Rgb8)
    } else {
        let mut out = bgra.to_vec();
        resample::swap_red_blue(&mut out);
        (out, ExtendedColorType::Rgba8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(format: OutputFormat, quality: u8, fill: FillColor) -> EncodeOptions {
        EncodeOptions {
            format,
            quality,
            png_compression: PngCompression::Standard,
            fill,
        }
    }

    fn gradient(width: u32, height: u32) -> Vec<u8> {
        let mut bgra = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let noise = (x.wrapping_mul(37) ^ y.wrapping_mul(91)) as u8;
                bgra.extend_from_slice(&[x as u8, y as u8, noise, 255]);
            }
        }
        bgra
    }

    #[test]
    fn jpeg_quality_changes_output_size() {
        let pixels = gradient(64, 64);
        let high = encode_bgra(
            64,
            64,
            &pixels,
            options(OutputFormat::Jpeg, 95, FillColor::White),
        )
        .unwrap();
        let low = encode_bgra(
            64,
            64,
            &pixels,
            options(OutputFormat::Jpeg, 30, FillColor::White),
        )
        .unwrap();
        assert_eq!(&high[0..2], &[0xFF, 0xD8]);
        assert!(high.len() > low.len());
        let decoded = image::load_from_memory(&high).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
    }

    #[test]
    fn jpeg_composites_transparency_over_fill_color() {
        // 8x8 fully transparent pixels.
        let pixels = vec![0u8; 8 * 8 * 4];
        let white = encode_bgra(
            8,
            8,
            &pixels,
            options(OutputFormat::Jpeg, 100, FillColor::White),
        )
        .unwrap();
        let black = encode_bgra(
            8,
            8,
            &pixels,
            options(OutputFormat::Jpeg, 100, FillColor::Black),
        )
        .unwrap();
        let white_px = image::load_from_memory(&white)
            .unwrap()
            .to_rgb8()
            .get_pixel(4, 4)
            .0;
        let black_px = image::load_from_memory(&black)
            .unwrap()
            .to_rgb8()
            .get_pixel(4, 4)
            .0;
        assert!(white_px.iter().all(|channel| *channel > 240));
        assert!(black_px.iter().all(|channel| *channel < 15));
    }

    #[test]
    fn png_roundtrips_alpha_and_picks_color_type() {
        let opaque = [0u8, 0, 255, 255, 0, 255, 0, 255];
        let png = encode_bgra(
            2,
            1,
            &opaque,
            options(OutputFormat::Png, 90, FillColor::White),
        )
        .unwrap();
        assert_eq!(&png[1..4], b"PNG");
        // IHDR: width(4) height(4) bit depth(1) color type(1) at offset 24..26.
        assert_eq!(png[25], 2, "opaque PNG should use RGB color type");

        let alpha = [0u8, 0, 255, 255, 255, 0, 0, 128];
        let png = encode_bgra(
            2,
            1,
            &alpha,
            options(OutputFormat::Png, 90, FillColor::White),
        )
        .unwrap();
        assert_eq!(png[25], 6, "transparent PNG should use RGBA color type");
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 0, 255, 128]);
    }

    #[test]
    fn webp_is_lossless_and_keeps_alpha() {
        let pixels = [0u8, 0, 255, 255, 255, 0, 0, 128];
        let webp = encode_bgra(
            2,
            1,
            &pixels,
            options(OutputFormat::WebP, 90, FillColor::White),
        )
        .unwrap();
        assert_eq!(&webp[0..4], b"RIFF");
        let decoded = image::load_from_memory(&webp).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 0, 255, 128]);
    }

    #[test]
    fn bmp_composites_transparency_over_fill_color() {
        let pixels = [0u8, 0, 255, 255, 255, 0, 0, 0];
        let bmp = encode_bgra(
            2,
            1,
            &pixels,
            options(OutputFormat::Bmp, 90, FillColor::Black),
        )
        .unwrap();
        assert_eq!(&bmp[0..2], b"BM");
        let decoded = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp)
            .unwrap()
            .to_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 0, 0]);
    }

    #[test]
    fn rejects_invalid_pixels_and_original_format() {
        let options = options(OutputFormat::Png, 90, FillColor::White);
        assert!(encode_bgra(2, 2, &[0u8; 12], options).is_err());
        assert!(
            encode_bgra(
                1,
                1,
                &[0u8; 4],
                EncodeOptions {
                    format: OutputFormat::Original,
                    ..options
                }
            )
            .is_err()
        );
    }

    #[test]
    fn extensions_and_capabilities() {
        let source = Path::new("C:/pics/photo.PNG");
        assert_eq!(OutputFormat::Original.extension(source), "PNG");
        assert_eq!(OutputFormat::Jpeg.extension(source), "jpg");
        assert_eq!(OutputFormat::Png.extension(source), "png");
        assert_eq!(OutputFormat::WebP.extension(source), "webp");
        assert_eq!(OutputFormat::Bmp.extension(source), "bmp");
        assert!(OutputFormat::Jpeg.supports_quality());
        assert!(!OutputFormat::Png.supports_quality());
        assert!(OutputFormat::Bmp.uses_fill());
        assert!(!OutputFormat::Png.uses_fill());
    }
}
