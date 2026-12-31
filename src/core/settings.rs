use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::core::formats;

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
pub enum FilmstripMode {
    #[default]
    Auto,
    Pinned,
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultZoom {
    #[default]
    Fit,
    Actual,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionQuality {
    #[default]
    Auto,
    High,
    Smooth,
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
    pub filmstrip: FilmstripMode,
    pub fit_allow_upscale: bool,
    pub zoom_osd: bool,
    pub interaction_quality: InteractionQuality,
    pub borderless_mode: bool,
    pub preload_neighbors: bool,
    pub autoplay_animation: bool,
    pub cache_budget_mb: u32,
    pub window_bounds: Option<StoredWindowBounds>,
    pub association_formats: Option<Vec<String>>,
    pub auto_check_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_font: "Segoe UI".into(),
            canvas: CanvasColor::Dark,
            remember_window: true,
            default_zoom: DefaultZoom::Fit,
            filmstrip: FilmstripMode::Auto,
            fit_allow_upscale: false,
            zoom_osd: true,
            interaction_quality: InteractionQuality::Auto,
            borderless_mode: false,
            preload_neighbors: true,
            autoplay_animation: true,
            cache_budget_mb: 256,
            window_bounds: None,
            association_formats: None,
            auto_check_update: true,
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
        if let Some(ids) = self.association_formats.take() {
            let mut normalized = Vec::new();
            for id in ids {
                let id = id.trim().to_ascii_lowercase();
                if formats::format_by_id(&id).is_some() && !normalized.contains(&id) {
                    normalized.push(id);
                }
            }
            self.association_formats = if normalized.len() == formats::all_formats().count() {
                None
            } else {
                Some(normalized)
            };
        }
    }

    pub fn selected_association_ids(&self) -> Vec<String> {
        let all = formats::all_formats();
        match &self.association_formats {
            None => all.map(|format| format.id.to_string()).collect(),
            Some(ids) => all
                .filter(|format| ids.iter().any(|id| id == format.id))
                .map(|format| format.id.to_string())
                .collect(),
        }
    }

    pub fn association_selected(&self, id: &str) -> bool {
        match &self.association_formats {
            None => formats::format_by_id(id).is_some(),
            Some(ids) => ids.iter().any(|selected| selected == id),
        }
    }

    pub fn toggle_association_format(&mut self, id: &str) {
        let Some(format) = formats::format_by_id(id) else {
            return;
        };
        let was_selected = self.association_selected(format.id);
        let mut selected: Vec<String> = self.selected_association_ids();
        if was_selected {
            selected.retain(|current| current != format.id);
        } else {
            selected.push(format.id.to_string());
        }
        let all_selected =
            formats::all_formats().all(|item| selected.iter().any(|current| current == item.id));
        self.association_formats = if all_selected { None } else { Some(selected) };
    }

    pub fn set_all_association_formats(&mut self, selected: bool) {
        self.association_formats = if selected { None } else { Some(Vec::new()) };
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
        let data = serde_json::to_vec_pretty(self)?;
        super::fileops::atomic_write(path, &data, true)
            .with_context(|| format!("写入配置失败：{}", path.display()))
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
            filmstrip: FilmstripMode::Pinned,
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
    fn save_to_replaces_existing_settings() {
        let path = temp_file("replace.json");
        let mut settings = Settings {
            canvas: CanvasColor::Light,
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();

        settings.canvas = CanvasColor::Black;
        settings.save_to(&path).unwrap();

        assert_eq!(Settings::load_from(&path).canvas, CanvasColor::Black);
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
        assert!(loaded.zoom_osd);
        assert_eq!(loaded.filmstrip, FilmstripMode::Auto);
        assert!(loaded.auto_check_update);
        assert_eq!(loaded.interaction_quality, InteractionQuality::Auto);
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

    #[test]
    fn association_formats_default_to_all_and_normalize() {
        let mut settings = Settings::default();
        assert!(settings.association_formats.is_none());
        assert_eq!(
            settings.selected_association_ids().len(),
            formats::all_formats().count()
        );
        assert!(settings.association_selected("png"));

        settings.association_formats = Some(vec![
            " PNG ".into(),
            "bogus".into(),
            "png".into(),
            "svg".into(),
        ]);
        settings.normalize();
        assert_eq!(
            settings.association_formats,
            Some(vec!["png".into(), "svg".into()])
        );
        assert!(!settings.association_selected("jpeg"));

        settings.toggle_association_format("jpeg");
        assert!(settings.association_selected("jpeg"));
        settings.set_all_association_formats(false);
        assert!(settings.selected_association_ids().is_empty());
        settings.set_all_association_formats(true);
        assert!(settings.association_formats.is_none());
    }
}
