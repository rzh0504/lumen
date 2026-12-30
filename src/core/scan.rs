use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::formats;

pub fn list_images_in_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut named = Vec::new();
    let entries =
        fs::read_dir(dir).with_context(|| format!("读取文件夹失败：{}", dir.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("读取文件夹项失败：{}", dir.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("读取文件类型失败：{}", path.display()))?;
        if !file_type.is_file() && !(file_type.is_symlink() && path.is_file()) {
            continue;
        }
        if !formats::is_supported_path(&path) {
            continue;
        }
        let key = natural_key(&file_name(&path));
        named.push((path, key));
    }
    named.sort_by(|a, b| natural_cmp_chars(&a.1, &b.1));
    Ok(named.into_iter().map(|(path, _)| path).collect())
}

fn natural_key(name: &str) -> Vec<char> {
    name.chars().flat_map(char::to_lowercase).collect()
}

pub fn sort_paths_naturally(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    natural_cmp_chars(&natural_key(a), &natural_key(b))
}

fn natural_cmp_chars(a_chars: &[char], b_chars: &[char]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a_chars.len() && j < b_chars.len() {
        let ac = a_chars[i];
        let bc = b_chars[j];
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let a_start = i;
            while i < a_chars.len() && a_chars[i].is_ascii_digit() {
                i += 1;
            }
            let b_start = j;
            while j < b_chars.len() && b_chars[j].is_ascii_digit() {
                j += 1;
            }
            let a_raw = &a_chars[a_start..i];
            let b_raw = &b_chars[b_start..j];
            let a_digits = trim_leading_zeros(a_raw);
            let b_digits = trim_leading_zeros(b_raw);
            let ord = a_digits
                .len()
                .cmp(&b_digits.len())
                .then_with(|| a_digits.cmp(b_digits))
                .then_with(|| a_raw.cmp(b_raw));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = ac.cmp(&bc);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    a_chars.len().cmp(&b_chars.len())
}

fn trim_leading_zeros(digits: &[char]) -> &[char] {
    match digits.iter().position(|&c| c != '0') {
        Some(idx) => &digits[idx..],
        None => &digits[digits.len() - 1..],
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sort_orders_numbers_by_value() {
        let mut names = vec!["img10.png", "img2.png", "img1.png", "img02.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["img1.png", "img02.png", "img2.png", "img10.png"]);
        assert_eq!(natural_cmp("a01b", "a1b"), Ordering::Less);
        assert_eq!(natural_cmp("cat", "Cat"), Ordering::Equal);
    }

    #[test]
    fn sorts_paths_naturally() {
        let mut paths = vec![
            PathBuf::from("photo10.png"),
            PathBuf::from("photo2.png"),
            PathBuf::from("photo1.png"),
        ];
        sort_paths_naturally(&mut paths);
        assert_eq!(paths[0], PathBuf::from("photo1.png"));
        assert_eq!(paths[1], PathBuf::from("photo2.png"));
        assert_eq!(paths[2], PathBuf::from("photo10.png"));
    }

    #[test]
    fn lists_only_images_in_natural_order() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-scan-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        for name in ["photo10.png", "photo2.jpg", "PHOTO1.JPG", "notes.txt"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        fs::create_dir(dir.join("folder.svg")).unwrap();

        let listed = list_images_in_dir(&dir).unwrap();
        let names: Vec<String> = listed.iter().map(|p| file_name(p)).collect();
        assert_eq!(names, ["PHOTO1.JPG", "photo2.jpg", "photo10.png"]);

        fs::remove_dir_all(&dir).unwrap();
    }
}
