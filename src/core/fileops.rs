use std::fs::File;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::resample;

const BITMAPINFOHEADER_SIZE: usize = 40;

fn check_bgra(width: u32, height: u32, bgra: &[u8]) -> Result<usize> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || bgra.len() != expected {
        bail!("像素缓冲区尺寸不符");
    }
    Ok(expected)
}

fn bgra_to_rgba(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>> {
    check_bgra(width, height, bgra)?;
    let mut rgba = bgra.to_vec();
    resample::swap_red_blue(&mut rgba);
    Ok(rgba)
}

/// Builds a CF_DIB payload (BITMAPINFOHEADER + bottom-up 32-bit BGRA pixels).
pub fn clipboard_dib(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>> {
    let expected = check_bgra(width, height, bgra)?;
    if width > i32::MAX as u32 || height > i32::MAX as u32 {
        bail!("图片尺寸超出剪贴板位图限制");
    }
    let mut out = Vec::with_capacity(BITMAPINFOHEADER_SIZE + expected);
    out.extend_from_slice(&(BITMAPINFOHEADER_SIZE as u32).to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(expected as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    let row = width as usize * 4;
    for y in (0..height as usize).rev() {
        out.extend_from_slice(&bgra[y * row..(y + 1) * row]);
    }
    Ok(out)
}

/// Encodes bottom-up-agnostic BGRA pixels as PNG with straight alpha.
pub fn clipboard_png(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>> {
    let rgba = bgra_to_rgba(width, height, bgra)?;
    let image = image::RgbaImage::from_raw(width, height, rgba).context("像素缓冲区尺寸不符")?;
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .context("PNG 编码失败")?;
    Ok(out)
}

/// Flattens BGRA over black and encodes a BMP for SPI_SETDESKWALLPAPER.
pub fn wallpaper_bmp(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>> {
    let expected = check_bgra(width, height, bgra)?;
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for pixel in bgra[..expected].as_chunks::<4>().0 {
        let alpha = pixel[3] as u16;
        rgb.extend_from_slice(&[
            (pixel[2] as u16 * alpha / 255) as u8,
            (pixel[1] as u16 * alpha / 255) as u8,
            (pixel[0] as u16 * alpha / 255) as u8,
        ]);
    }
    let image = image::RgbImage::from_raw(width, height, rgb).context("像素缓冲区尺寸不符")?;
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Bmp)
        .context("BMP 编码失败")?;
    Ok(out)
}

/// Atomically writes bytes through a temporary file in the destination directory.
pub fn atomic_write(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    atomic_write_with(path, replace, |file| file.write_all(data))
}

fn atomic_write_with(
    path: &Path,
    replace: bool,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("创建目标文件夹失败：{}", parent.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("创建临时文件失败：{}", parent.display()))?;
    write(temp.as_file_mut())
        .with_context(|| format!("写入临时文件失败：{}", temp.path().display()))?;
    persist_temp(temp, path, replace)
}

pub fn atomic_copy(source: &Path, destination: &Path, replace: bool) -> Result<()> {
    atomic_write_with(destination, replace, |output| {
        let mut input = File::open(source)?;
        std::io::copy(&mut input, output)?;
        Ok(())
    })
}

fn persist_temp(temp: tempfile::NamedTempFile, destination: &Path, replace: bool) -> Result<()> {
    if replace {
        temp.persist(destination)
            .map(|_| ())
            .map_err(|err| err.error)
            .with_context(|| format!("替换目标文件失败：{}", destination.display()))
    } else {
        temp.persist_noclobber(destination)
            .map(|_| ())
            .map_err(|err| err.error)
            .with_context(|| format!("目标文件已存在或无法创建：{}", destination.display()))
    }
}

/// Case-insensitive path comparison used for Windows path identity checks.
pub fn same_path_ignore_case(a: &Path, b: &Path) -> bool {
    let normalize = |path: &Path| {
        let mut s = path.to_string_lossy().replace('/', "\\").to_lowercase();
        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }
        s
    };
    normalize(a) == normalize(b)
}

const RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validates a file stem (name without extension) for Windows rename rules.
pub fn rename_stem_error(stem: &str) -> Option<&'static str> {
    if stem.is_empty() {
        return Some("文件名不能为空");
    }
    if stem.chars().any(|ch| {
        ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        return Some("文件名包含无效字符");
    }
    if stem.ends_with('.') || stem.ends_with(' ') {
        return Some("文件名不能以句点或空格结尾");
    }
    let base = stem.split('.').next().unwrap_or(stem).trim_end();
    if RESERVED_STEMS
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(base))
    {
        return Some("文件名是系统保留名称");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_dib_writes_header_and_bottom_up_rows() {
        // 2x2 BGRA: top row red/green, bottom row blue/white.
        let top = [0u8, 0, 255, 255, 0, 255, 0, 255];
        let bottom = [255u8, 0, 0, 255, 255, 255, 255, 255];
        let mut pixels = Vec::new();
        pixels.extend_from_slice(&top);
        pixels.extend_from_slice(&bottom);
        let dib = clipboard_dib(2, 2, &pixels).unwrap();
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[12..14].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(dib[16..20].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(dib[20..24].try_into().unwrap()), 16);
        assert_eq!(&dib[40..48], &bottom);
        assert_eq!(&dib[48..56], &top);
    }

    #[test]
    fn clipboard_dib_rejects_mismatched_buffer() {
        assert!(clipboard_dib(2, 2, &[0u8; 12]).is_err());
        assert!(clipboard_dib(0, 2, &[]).is_err());
    }

    #[test]
    fn clipboard_png_encodes_straight_alpha() {
        // 2x1 BGRA: opaque red, half-transparent blue.
        let pixels = [0u8, 0, 255, 255, 255, 0, 0, 128];
        let png = clipboard_png(2, 1, &pixels).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 0, 255, 128]);
    }

    #[test]
    fn atomic_write_creates_and_replaces_only_when_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("output.dat");

        atomic_write(&destination, b"first", false).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"first");
        assert!(atomic_write(&destination, b"blocked", false).is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), b"first");

        atomic_write(&destination, b"replacement", true).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"replacement");
    }

    #[test]
    fn atomic_copy_preserves_source_and_obeys_overwrite_policy() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.dat");
        let destination = dir.path().join("destination.dat");
        std::fs::write(&source, b"source bytes").unwrap();
        std::fs::write(&destination, b"existing bytes").unwrap();

        assert!(atomic_copy(&source, &destination, false).is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), b"existing bytes");
        atomic_copy(&source, &destination, true).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"source bytes");
        assert_eq!(std::fs::read(&source).unwrap(), b"source bytes");
    }

    #[test]
    fn atomic_write_failure_preserves_existing_destination() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("output.dat");
        std::fs::write(&destination, b"keep me").unwrap();

        let result = atomic_write_with(&destination, true, |_file| {
            Err(std::io::Error::other("simulated write failure"))
        });

        assert!(result.is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), b"keep me");
    }

    #[test]
    fn no_clobber_persist_rejects_destination_created_after_staging() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("output.dat");
        let temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        std::fs::write(&destination, b"created concurrently").unwrap();

        assert!(persist_temp(temp, &destination, false).is_err());
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"created concurrently"
        );
    }

    #[test]
    fn wallpaper_bmp_flattens_transparency_over_black() {
        // 2x1 BGRA: opaque red, half-transparent blue.
        let pixels = [0u8, 0, 255, 255, 255, 0, 0, 128];
        let bmp = wallpaper_bmp(2, 1, &pixels).unwrap();
        assert_eq!(&bmp[0..2], b"BM");
        let decoded = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp)
            .unwrap()
            .to_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 0, 128]);
    }

    #[test]
    fn rename_stem_validation_follows_windows_rules() {
        assert_eq!(rename_stem_error("假期 照片"), None);
        assert_eq!(rename_stem_error("my.photo.v2"), None);
        assert_eq!(rename_stem_error("con"), Some("文件名是系统保留名称"));
        assert_eq!(rename_stem_error("NUL.txt"), Some("文件名是系统保留名称"));
        assert_eq!(rename_stem_error(""), Some("文件名不能为空"));
        assert!(rename_stem_error("a/b").is_some());
        assert!(rename_stem_error("a:b").is_some());
        assert!(rename_stem_error("name.").is_some());
        assert!(rename_stem_error("name ").is_some());
    }

    #[test]
    fn same_path_ignore_case_handles_case_only_renames() {
        assert!(same_path_ignore_case(
            Path::new("C:/Pics/Photo.JPG"),
            Path::new("C:/Pics/photo.jpg")
        ));
        assert!(same_path_ignore_case(
            Path::new("C:\\Pics\\Photo.JPG"),
            Path::new("C:/pics/photo.jpg")
        ));
        assert!(same_path_ignore_case(
            Path::new("C:\\Pics\\"),
            Path::new("c:/pics")
        ));
        assert!(!same_path_ignore_case(
            Path::new("C:/Pics/photo.jpg"),
            Path::new("C:/Pics/other.jpg")
        ));
        assert!(!same_path_ignore_case(
            Path::new("C:/Pics/photo.jpg"),
            Path::new("C:/Other/photo.jpg")
        ));
    }
}
