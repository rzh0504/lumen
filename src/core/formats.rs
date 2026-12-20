use std::path::Path;

pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "ico", "cur", "tif", "tiff", "svg", "webm",
    "pbm", "pgm", "ppm", "pnm", "hdr",
];

pub struct FormatInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub extensions: &'static [&'static str],
}

pub struct FormatCategory {
    pub label: &'static str,
    pub formats: &'static [FormatInfo],
}

pub const FORMAT_CATEGORIES: &[FormatCategory] = &[
    FormatCategory {
        label: "位图图像",
        formats: &[
            FormatInfo {
                id: "jpeg",
                label: "JPEG",
                extensions: &["jpg", "jpeg"],
            },
            FormatInfo {
                id: "png",
                label: "PNG",
                extensions: &["png"],
            },
            FormatInfo {
                id: "webp",
                label: "WebP",
                extensions: &["webp"],
            },
            FormatInfo {
                id: "gif",
                label: "GIF",
                extensions: &["gif"],
            },
            FormatInfo {
                id: "bmp",
                label: "BMP",
                extensions: &["bmp"],
            },
            FormatInfo {
                id: "ico",
                label: "ICO",
                extensions: &["ico"],
            },
            FormatInfo {
                id: "cur",
                label: "CUR",
                extensions: &["cur"],
            },
            FormatInfo {
                id: "tiff",
                label: "TIFF",
                extensions: &["tif", "tiff"],
            },
            FormatInfo {
                id: "netpbm",
                label: "Netpbm",
                extensions: &["pbm", "pgm", "ppm", "pnm"],
            },
            FormatInfo {
                id: "hdr",
                label: "HDR",
                extensions: &["hdr"],
            },
        ],
    },
    FormatCategory {
        label: "矢量图形",
        formats: &[FormatInfo {
            id: "svg",
            label: "SVG",
            extensions: &["svg"],
        }],
    },
    FormatCategory {
        label: "视频与动画",
        formats: &[FormatInfo {
            id: "webm",
            label: "WebM",
            extensions: &["webm"],
        }],
    },
];

pub fn all_formats() -> impl Iterator<Item = &'static FormatInfo> {
    FORMAT_CATEGORIES
        .iter()
        .flat_map(|category| category.formats.iter())
}

pub fn format_by_id(id: &str) -> Option<&'static FormatInfo> {
    all_formats().find(|format| format.id == id)
}

pub fn is_supported_path(path: &Path) -> bool {
    extension(path).is_some_and(|ext| {
        SUPPORTED_EXTENSIONS
            .iter()
            .any(|supported| ext.eq_ignore_ascii_case(supported))
    })
}

pub fn is_svg(path: &Path) -> bool {
    extension(path).is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
}

pub fn is_webm(path: &Path) -> bool {
    extension(path).is_some_and(|ext| ext.eq_ignore_ascii_case("webm"))
}

pub fn is_cur(path: &Path) -> bool {
    extension(path).is_some_and(|ext| ext.eq_ignore_ascii_case("cur"))
}

fn extension(path: &Path) -> Option<&str> {
    path.extension()?.to_str()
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

    #[test]
    fn format_catalog_matches_supported_extensions() {
        use std::collections::BTreeSet;

        let catalog: BTreeSet<&str> = all_formats()
            .flat_map(|format| format.extensions.iter().copied())
            .collect();
        let supported: BTreeSet<&str> = SUPPORTED_EXTENSIONS.iter().copied().collect();
        assert_eq!(catalog, supported);
    }

    #[test]
    fn format_catalog_ids_and_extensions_are_unique() {
        use std::collections::BTreeSet;

        let mut ids = BTreeSet::new();
        let mut extensions = BTreeSet::new();
        for format in all_formats() {
            assert!(ids.insert(format.id));
            assert!(!format.extensions.is_empty());
            for ext in format.extensions {
                assert!(extensions.insert(*ext));
                assert!(format_by_id(format.id).is_some());
            }
        }
    }
}
