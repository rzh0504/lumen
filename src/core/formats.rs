use std::path::Path;

pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "ico", "tif", "tiff", "svg", "webm",
];

pub fn is_supported_path(path: &Path) -> bool {
    extension(path).is_some_and(|ext| SUPPORTED_EXTENSIONS.contains(&ext.as_str()))
}

pub fn is_svg(path: &Path) -> bool {
    extension(path).is_some_and(|ext| ext == "svg")
}

pub fn is_webm(path: &Path) -> bool {
    extension(path).is_some_and(|ext| ext == "webm")
}

fn extension(path: &Path) -> Option<String> {
    path.extension()?
        .to_str()
        .map(|ext| ext.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_supported_extensions_case_insensitively() {
        assert!(is_supported_path(Path::new("a/b/photo.JPG")));
        assert!(is_supported_path(Path::new("photo.jpeg")));
        assert!(is_supported_path(Path::new("icon.svg")));
        assert!(is_supported_path(Path::new("scan.TIFF")));
    }

    #[test]
    fn rejects_unknown_or_missing_extensions() {
        assert!(!is_supported_path(Path::new("notes.txt")));
        assert!(!is_supported_path(Path::new("README")));
        assert!(!is_supported_path(Path::new("")));
    }

    #[test]
    fn detects_svg_only_by_extension() {
        assert!(is_svg(Path::new("icon.SVG")));
        assert!(!is_svg(Path::new("icon.png")));
    }
}
