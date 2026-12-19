use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use image::{ImageBuffer, Rgba, imageops::FilterType};

use super::decode::RasterImage;

pub const THUMB_MAX_WIDTH: u32 = 144;
pub const THUMB_MAX_HEIGHT: u32 = 96;

const MAGIC: &[u8; 4] = b"LUMT";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 13;

pub fn thumb_key(path: &Path, modified: Option<SystemTime>, len: u64) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash = fnv1a(hash, &[VERSION]);
    hash = fnv1a(hash, path.to_string_lossy().to_lowercase().as_bytes());
    hash = fnv1a(hash, &len.to_le_bytes());
    let mtime_nanos = modified
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    hash = fnv1a(hash, &mtime_nanos.to_le_bytes());
    hash = fnv1a(hash, &THUMB_MAX_WIDTH.to_le_bytes());
    hash = fnv1a(hash, &THUMB_MAX_HEIGHT.to_le_bytes());
    format!("{hash:016x}")
}

fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

pub fn default_cache_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(base) => PathBuf::from(base).join("lumen").join("thumbs"),
        None => std::env::temp_dir().join("lumen-thumbs"),
    }
}

pub fn cache_file(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join(format!("{key}.lumt"))
}

pub fn save_thumb(cache_dir: &Path, key: &str, data: &[u8]) {
    let _ = std::fs::create_dir_all(cache_dir);
    let path = cache_file(cache_dir, key);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, data).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn cache_stats(cache_dir: &Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return (0, 0);
    };
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "lumt")
            && let Ok(meta) = entry.metadata()
        {
            files += 1;
            bytes += meta.len();
        }
    }
    (files, bytes)
}

pub fn clear_cache(cache_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext == "lumt" || ext == "tmp")
            && std::fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

pub fn encode_thumb(width: u32, height: u32, bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + bgra.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(bgra);
    out
}

pub fn decode_thumb(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.len() < HEADER_LEN || &data[0..4] != MAGIC || data[4] != VERSION {
        return None;
    }
    let width = u32::from_le_bytes(data[5..9].try_into().ok()?);
    let height = u32::from_le_bytes(data[9..13].try_into().ok()?);
    let pixels = &data[HEADER_LEN..];
    if width == 0
        || height == 0
        || pixels.len() != width as usize * height as usize * 4
    {
        return None;
    }
    Some((width, height, pixels.to_vec()))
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

/// Downscales BGRA8 pixels without caring about channel order.
pub fn resize_bgra(
    bgra: Vec<u8>,
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> Result<RasterImage> {
    let expected = width as usize * height as usize * 4;
    if bgra.len() != expected {
        bail!("像素缓冲区尺寸不符");
    }
    let (target_width, target_height) = fit_dimensions(width, height, max_width, max_height);
    if target_width == width && target_height == height {
        return Ok(RasterImage {
            width,
            height,
            bgra,
            downsampled_from: None,
        });
    }
    let buffer: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(width, height, bgra)
        .ok_or_else(|| anyhow::anyhow!("像素缓冲区尺寸不符"))?;
    let resized =
        image::imageops::resize(&buffer, target_width, target_height, FilterType::Triangle);
    Ok(RasterImage {
        width: target_width,
        height: target_height,
        bgra: resized.into_raw(),
        downsampled_from: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn thumb_key_changes_with_metadata() {
        let path = Path::new("C:/photos/a.jpg");
        let base = thumb_key(path, None, 100);
        assert_eq!(base, thumb_key(path, None, 100));
        assert_ne!(base, thumb_key(path, None, 101));
        let modified = UNIX_EPOCH + Duration::from_secs(5);
        assert_ne!(base, thumb_key(path, Some(modified), 100));
        assert_eq!(
            thumb_key(Path::new("C:/photos/A.JPG"), None, 100),
            base,
            "path matching is case-insensitive"
        );
        assert_ne!(thumb_key(Path::new("C:/photos/b.jpg"), None, 100), base);
    }

    #[test]
    fn thumb_roundtrip_and_corruption_checks() {
        let pixels = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        let data = encode_thumb(2, 1, &pixels);
        let (width, height, decoded) = decode_thumb(&data).unwrap();
        assert_eq!((width, height), (2, 1));
        assert_eq!(decoded, pixels);

        assert!(decode_thumb(&data[..HEADER_LEN - 1]).is_none());
        let mut bad = data.clone();
        bad[0] = b'X';
        assert!(decode_thumb(&bad).is_none());
        bad = data.clone();
        bad.push(0);
        assert!(decode_thumb(&bad).is_none());
    }

    #[test]
    fn fit_dimensions_preserves_aspect_and_never_upscales() {
        assert_eq!(fit_dimensions(4032, 3024, 144, 96), (128, 96));
        assert_eq!(fit_dimensions(3024, 4032, 144, 96), (72, 96));
        assert_eq!(fit_dimensions(32, 32, 144, 96), (32, 32));
    }

    #[test]
    fn resize_bgra_produces_scaled_pixels() {
        let pixels = vec![10u8; 4 * 4 * 4];
        let thumb = resize_bgra(pixels.clone(), 4, 4, 2, 2).unwrap();
        assert_eq!((thumb.width, thumb.height), (2, 2));
        assert_eq!(thumb.bgra.len(), 2 * 2 * 4);
        assert!(thumb.bgra.iter().all(|&byte| byte == 10));
        assert!(resize_bgra(pixels.clone(), 4, 4, 4, 4).unwrap().bgra == pixels);
        assert!(resize_bgra(pixels[..3].to_vec(), 4, 4, 2, 2).is_err());
    }
}
