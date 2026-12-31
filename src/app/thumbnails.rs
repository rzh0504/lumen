use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Corners, Priority, RenderImage, ScrollEvent, Stateful,
    Window, canvas, div, point, prelude::*, px, rgb, size,
};
use lumen::core::settings::FilmstripMode;
use lumen::core::thumbs;

use super::loader::load_thumbnail;
use super::{
    FILMSTRIP_HEIGHT, LumenApp, SettingsSection, THUMB_GAP, THUMB_HEIGHT, THUMB_OUTER_WIDTH,
    THUMB_WIDTH, THUMB_WORKERS,
};
use crate::theme::*;

impl LumenApp {
    pub(super) fn refresh_thumb_cache_stats(&mut self, cx: &mut Context<Self>) {
        self.thumb_stats_generation += 1;
        let generation = self.thumb_stats_generation;
        let dir = self.thumb_cache_dir.clone();
        let task = cx
            .background_executor()
            .spawn(async move { thumbs::cache_stats(&dir) });
        cx.spawn(async move |this, cx| {
            let stats = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.thumb_stats_generation != generation {
                    return;
                }
                this.thumb_cache_stats = Some(stats);
                if this.settings_open && this.settings_section == SettingsSection::Performance {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn clear_thumb_cache(&mut self, cx: &mut Context<Self>) {
        self.thumb_stats_generation += 1;
        let generation = self.thumb_stats_generation;
        let dir = self.thumb_cache_dir.clone();
        let task = cx.background_executor().spawn(async move {
            let removed = thumbs::clear_cache(&dir);
            let stats = thumbs::cache_stats(&dir);
            (removed, stats)
        });
        cx.spawn(async move |this, cx| {
            let (removed, stats) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.thumb_stats_generation != generation {
                    return;
                }
                this.thumb_cache_stats = Some(stats);
                let message = if removed == 0 {
                    "缩略图缓存已是空的".to_string()
                } else {
                    format!("已清理 {removed} 个缩略图缓存文件")
                };
                this.set_info_notice(message, cx);
            });
        })
        .detach();
    }

    pub(super) fn reset_thumbs(&mut self, cx: &mut Context<Self>) {
        self.filmstrip_start = None;
        self.thumbs_generation += 1;
        let preview_id = self.preview.as_ref().map(|preview| preview.image.id);
        let preview_in_thumbs =
            preview_id.is_some_and(|id| self.thumbs.values().any(|thumb| thumb.id == id));
        if let Some(preview) = self.preview.take()
            && !preview_in_thumbs
        {
            cx.drop_image(preview.image, None);
        }
        for (_, thumb) in self.thumbs.drain() {
            cx.drop_image(thumb, None);
        }
        self.thumb_failed.clear();
        self.thumb_queue.clear();
        self.preload_skipped.clear();
    }

    pub(super) fn filmstrip_visible(&self) -> bool {
        self.entries.len() > 1
            && self.editor.is_none()
            && !self.borderless
            && match self.settings.filmstrip {
                FilmstripMode::Auto => self.filmstrip_hovered,
                FilmstripMode::Pinned => true,
                FilmstripMode::Hidden => false,
            }
    }

    pub(super) fn filmstrip_pinned(&self) -> bool {
        self.settings.filmstrip == FilmstripMode::Pinned && self.filmstrip_visible()
    }

    pub(super) fn filmstrip_inset(&self) -> f32 {
        if self.filmstrip_pinned() {
            FILMSTRIP_HEIGHT
        } else {
            0.
        }
    }

    fn thumb_in_range(&self, path: &Path) -> bool {
        let range = self.filmstrip_range();
        self.entries
            .get(range)
            .is_some_and(|slice| slice.iter().any(|entry| entry == path))
    }

    pub(super) fn update_filmstrip_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.last_viewport_width == width {
            return;
        }
        let previous = self.filmstrip_range();
        self.last_viewport_width = width;
        if previous != self.filmstrip_range() {
            self.ensure_visible_thumbs(cx);
        }
    }

    fn filmstrip_range(&self) -> Range<usize> {
        visible_range(
            self.last_viewport_width,
            self.entries.len(),
            self.index,
            self.filmstrip_start,
        )
    }

    fn scroll_filmstrip(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let range = self.filmstrip_range();
        let limit = self.entries.len() - range.len();
        if limit == 0 || self.modal_open() {
            return;
        }
        let stride = THUMB_OUTER_WIDTH + THUMB_GAP;
        let delta = event.delta.pixel_delta(px(stride));
        let x = f32::from(delta.x);
        let y = f32::from(delta.y);
        let movement = if x.abs() > y.abs() { x } else { y };
        let start = self
            .filmstrip_start
            .unwrap_or(range.start as f32)
            .min(limit as f32);
        self.filmstrip_start = Some((start - movement / stride).clamp(0., limit as f32));
        if range != self.filmstrip_range() {
            self.ensure_visible_thumbs(cx);
            cx.notify();
        }
    }

    pub(super) fn ensure_visible_thumbs(&mut self, cx: &mut Context<Self>) {
        let range = self.filmstrip_range();
        self.thumb_queue.clear();
        if self.entries.len() < 2 {
            return;
        }
        let padding = range.len().min(16);
        let keep_start = range.start.saturating_sub(padding);
        let keep_end = (range.end + padding).min(self.entries.len());
        let keep: HashSet<PathBuf> = self.entries[keep_start..keep_end].iter().cloned().collect();
        let evicted_thumbs: Vec<Arc<RenderImage>> = self
            .thumbs
            .extract_if(|path, _| !keep.contains(path))
            .map(|(_, image)| image)
            .collect();
        for thumb in evicted_thumbs {
            if self
                .preview
                .as_ref()
                .is_none_or(|preview| preview.image.id != thumb.id)
            {
                cx.drop_image(thumb, None);
            }
        }
        self.thumb_failed.retain(|path| keep.contains(path));

        let center = if range.contains(&self.index) {
            self.index
        } else {
            range.start + range.len() / 2
        };
        let mut order: Vec<usize> = range.collect();
        order.sort_by_key(|&i| (i as isize - center as isize).unsigned_abs());
        for i in order {
            let path = self.entries[i].clone();
            if self.thumbs.contains_key(&path) || self.thumb_failed.contains(&path) {
                continue;
            }
            if self
                .thumb_in_flight
                .iter()
                .any(|(_, active)| active == &path)
            {
                continue;
            }
            self.thumb_queue.push_back(path);
        }
        self.pump_thumb_queue(cx);
    }

    fn pump_thumb_queue(&mut self, cx: &mut Context<Self>) {
        while self.thumb_in_flight.len() < THUMB_WORKERS {
            let Some(path) = self.thumb_queue.pop_front() else {
                break;
            };
            if self.thumbs.contains_key(&path)
                || self.thumb_failed.contains(&path)
                || self
                    .thumb_in_flight
                    .iter()
                    .any(|(_, active)| active == &path)
            {
                continue;
            }
            let generation = self.thumbs_generation;
            self.thumb_in_flight.push((generation, path.clone()));
            let svg_renderer = cx.svg_renderer();
            let cache_dir = self.thumb_cache_dir.clone();
            let task_path = path.clone();
            let loader = cx
                .background_executor()
                .spawn_with_priority(Priority::Low, async move {
                    let result = load_thumbnail(&task_path, svg_renderer, &cache_dir);
                    (task_path, result)
                });
            cx.spawn(async move |this, cx| {
                let (path, result) = loader.await;
                let _ = this.update(cx, |this, cx| {
                    this.on_thumb_loaded(generation, path, result, cx);
                });
            })
            .detach();
        }
    }

    fn on_thumb_loaded(
        &mut self,
        generation: u64,
        path: PathBuf,
        result: Result<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(pos) = self
            .thumb_in_flight
            .iter()
            .position(|(active_generation, active)| {
                *active_generation == generation && active == &path
            })
        {
            self.thumb_in_flight.remove(pos);
        }
        if generation != self.thumbs_generation {
            self.ensure_visible_thumbs(cx);
            return;
        }
        if self.thumb_in_range(&path) {
            let is_target = self.target.as_deref() == Some(path.as_path())
                && self
                    .displayed
                    .as_ref()
                    .is_none_or(|displayed| displayed.path != path);
            match result {
                Ok(image) => {
                    self.thumbs.insert(path.clone(), image.clone());
                    if is_target {
                        self.set_preview(path, image, cx);
                        cx.notify();
                    } else if self.filmstrip_visible() {
                        cx.notify();
                    }
                }
                Err(_) => {
                    self.thumb_failed.insert(path);
                }
            }
        }
        self.pump_thumb_queue(cx);
    }

    pub(super) fn render_filmstrip(&mut self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let items: Vec<AnyElement> = self
            .filmstrip_range()
            .map(|i| {
                let path = &self.entries[i];
                let is_current = i == self.index;
                let name = super::display_name(path);
                let label = if let Some(entry) = self.cache.get(path) {
                    let (w, h) = entry
                        .downsampled_from
                        .unwrap_or((entry.width, entry.height));
                    format!("{name}  ·  {w} × {h}")
                } else {
                    name
                };
                let content = match self.thumbs.get(path) {
                    Some(image) => thumbnail_element(image.clone()),
                    None => div()
                        .w(px(THUMB_WIDTH))
                        .h(px(THUMB_HEIGHT))
                        .rounded(px(3.))
                        .bg(rgb(palette().surface_elevated))
                        .into_any_element(),
                };
                div()
                    .id(("thumb", i))
                    .flex_none()
                    .p(px(2.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if is_current {
                        rgb(palette().accent)
                    } else {
                        rgb(0x000000).opacity(0.0)
                    })
                    .cursor_pointer()
                    .when(!is_current, |el| {
                        el.opacity(0.72).hover(|style| style.opacity(1.0))
                    })
                    .tooltip(super::hint(label))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.show_index(i, cx);
                    }))
                    .child(content)
                    .into_any_element()
            })
            .collect();

        div()
            .id("lumen-filmstrip")
            .flex_none()
            .h(px(FILMSTRIP_HEIGHT))
            .w_full()
            .overflow_hidden()
            .when(self.filmstrip_pinned(), |el| el.bg(rgb(palette().surface)))
            .when(!self.filmstrip_pinned(), |el| {
                el.absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .bg(rgb(0x101010).opacity(0.78))
            })
            .border_t_1()
            .border_color(rgb(palette().border))
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(THUMB_GAP))
            .on_scroll(cx.listener(Self::scroll_filmstrip))
            .children(items)
    }
}

fn visible_range(width: f32, len: usize, selected: usize, start: Option<f32>) -> Range<usize> {
    let usable = (width - 24. + THUMB_GAP).max(0.);
    let slots = (usable / (THUMB_OUTER_WIDTH + THUMB_GAP)).floor() as usize;
    let mut count = slots.clamp(1, 25);
    if count.is_multiple_of(2) && len > count {
        count -= 1;
    }
    let first = start.map_or_else(
        || selected.saturating_sub(count / 2),
        |value| value.round() as usize,
    );
    let first = first.min(len.saturating_sub(count));
    first..(first + count).min(len)
}

fn thumbnail_element(image: Arc<RenderImage>) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let image_size = image.size(0);
            let image_width = image_size.width.0.max(1) as f32;
            let image_height = image_size.height.0.max(1) as f32;
            let box_width = f32::from(bounds.size.width);
            let box_height = f32::from(bounds.size.height);
            let scale = (box_width / image_width).min(box_height / image_height);
            let width = image_width * scale;
            let height = image_height * scale;
            let image_bounds = Bounds {
                origin: point(
                    bounds.origin.x + px((box_width - width) / 2.0),
                    bounds.origin.y + px((box_height - height) / 2.0),
                ),
                size: size(px(width), px(height)),
            };
            let corner_radius = px(3.);
            let corners = Corners {
                top_left: corner_radius,
                top_right: corner_radius,
                bottom_right: corner_radius,
                bottom_left: corner_radius,
            };
            let _ = window.paint_image(bounds, image_bounds, corners, image, 0, false);
        },
    )
    .w(px(THUMB_WIDTH))
    .h(px(THUMB_HEIGHT))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_thumbnails_is_independent_of_selection_and_clamped() {
        assert_eq!(visible_range(400., 20, 8, None), 6..11);
        assert_eq!(visible_range(400., 20, 8, Some(12.)), 12..17);
        assert_eq!(visible_range(400., 20, 8, Some(18.)), 15..20);
        assert_eq!(visible_range(400., 2, 0, Some(12.)), 0..2);
        assert_eq!(visible_range(400., 0, 0, None), 0..0);
    }

    #[test]
    fn narrow_windows_keep_the_current_thumbnail_visible() {
        for width in 100..=1920 {
            let range = visible_range(width as f32, 100, 74, None);
            assert!(range.contains(&74));
            assert!(
                range.len() as f32 * (THUMB_OUTER_WIDTH + THUMB_GAP) - THUMB_GAP <= width as f32
            );
        }
    }
}
