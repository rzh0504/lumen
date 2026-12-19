use std::fs;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use image::{DynamicImage, ImageDecoder};

use super::formats;

pub enum DecodedFile {
    Raster(RasterImage),
    Svg(Vec<u8>),
}

pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    /// BGRA8 pixels, ready for GPU upload.
    pub bgra: Vec<u8>,
}

pub fn decode_file(path: &Path) -> Result<DecodedFile> {
    let bytes = fs::read(path).with_context(|| format!("读取文件失败：{}", path.display()))?;
    if formats::is_svg(path) {
        return Ok(DecodedFile::Svg(bytes));
    }
    decode_raster(&bytes).map(DecodedFile::Raster)
}

pub fn decode_raster(bytes: &[u8]) -> Result<RasterImage> {
    let format = image::guess_format(bytes).map_err(|_| anyhow!("无法识别的图片格式"))?;
    let mut decoder = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .context("创建解码器失败")?;
    let orientation = decoder.orientation().context("读取方向信息失败")?;
    let mut image = DynamicImage::from_decoder(decoder).context("解码图片失败")?;
    image.apply_orientation(orientation);

    let mut rgba = image.into_rgba8();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let (width, height) = rgba.dimensions();
    Ok(RasterImage {
        width,
        height,
        bgra: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(color: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(2, 3, image::Rgba(color));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn decodes_png_to_bgra() {
        let decoded = decode_raster(&png_bytes([10, 20, 30, 255])).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 3));
        assert_eq!(decoded.bgra.len(), 2 * 3 * 4);
        assert_eq!(&decoded.bgra[0..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn rejects_unknown_bytes() {
        assert!(decode_raster(b"not an image").is_err());
    }
}
