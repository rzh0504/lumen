use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{Context, Priority, RenderImage};
use lumen::core::decode::RasterImage;
use lumen::core::resample;
use lumen::core::view::{self, SizeF, ViewState};

use super::loader::{LoadedImage, raster_to_render_image, render_image_bytes};
use super::{LumenApp, MAX_CACHED_TILES, MAX_TILE_TASKS, TILE_SIZE};

pub(super) struct CacheEntry {
    pub(super) image: Arc<RenderImage>,
    pub(super) preview: Option<Arc<RenderImage>>,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) downsampled_from: Option<(u32, u32)>,
    pub(super) format_label: String,
    pub(super) file_size: u64,
    pub(super) bytes: usize,
    pub(super) last_used: u64,
}

type TileKey = (usize, u32, u32);

#[derive(Default)]
pub(super) struct TileCache {
    entries: HashMap<TileKey, (Arc<RenderImage>, u64)>,
    tick: u64,
    in_flight: HashSet<TileKey>,
    generation: u64,
}

pub(super) fn lookup_tile(
    cache: &Rc<RefCell<TileCache>>,
    image_id: usize,
    tile_x: u32,
    tile_y: u32,
) -> Option<Arc<RenderImage>> {
    let mut cache = cache.borrow_mut();
    cache.tick += 1;
    let tick = cache.tick;
    let (tile, last_used) = cache.entries.get_mut(&(image_id, tile_x, tile_y))?;
    *last_used = tick;
    Some(tile.clone())
}

pub(super) fn tiles_ready(
    cache: &Rc<RefCell<TileCache>>,
    image_id: usize,
    coords: &[(u32, u32)],
) -> bool {
    if coords.is_empty() {
        return false;
    }
    let cache = cache.borrow();
    coords
        .iter()
        .all(|&(tile_x, tile_y)| cache.entries.contains_key(&(image_id, tile_x, tile_y)))
}

pub(super) fn visible_tile_coords(
    viewer: SizeF,
    state: ViewState,
    image_size: SizeF,
    pixel_scale: f32,
    allow_upscale: bool,
    source_width: u32,
    source_height: u32,
) -> Vec<(u32, u32)> {
    let resolved = view::resolve(state, viewer, image_size, pixel_scale, allow_upscale);
    let width = image_size.width * resolved.scale / pixel_scale;
    let height = image_size.height * resolved.scale / pixel_scale;
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let left = viewer.width / 2.0 + resolved.pan.x - width / 2.0;
    let top = viewer.height / 2.0 + resolved.pan.y - height / 2.0;
    let visible_left = left.max(0.0);
    let visible_top = top.max(0.0);
    let visible_right = (left + width).min(viewer.width);
    let visible_bottom = (top + height).min(viewer.height);
    if visible_right <= visible_left || visible_bottom <= visible_top {
        return Vec::new();
    }
    let image_width = source_width as f32;
    let image_height = source_height as f32;
    let src_x0 = (((visible_left - left) / width) * image_width)
        .floor()
        .clamp(0.0, image_width) as u32;
    let src_x1 = (((visible_right - left) / width) * image_width)
        .ceil()
        .clamp(0.0, image_width) as u32;
    let src_y0 = (((visible_top - top) / height) * image_height)
        .floor()
        .clamp(0.0, image_height) as u32;
    let src_y1 = (((visible_bottom - top) / height) * image_height)
        .ceil()
        .clamp(0.0, image_height) as u32;
    if src_x1 <= src_x0 || src_y1 <= src_y0 {
        return Vec::new();
    }
    let tile_x0 = src_x0 / TILE_SIZE;
    let tile_x1 = (src_x1 - 1) / TILE_SIZE;
    let tile_y0 = src_y0 / TILE_SIZE;
    let tile_y1 = (src_y1 - 1) / TILE_SIZE;
    let mut coords = Vec::new();
    for tile_y in tile_y0..=tile_y1 {
        for tile_x in tile_x0..=tile_x1 {
            coords.push((tile_x, tile_y));
        }
    }
    coords
}

pub(super) fn schedule_tiles(
    cache: &Rc<RefCell<TileCache>>,
    image: Arc<RenderImage>,
    image_width: u32,
    image_height: u32,
    coords: &[(u32, u32)],
    cx: &mut Context<LumenApp>,
) {
    let image_id = image.id.0;
    let generation = cache.borrow().generation;
    let mut to_spawn: Vec<(u32, u32)> = Vec::new();
    {
        let mut state = cache.borrow_mut();
        let mut slots = MAX_TILE_TASKS.saturating_sub(state.in_flight.len());
        for &(tile_x, tile_y) in coords {
            if slots == 0 {
                break;
            }
            let key = (image_id, tile_x, tile_y);
            if state.entries.contains_key(&key) || state.in_flight.contains(&key) {
                continue;
            }
            state.in_flight.insert(key);
            to_spawn.push((tile_x, tile_y));
            slots -= 1;
        }
    }
    for (tile_x, tile_y) in to_spawn {
        let key = (image_id, tile_x, tile_y);
        let task_image = image.clone();
        let task = cx
            .background_executor()
            .spawn_with_priority(Priority::Medium, async move {
                let x = tile_x * TILE_SIZE;
                let y = tile_y * TILE_SIZE;
                if x >= image_width || y >= image_height {
                    return (key, None);
                }
                let width = (image_width - x).min(TILE_SIZE);
                let height = (image_height - y).min(TILE_SIZE);
                let tile = task_image
                    .as_bytes(0)
                    .and_then(|bytes| {
                        resample::crop_bgra(bytes, image_width, image_height, x, y, width, height)
                            .ok()
                    })
                    .and_then(|bgra| {
                        raster_to_render_image(RasterImage {
                            width,
                            height,
                            bgra,
                            downsampled_from: None,
                        })
                        .ok()
                    });
                (key, tile)
            });
        cx.spawn(async move |this, cx| {
            let (key, tile) = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut evicted: Option<Arc<RenderImage>> = None;
                let mut discarded: Option<Arc<RenderImage>> = None;
                let mut inserted = false;
                {
                    let mut state = this.tile_cache.borrow_mut();
                    if state.generation == generation {
                        state.in_flight.remove(&key);
                        if let Some(tile) = tile {
                            state.tick += 1;
                            let tick = state.tick;
                            if state.entries.len() >= MAX_CACHED_TILES
                                && let Some(oldest) = state
                                    .entries
                                    .iter()
                                    .min_by_key(|(_, (_, last_used))| *last_used)
                                    .map(|(oldest, _)| *oldest)
                            {
                                evicted = state.entries.remove(&oldest).map(|(tile, _)| tile);
                            }
                            state.entries.insert(key, (tile, tick));
                            inserted = true;
                        }
                    } else {
                        discarded = tile;
                    }
                }
                if let Some(discarded) = discarded {
                    cx.drop_image(discarded, None);
                }
                if let Some(evicted) = evicted {
                    cx.drop_image(evicted, None);
                }
                if inserted {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl LumenApp {
    pub(super) fn on_display_preview_ready(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        preview: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if let Some(displayed) = self.displayed.as_mut()
            && displayed.path == path
            && displayed.image.id == image.id
            && displayed.image.frame_count() == 1
            && displayed.preview.is_none()
        {
            displayed.preview = Some(preview.clone());
            changed = true;
        }
        let mut added_cache_bytes = 0usize;
        if let Some(entry) = self.cache.get_mut(&path)
            && entry.image.id == image.id
            && entry.preview.is_none()
        {
            let bytes = render_image_bytes(&preview);
            entry.preview = Some(preview);
            entry.bytes = entry.bytes.saturating_add(bytes);
            added_cache_bytes = bytes;
        }
        if added_cache_bytes > 0 {
            self.cache_bytes = self.cache_bytes.saturating_add(added_cache_bytes);
            self.evict_cache(cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn cache_get(&mut self, path: &Path) -> Option<LoadedImage> {
        self.cache_tick += 1;
        let tick = self.cache_tick;
        let entry = self.cache.get_mut(path)?;
        entry.last_used = tick;
        Some(LoadedImage {
            image: entry.image.clone(),
            preview: entry.preview.clone(),
            width: entry.width,
            height: entry.height,
            downsampled_from: entry.downsampled_from,
            format_label: entry.format_label.clone(),
            file_size: entry.file_size,
        })
    }

    pub(super) fn cache_uses_image(&self, id: gpui::ImageId) -> bool {
        self.cache.values().any(|entry| {
            entry.image.id == id
                || entry
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.id == id)
        })
    }

    fn displayed_uses_image(&self, id: gpui::ImageId) -> bool {
        self.displayed.as_ref().is_some_and(|displayed| {
            displayed.image.id == id
                || displayed
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.id == id)
        })
    }

    pub(super) fn clear_tile_cache(&self, cx: &mut Context<Self>) {
        let tiles: Vec<Arc<RenderImage>> = {
            let mut cache = self.tile_cache.borrow_mut();
            cache.generation = cache.generation.wrapping_add(1);
            cache.in_flight.clear();
            cache.entries.drain().map(|(_, (tile, _))| tile).collect()
        };
        for tile in tiles {
            cx.drop_image(tile, None);
        }
    }

    pub(super) fn drop_cache_entry(&self, entry: CacheEntry, cx: &mut Context<Self>) {
        if !self.displayed_uses_image(entry.image.id) {
            cx.drop_image(entry.image, None);
        }
        if let Some(preview) = entry.preview
            && !self.displayed_uses_image(preview.id)
        {
            cx.drop_image(preview, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn cache_insert(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        preview: Option<Arc<RenderImage>>,
        width: u32,
        height: u32,
        downsampled_from: Option<(u32, u32)>,
        format_label: String,
        file_size: u64,
        cx: &mut Context<Self>,
    ) {
        let bytes = width as usize * height as usize * 4 * image.frame_count().max(1)
            + preview.as_deref().map_or(0, render_image_bytes);
        if let Some(old) = self.cache.remove(&path) {
            self.cache_bytes = self.cache_bytes.saturating_sub(old.bytes);
            if old.image.id != image.id && !self.displayed_uses_image(old.image.id) {
                cx.drop_image(old.image, None);
            }
            if let Some(old_preview) = old.preview
                && preview
                    .as_ref()
                    .is_none_or(|current| current.id != old_preview.id)
                && !self.displayed_uses_image(old_preview.id)
            {
                cx.drop_image(old_preview, None);
            }
        }
        self.cache_tick += 1;
        self.cache.insert(
            path,
            CacheEntry {
                image,
                preview,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
                bytes,
                last_used: self.cache_tick,
            },
        );
        self.cache_bytes += bytes;
        self.evict_cache(cx);
    }

    pub(super) fn evict_cache(&mut self, cx: &mut Context<Self>) {
        let budget = self.settings.cache_budget_bytes();
        if self.cache_bytes <= budget {
            return;
        }
        let pinned = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.path.clone());
        let mut victims: Vec<(u64, PathBuf)> = self
            .cache
            .iter()
            .filter(|(path, _)| {
                pinned.as_ref() != Some(*path) && self.target.as_ref() != Some(*path)
            })
            .map(|(path, entry)| (entry.last_used, path.clone()))
            .collect();
        victims.sort_unstable_by_key(|(last_used, _)| *last_used);
        for (_, path) in victims {
            if self.cache_bytes <= budget {
                break;
            }
            if let Some(entry) = self.cache.remove(&path) {
                self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
                self.drop_cache_entry(entry, cx);
            }
        }
    }
}
