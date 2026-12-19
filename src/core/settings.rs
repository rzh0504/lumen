use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasColor {
    #[default]
    Dark,
    Black,
    Gray,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultZoom {
    #[default]
    Fit,
    Actual,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredWindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ui_font: String,
    pub canvas: CanvasColor,
    pub remember_window: bool,
    pub default_zoom: DefaultZoom,
    pub fit_allow_upscale: bool,
    pub preload_neighbors: bool,
    pub autoplay_animation: bool,
    pub cache_budget_mb: u32,
    pub window_bounds: Option<StoredWindowBounds>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_font: "Segoe UI".into(),
            canvas: CanvasColor::Dark,
            remember_window: true,
            default_zoom: DefaultZoom::Fit,
            fit_allow_upscale: false,
            preload_neighbors: true,
            autoplay_animation: true,
            cache_budget_mb: 256,
            window_bounds: None,
        }
    }
}

impl Settings {
    pub fn normalize(&mut self) {
        self.cache_budget_mb = self.cache_budget_mb.clamp(64, 2048);
        self.ui_font = self.ui_font.trim().chars().take(120).collect();
        if self.ui_font.is_empty() {
            self.ui_font = "Segoe UI".into();
        }
        if let Some(bounds) = self.window_bounds {
            let valid = bounds.x.is_finite()
                && bounds.y.is_finite()
                && bounds.width.is_finite()
                && bounds.height.is_finite()
                && bounds.width >= 480.0
                && bounds.height >= 320.0
                && bounds.width <= 16_384.0
                && bounds.height <= 16_384.0;
            if !valid {
                self.window_bounds = None;
            }
        }
    }

    pub fn cache_budget_bytes(&self) -> usize {
        self.cache_budget_mb as usize * 1024 * 1024
    }

    pub fn load() -> Self {
        settings_path()
            .map(|path| Self::load_from(&path))
            .unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(mut settings) = serde_json::from_str::<Settings>(&text) else {
            return Self::default();
        };
        settings.normalize();
        settings
    }

    pub fn save(&self) -> Result<()> {
        let path = settings_path().context("无法定位配置目录（缺少 APPDATA）")?;
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建配置目录失败：{}", parent.display()))?;
        }
        let data = serde_json::to_vec_pretty(self)?;
        fs::write(path, data).with_context(|| format!("写入配置失败：{}", path.display()))
    }
}

pub fn settings_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("lumen").join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "lumen-settings-test-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn roundtrips_through_disk() {
        let path = temp_file("settings.json");
        let settings = Settings {
            ui_font: "Microsoft YaHei UI".into(),
            canvas: CanvasColor::Light,
            default_zoom: DefaultZoom::Actual,
            cache_budget_mb: 512,
            autoplay_animation: false,
            window_bounds: Some(StoredWindowBounds {
                x: 10.0,
                y: 20.0,
                width: 1100.0,
                height: 720.0,
            }),
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), settings);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn missing_or_corrupt_file_falls_back_to_defaults() {
        let path = temp_file("missing.json");
        assert_eq!(Settings::load_from(&path), Settings::default());
        fs::write(&path, b"{ not json").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn partial_json_uses_defaults_and_normalizes() {
        let path = temp_file("partial.json");
        fs::write(&path, br#"{"canvas":"black","cache_budget_mb":99999}"#).unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.canvas, CanvasColor::Black);
        assert_eq!(loaded.cache_budget_mb, 2048);
        assert_eq!(loaded.ui_font, "Segoe UI");
        assert!(loaded.preload_neighbors);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn invalid_window_bounds_are_dropped() {
        let mut settings = Settings {
            window_bounds: Some(StoredWindowBounds {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            ..Settings::default()
        };
        settings.normalize();
        assert!(settings.window_bounds.is_none());
    }
}
