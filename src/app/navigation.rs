use super::*;

impl LumenApp {
    // ----- open / drop / settings navigation -----

    pub(super) fn pick_file(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("打开图片".into()),
        });
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| this.open_path(path, cx));
                }
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.set_error_notice(format!("打开文件对话框失败：{err}"), cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("打开文件夹".into()),
        });
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| this.open_folder(path, cx));
                }
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.set_error_notice(format!("打开文件夹对话框失败：{err}"), cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn on_open_file(
        &mut self,
        _: &OpenFile,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        self.pick_file(cx);
    }

    pub(super) fn on_open_folder(
        &mut self,
        _: &OpenFolder,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        self.pick_folder(cx);
    }

    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        if self.settings_open {
            self.close_settings(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    pub(super) fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename_dialog.is_some() {
            self.cancel_rename_dialog(window, cx);
        } else if self.save_dialog.is_some() {
            self.cancel_save_dialog(window, cx);
        } else if self.update_dialog.is_some() {
            self.close_update_dialog(cx);
        } else if self.is_zoom_menu_open() {
            self.close_zoom_menu(window, cx);
        } else if self.popover.take().is_some() {
            cx.notify();
        } else if self.editor.is_some() {
            self.cancel_editor(window, cx);
        } else if self.settings_open {
            if self.font_list_open {
                self.font_list_open = false;
                cx.notify();
            } else {
                self.close_settings(window, cx);
            }
        } else if self.borderless_pending {
            self.borderless_pending = false;
            cx.notify();
        } else if self.borderless {
            self.exit_borderless_by_user(window, cx);
        }
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.borderless_pending = false;
        if self.borderless {
            self.set_borderless(false, window, cx);
        }
        self.settings_open = true;
        self.close_all_popovers(cx);
        window.focus(&self.focus_handle, cx);
        self.zoom_osd = None;
        self.cancel_zoom_animation();
        self.font_list_open = false;
        self.drag = None;
        self.slider_drag = false;
        self.filmstrip_hovered = false;
        self.refresh_thumb_cache_stats(cx);
        self.sync_animation(cx);
        cx.notify();
    }

    pub(super) fn load_font_names(&mut self, cx: &mut Context<Self>) {
        if !self.font_names.is_empty() {
            return;
        }
        let mut pool: Vec<String> = cx
            .text_system()
            .all_font_names()
            .into_iter()
            .filter(|name| !name.is_empty() && !name.starts_with('@'))
            .collect();
        pool.sort_by_key(|name| name.to_lowercase());
        pool.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let mut ordered = Vec::with_capacity(pool.len() + 6);
        let mut wanted = vec![
            self.settings.ui_font.clone(),
            "Segoe UI".to_string(),
            "Microsoft YaHei UI".to_string(),
            "Microsoft YaHei".to_string(),
            "SimSun".to_string(),
            "Consolas".to_string(),
        ];
        for want in wanted.drain(..) {
            if let Some(pos) = pool
                .iter()
                .position(|name| name.eq_ignore_ascii_case(&want))
            {
                ordered.push(pool.remove(pos));
            }
        }
        ordered.extend(pool);
        self.font_names = ordered;
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.sync_animation(cx);
        cx.notify();
        if self.settings.borderless_mode
            && !self.borderless
            && !self.borderless_auto_suppressed
            && self.displayed.is_some()
        {
            self.toggle_borderless(window, cx);
        }
    }

    pub(super) fn mutate_settings(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut Settings),
    ) {
        let old = self.settings.clone();
        mutate(&mut self.settings);
        self.settings.normalize();
        if let Err(err) = self.settings.save() {
            self.set_error_notice(format!("保存设置失败：{err:#}"), cx);
        }
        if old.filmstrip != self.settings.filmstrip {
            self.filmstrip_hovered = false;
            self.filmstrip_start = None;
            self.ensure_visible_thumbs(cx);
        }
        if old.cache_budget_mb != self.settings.cache_budget_mb {
            self.evict_cache(cx);
            self.preload_skipped.clear();
            self.preload_neighbors(cx);
        }
        if old.autoplay_animation != self.settings.autoplay_animation {
            if !self.settings.autoplay_animation {
                self.anim_generation += 1;
                self.anim_running = false;
                self.anim_frame = 0;
            }
            self.sync_animation(cx);
        }
        if old.preload_neighbors != self.settings.preload_neighbors
            && self.settings.preload_neighbors
        {
            self.preload_skipped.clear();
            self.preload_neighbors(cx);
        }
        if old.borderless_mode != self.settings.borderless_mode {
            self.borderless_auto_suppressed = false;
        }
        if old.interaction_quality != self.settings.interaction_quality {
            self.interaction_until = None;
            self.interaction_timer_running = false;
            self.interaction_generation += 1;
        }
        cx.notify();
    }

    pub(super) fn on_drop_paths(
        &mut self,
        paths: &ExternalPaths,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        self.open_any_path(path, cx);
    }

    pub(super) fn open_any_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if path.is_dir() {
            self.open_folder(path, cx);
        } else {
            self.open_path(path, cx);
        }
    }

    pub(super) fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.borderless_auto_suppressed = false;
        let path = std::path::absolute(&path).unwrap_or(path);
        if path.is_dir() {
            self.open_folder(path, cx);
            return;
        }
        let name = display_name(&path);
        if !formats::is_supported_path(&path) {
            self.set_error_notice(format!("不支持的格式：{name}"), cx);
            return;
        }
        let Some(dir) = path.parent().map(Path::to_path_buf) else {
            self.set_error_notice(format!("无法定位文件所在文件夹：{name}"), cx);
            return;
        };
        self.settings_open = false;
        self.open_generation += 1;
        if self
            .dir
            .as_deref()
            .is_some_and(|current| paths_match(current, &dir))
            && let Some(index) = image_index(&self.entries, &path)
        {
            self.show_index(index, cx);
            return;
        }

        // Start the high-priority decode without waiting for directory enumeration.
        self.dir = None;
        self.entries = vec![path.clone()];
        self.index = 0;
        self.reset_thumbs(cx);
        self.show_index(0, cx);
        self.scan_neighbors(dir, path, cx);
    }

    pub(super) fn scan_neighbors(&mut self, dir: PathBuf, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.open_generation;
        let task = cx
            .background_executor()
            .spawn_with_priority(Priority::Low, async move {
                let result = scan::list_images_in_dir(&dir).map(|mut entries| {
                    let index = image_index(&entries, &path)?;
                    // Keep the spelling used by the decoder and cache on Windows.
                    entries[index] = path.clone();
                    Some((entries, index))
                });
                (dir, path, result)
            });
        cx.spawn(async move |this, cx| {
            let (dir, path, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.open_generation != generation || this.entries.get(this.index) != Some(&path)
                {
                    return;
                }
                match result {
                    Ok(Some((entries, index))) => {
                        this.dir = Some(dir);
                        this.entries = entries;
                        this.index = index;
                        this.ensure_visible_thumbs(cx);
                        this.preload_neighbors(cx);
                        cx.notify();
                    }
                    Ok(None) => {}
                    Err(err) => {
                        this.set_error_notice(format!("读取文件夹失败：{err:#}"), cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn open_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.borderless_auto_suppressed = false;
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        self.settings_open = false;
        self.open_generation += 1;
        let generation = self.open_generation;
        self.notice = None;
        let scan_dir = dir.clone();
        let task = cx
            .background_executor()
            .spawn(async move { scan::list_images_in_dir(&scan_dir) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.open_generation != generation {
                    return;
                }
                match result {
                    Ok(entries) if entries.is_empty() => {
                        this.restore_target_after_failure(
                            format!("文件夹里没有支持的图片：{}", display_name(&dir)),
                            cx,
                        );
                    }
                    Ok(entries) => {
                        this.dir = Some(dir);
                        this.entries = entries;
                        this.reset_thumbs(cx);
                        this.show_index(0, cx);
                    }
                    Err(err) => {
                        this.restore_target_after_failure(format!("读取文件夹失败：{err:#}"), cx);
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn include_saved_file(
        &mut self,
        path: &Path,
        replaced: bool,
        cx: &mut Context<Self>,
    ) {
        if replaced {
            // The destination may still be cached from a previously viewed folder.
            let cached = self
                .cache
                .keys()
                .find(|key| paths_match(key, path))
                .cloned();
            if let Some(key) = cached
                && let Some(entry) = self.cache.remove(&key)
            {
                self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
                self.drop_cache_entry(entry, cx);
            }
        }
        let Some(selected) = self.target.clone() else {
            return;
        };
        let Some(dir) = selected.parent() else {
            return;
        };
        if !path.parent().is_some_and(|parent| paths_match(parent, dir)) {
            return;
        }
        if replaced && image_index(&self.entries, path).is_some() {
            self.reset_thumbs(cx);
        } else if !self.entries.iter().any(|entry| entry == path) {
            self.index = insert_saved_file(&mut self.entries, self.index, path.to_owned());
        }
        self.ensure_visible_thumbs(cx);
        if self.dir.is_none() {
            // A scan started before the export might not include the new file.
            self.open_generation += 1;
            self.scan_neighbors(dir.to_owned(), selected, cx);
        }
    }

    // ----- navigation -----

    pub(super) fn show_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let index = index.min(self.entries.len() - 1);
        if index != self.index {
            self.nav_direction = if index > self.index { 1 } else { -1 };
        }
        self.filmstrip_start = None;
        let path = self.entries[index].clone();
        self.index = index;
        self.target = Some(path.clone());
        self.notice = None;
        self.zoom_osd = None;
        self.cancel_zoom_animation();
        self.close_all_popovers(cx);
        self.clear_preview(cx);
        self.sync_animation(cx);
        self.ensure_visible_thumbs(cx);
        if let Some(cached) = self.cache_get(&path) {
            self.apply_displayed(
                path,
                cached.image,
                cached.preview,
                cached.width,
                cached.height,
                cached.downsampled_from,
                cached.format_label,
                cached.file_size,
                cx,
            );
        } else {
            if let Some(thumb) = self.thumbs.get(&path).cloned() {
                self.set_preview(path.clone(), thumb, cx);
            }
            self.request_decode(path, Priority::High, true, cx);
        }
        cx.notify();
    }

    pub(super) fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let next = self.index as isize + step;
        if next < 0 || next >= self.entries.len() as isize {
            return;
        }
        self.show_index(next as usize, cx);
    }

    pub(super) fn on_prev_image(
        &mut self,
        _: &PrevImage,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open && !self.modal_open() {
            self.step(-1, cx);
        }
    }

    pub(super) fn on_next_image(
        &mut self,
        _: &NextImage,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open && !self.modal_open() {
            self.step(1, cx);
        }
    }

    pub(super) fn on_first_image(
        &mut self,
        _: &FirstImage,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open && !self.modal_open() && !self.entries.is_empty() {
            self.show_index(0, cx);
        }
    }

    pub(super) fn on_last_image(
        &mut self,
        _: &LastImage,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open && !self.modal_open() && !self.entries.is_empty() {
            self.show_index(self.entries.len() - 1, cx);
        }
    }
}

fn insert_saved_file(entries: &mut Vec<PathBuf>, selected: usize, path: PathBuf) -> usize {
    let name = display_name(&path);
    let pos =
        entries.partition_point(|other| scan::natural_cmp(&display_name(other), &name).is_lt());
    entries.insert(pos, path);
    selected + usize::from(pos <= selected)
}

fn image_index(entries: &[PathBuf], path: &Path) -> Option<usize> {
    entries
        .iter()
        .position(|entry| entry == path)
        .or_else(|| entries.iter().position(|entry| paths_match(entry, path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserting_saved_files_keeps_the_original_selected() {
        let mut entries = vec![PathBuf::from("1.jpg"), PathBuf::from("10.jpg")];
        let index = insert_saved_file(&mut entries, 1, "2.jpg".into());
        assert_eq!(index, 2);
        assert_eq!(entries[1], Path::new("2.jpg"));
        let index = insert_saved_file(&mut entries, index, "11.jpg".into());
        assert_eq!(entries[index], Path::new("10.jpg"));
    }

    #[test]
    fn background_scan_locates_the_requested_image_after_natural_sorting() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["10.jpg", "2.jpg", "1.jpg", "info.txt"] {
            std::fs::write(dir.path().join(name), []).unwrap();
        }
        let entries = scan::list_images_in_dir(dir.path()).unwrap();
        assert_eq!(image_index(&entries, &dir.path().join("2.jpg")), Some(1));
        assert_eq!(image_index(&entries, &dir.path().join("gone.jpg")), None);
        #[cfg(windows)]
        assert_eq!(image_index(&entries, &dir.path().join("10.JPG")), Some(2));
    }
}
