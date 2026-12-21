use anyhow::{Result, bail};

/// Swaps red and blue channels of a 4-byte-per-pixel buffer in place.
pub fn swap_red_blue(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

pub fn fit_dimensions(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let scale = (max_width as f64 / width as f64)
        .min(max_height as f64 / height as f64)
        .min(1.0);
    let target_width = ((width as f64 * scale).round() as u32).max(1);
    let target_height = ((height as f64 * scale).round() as u32).max(1);
    (target_width, target_height)
}

/// Area-averaged downscale for BGRA8 buffers; never upscales.
pub fn area_downscale_bgra(
    bgra: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> Result<(u32, u32, Vec<u8>)> {
    if width == 0 || height == 0 {
        bail!("图片尺寸无效");
    }
    let expected = width as usize * height as usize * 4;
    if bgra.len() != expected {
        bail!("像素缓冲区尺寸不符");
    }
    let (target_width, target_height) = fit_dimensions(width, height, max_width, max_height);
    if target_width == width && target_height == height {
        return Ok((width, height, bgra.to_vec()));
    }

    let src_width = width as usize;
    let src_height = height as usize;
    let dst_width = target_width as usize;
    let dst_height = target_height as usize;
    let mut out = vec![0u8; dst_width * dst_height * 4];
    for dst_y in 0..dst_height {
        let src_y0 = dst_y * src_height / dst_height;
        let src_y1 = (((dst_y + 1) * src_height).div_ceil(dst_height))
            .max(src_y0 + 1)
            .min(src_height);
        for dst_x in 0..dst_width {
            let src_x0 = dst_x * src_width / dst_width;
            let src_x1 = (((dst_x + 1) * src_width).div_ceil(dst_width))
                .max(src_x0 + 1)
                .min(src_width);
            let count = ((src_x1 - src_x0) * (src_y1 - src_y0)) as u32;
            let (mut b, mut g, mut r, mut a) = (0u32, 0u32, 0u32, 0u32);
            for y in src_y0..src_y1 {
                let row = (y * src_width) * 4;
                for x in src_x0..src_x1 {
                    let index = row + x * 4;
                    b += bgra[index] as u32;
                    g += bgra[index + 1] as u32;
                    r += bgra[index + 2] as u32;
                    a += bgra[index + 3] as u32;
                }
            }
            let half = count / 2;
            let index = (dst_y * dst_width + dst_x) * 4;
            out[index] = ((b + half) / count) as u8;
            out[index + 1] = ((g + half) / count) as u8;
            out[index + 2] = ((r + half) / count) as u8;
            out[index + 3] = ((a + half) / count) as u8;
        }
    }
    Ok((target_width, target_height, out))
}

/// Copies a BGRA8 sub-rectangle out of a larger buffer.
pub fn crop_bgra(
    bgra: &[u8],
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    crop_width: u32,
    crop_height: u32,
) -> Result<Vec<u8>> {
    let expected = width as usize * height as usize * 4;
    if bgra.len() != expected {
        bail!("像素缓冲区尺寸不符");
    }
    if crop_width == 0
        || crop_height == 0
        || x.checked_add(crop_width).is_none_or(|end| end > width)
        || y.checked_add(crop_height).is_none_or(|end| end > height)
    {
        bail!("裁剪区域无效");
    }
    let row_bytes = crop_width as usize * 4;
    let mut out = vec![0u8; row_bytes * crop_height as usize];
    for row in 0..crop_height as usize {
        let src_start = ((y as usize + row) * width as usize + x as usize) * 4;
        let dst_start = row * row_bytes;
        out[dst_start..dst_start + row_bytes]
            .copy_from_slice(&bgra[src_start..src_start + row_bytes]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_bgra_extracts_sub_rectangle() {
        let mut pixels = vec![0u8; 3 * 2 * 4];
        for index in 0..6 {
            pixels[index * 4] = index as u8;
        }
        let cropped = crop_bgra(&pixels, 3, 2, 1, 1, 2, 1).unwrap();
        assert_eq!(cropped.len(), 2 * 4);
        assert_eq!(&cropped[0..4], &[4, 0, 0, 0]);
        assert_eq!(&cropped[4..8], &[5, 0, 0, 0]);
        assert!(crop_bgra(&pixels, 3, 2, 2, 0, 2, 1).is_err());
        assert!(crop_bgra(&pixels, 3, 2, 0, 0, 0, 1).is_err());
        assert!(crop_bgra(&pixels[..7], 3, 2, 0, 0, 1, 1).is_err());
    }

    #[test]
    fn fit_dimensions_preserves_aspect_and_never_upscales() {
        assert_eq!(fit_dimensions(6000, 4000, 2560, 2560), (2560, 1707));
        assert_eq!(fit_dimensions(4000, 6000, 2560, 2560), (1707, 2560));
        assert_eq!(fit_dimensions(100, 80, 2560, 2560), (100, 80));
        assert_eq!(fit_dimensions(4032, 3024, 144, 96), (128, 96));
        assert_eq!(fit_dimensions(3024, 4032, 144, 96), (72, 96));
        assert_eq!(fit_dimensions(32, 32, 144, 96), (32, 32));
    }

    #[test]
    fn area_downscale_averages_source_blocks() {
        let pixels = vec![
            0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150,
        ];
        let (width, height, out) = area_downscale_bgra(&pixels, 2, 2, 1, 1).unwrap();
        assert_eq!((width, height), (1, 1));
        assert_eq!(out, vec![60, 70, 80, 90]);
    }

    #[test]
    fn area_downscale_keeps_small_images_and_rejects_bad_buffers() {
        let pixels = vec![1u8; 4 * 3 * 4];
        let (width, height, out) = area_downscale_bgra(&pixels, 4, 3, 100, 100).unwrap();
        assert_eq!((width, height), (4, 3));
        assert_eq!(out, pixels);
        assert!(area_downscale_bgra(&pixels[..6], 4, 3, 2, 2).is_err());
        assert!(area_downscale_bgra(&[], 0, 0, 2, 2).is_err());
    }
}
