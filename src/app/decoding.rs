use super::*;

impl LumenApp {
    // ----- image decoding -----

    pub(super) fn request_decode(
        &mut self,
        path: PathBuf,
        priority: Priority,
        stage_animation: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.in_flight.insert(path.clone()) {
            return;
        }
        let svg_renderer = cx.svg_renderer();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let staged = if stage_animation {
                let check_path = path.clone();
                executor
                    .spawn(async move { decode::is_animation_candidate(&check_path) })
                    .await
            } else {
                false
            };
            if staged {
                if formats::is_webm(&path) {
                    let (head_sender, head_receiver) = async_channel::unbounded();
                    let webm_path = path.clone();
                    let webm_task = executor.spawn_with_priority(Priority::High, async move {
                        load_webm_progressive(&webm_path, WEBM_HEAD_FRAMES, head_sender)
                    });
                    let continue_full = match head_receiver.recv().await {
                        Ok(Ok((loaded, finished))) => this
                            .update(cx, |this, cx| {
                                this.on_staged_decoded(path.clone(), loaded, finished, cx);
                                !finished
                            })
                            .unwrap_or(false),
                        Ok(Err(_)) | Err(_) => true,
                    };
                    if !continue_full {
                        return;
                    }
                    let result = webm_task.await;
                    let _ = this.update(cx, |this, cx| match result {
                        Ok(Some(loaded)) => this.on_decoded(path, Ok(loaded), cx),
                        Ok(None) => {}
                        Err(err) => this.on_decoded(path, Err(err), cx),
                    });
                    return;
                } else {
                    let still_path = path.clone();
                    let still_svg = svg_renderer.clone();
                    let still_task = executor.spawn_with_priority(Priority::High, async move {
                        load_still_image(&still_path, still_svg)
                    });
                    let still = still_task.await;
                    let updated = this.update(cx, |this, cx| {
                        if let Ok(loaded) = still {
                            this.on_still_decoded(path.clone(), loaded, cx);
                        }
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            }
            let full_path = path.clone();
            let full_svg = svg_renderer;
            let full_task = executor
                .spawn_with_priority(priority, async move { load_image(&full_path, full_svg) });
            let result = full_task.await;
            let _ = this.update(cx, |this, cx| this.on_decoded(path, result, cx));
        })
        .detach();
    }

    pub(super) fn on_staged_decoded(
        &mut self,
        path: PathBuf,
        loaded: LoadedImage,
        finished: bool,
        cx: &mut Context<Self>,
    ) {
        if finished {
            self.in_flight.remove(&path);
        }
        if self
            .cache
            .get(&path)
            .is_some_and(|cached| cached.image.frame_count() >= loaded.image.frame_count())
        {
            return;
        }
        let is_target = self.target.as_deref() == Some(path.as_path());
        let LoadedImage {
            image,
            preview,
            width,
            height,
            downsampled_from,
            format_label,
            file_size,
        } = loaded;
        self.cache_insert(
            path.clone(),
            image.clone(),
            preview.clone(),
            width,
            height,
            downsampled_from,
            format_label.clone(),
            file_size,
            cx,
        );
        if is_target {
            self.apply_displayed(
                path,
                image,
                preview,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
                cx,
            );
        }
    }

    pub(super) fn on_still_decoded(
        &mut self,
        path: PathBuf,
        loaded: LoadedImage,
        cx: &mut Context<Self>,
    ) {
        if self.cache.contains_key(&path)
            || self.displayed.as_ref().is_some_and(|displayed| {
                displayed.path == path && displayed.image.frame_count() > 1
            })
        {
            return;
        }
        let is_target = self.target.as_deref() == Some(path.as_path());
        let LoadedImage {
            image,
            preview,
            width,
            height,
            downsampled_from,
            format_label,
            file_size,
        } = loaded;
        self.cache_insert(
            path.clone(),
            image.clone(),
            preview.clone(),
            width,
            height,
            downsampled_from,
            format_label.clone(),
            file_size,
            cx,
        );
        if is_target {
            self.apply_displayed(
                path,
                image,
                preview,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
                cx,
            );
        }
    }

    pub(super) fn on_decoded(
        &mut self,
        path: PathBuf,
        result: Result<LoadedImage>,
        cx: &mut Context<Self>,
    ) {
        self.in_flight.remove(&path);
        let is_target = self.target.as_deref() == Some(path.as_path());
        match result {
            Ok(loaded) => {
                let LoadedImage {
                    image,
                    preview,
                    width,
                    height,
                    downsampled_from,
                    format_label,
                    file_size,
                } = loaded;
                self.cache_insert(
                    path.clone(),
                    image.clone(),
                    preview.clone(),
                    width,
                    height,
                    downsampled_from,
                    format_label.clone(),
                    file_size,
                    cx,
                );
                if is_target {
                    self.apply_displayed(
                        path,
                        image,
                        preview,
                        width,
                        height,
                        downsampled_from,
                        format_label,
                        file_size,
                        cx,
                    );
                }
            }
            Err(err) => {
                if self
                    .cache
                    .get(&path)
                    .is_some_and(|entry| entry.image.frame_count() <= 1)
                    && let Some(entry) = self.cache.remove(&path)
                {
                    self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
                    self.drop_cache_entry(entry, cx);
                }
                if is_target {
                    let message = format!("无法打开 {}：{err:#}", display_name(&path));
                    if let Some(displayed) = &self.displayed {
                        if let Some(pos) = self.entries.iter().position(|p| p == &displayed.path) {
                            self.index = pos;
                        } else {
                            let previous = displayed.path.clone();
                            self.entries = vec![previous.clone()];
                            self.index = 0;
                            self.dir = None;
                            self.reset_thumbs(cx);
                            if let Some(dir) = previous.parent() {
                                self.scan_neighbors(dir.to_owned(), previous, cx);
                            }
                        }
                    }
                    self.restore_target_after_failure(message, cx);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_displayed(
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
        let path_for_preview = path.clone();
        let same = self
            .displayed
            .as_ref()
            .is_some_and(|displayed| displayed.path == path);
        self.clear_preview(cx);
        if same {
            let new_frame_count = image.frame_count().max(1);
            let upgrade = self
                .displayed
                .as_ref()
                .is_some_and(|displayed| new_frame_count > displayed.image.frame_count());
            if upgrade {
                let resume_frame = self.anim_frame;
                let mut replaced_image = None;
                let mut replaced_preview = None;
                if let Some(displayed) = self.displayed.as_mut() {
                    if displayed.image.id != image.id {
                        replaced_image = Some(std::mem::replace(&mut displayed.image, image));
                    } else {
                        displayed.image = image;
                    }
                    let old_preview = std::mem::replace(&mut displayed.preview, preview);
                    if let Some(old_preview) = old_preview
                        && displayed
                            .preview
                            .as_ref()
                            .is_none_or(|current| current.id != old_preview.id)
                    {
                        replaced_preview = Some(old_preview);
                    }
                    displayed.width = width;
                    displayed.height = height;
                    displayed.downsampled_from = downsampled_from;
                    displayed.format_label = format_label;
                    displayed.file_size = file_size;
                }
                if let Some(old) = replaced_image
                    && !self.cache_uses_image(old.id)
                {
                    cx.drop_image(old, None);
                }
                if let Some(old) = replaced_preview
                    && !self.cache_uses_image(old.id)
                {
                    cx.drop_image(old, None);
                }
                self.anim_frame = resume_frame % new_frame_count;
                self.anim_generation += 1;
                self.anim_running = false;
                self.sync_animation(cx);
            }
        } else {
            let previous = self.displayed.replace(Displayed {
                path,
                image,
                preview,
                width,
                height,
                downsampled_from,
                format_label,
                file_size,
            });
            if let Some(previous) = previous {
                if !self.cache_uses_image(previous.image.id) {
                    cx.drop_image(previous.image, None);
                }
                if let Some(old_preview) = previous.preview
                    && !self.cache_uses_image(old_preview.id)
                {
                    cx.drop_image(old_preview, None);
                }
            }
            self.clear_tile_cache(cx);
            self.sticker_pending_bounds = None;
            let default_zoom = if self.borderless {
                DefaultZoom::Fit
            } else {
                self.settings.default_zoom
            };
            self.zoom = match default_zoom {
                DefaultZoom::Fit => ZoomMode::Fit,
                DefaultZoom::Actual => ZoomMode::Fixed(1.0),
            };
            self.pan = PointF::default();
            self.cancel_zoom_animation();
            self.drag = None;
            self.sticker_drag = None;
            self.notice = None;
            self.dismiss_zoom_menu(cx);
            self.anim_frame = 0;
            self.anim_generation += 1;
            self.anim_running = false;
            self.sync_animation(cx);
            let auto_borderless = !self.borderless
                && self.settings.borderless_mode
                && !self.borderless_auto_suppressed
                && !self.settings_open;
            if self.borderless || auto_borderless {
                let handle = self.window_handle;
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |this, window, cx| {
                        if !this.borderless {
                            if this.settings.borderless_mode
                                && !this.borderless_auto_suppressed
                                && !this.settings_open
                            {
                                this.set_borderless(true, window, cx);
                            }
                            return;
                        }
                        this.fit_borderless_window(window, cx);
                        cx.notify();
                    });
                });
            }
            self.evict_cache(cx);
        }
        let needs_preview = self.displayed.as_ref().is_some_and(|displayed| {
            displayed.preview.is_none() && preview_eligible(&displayed.image)
        });
        if needs_preview {
            let image_for_preview = self
                .displayed
                .as_ref()
                .map(|displayed| displayed.image.clone())
                .expect("displayed image exists");
            self.request_display_preview(path_for_preview, image_for_preview, cx);
        }
        self.preload_skipped.clear();
        self.preload_neighbors(cx);
        self.ensure_visible_thumbs(cx);
        cx.notify();
    }

    pub(super) fn request_display_preview(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let task_image = image.clone();
        let check_path = path.clone();
        let loader = cx
            .background_executor()
            .spawn_with_priority(Priority::Low, async move {
                if decode::is_animation_candidate(&check_path) {
                    return None;
                }
                build_display_preview(&task_image)
            });
        cx.spawn(async move |this, cx| {
            let Some(preview) = loader.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.on_display_preview_ready(path, image, preview, cx);
            });
        })
        .detach();
    }

    pub(super) fn sync_animation(&mut self, cx: &mut Context<Self>) {
        let frame_count = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.image.frame_count())
            .unwrap_or(0);
        let target_matches = self
            .displayed
            .as_ref()
            .is_some_and(|displayed| self.target.as_deref() == Some(displayed.path.as_path()));
        let should_run = frame_count > 1
            && target_matches
            && self.settings.autoplay_animation
            && !self.settings_open
            && self.window_active
            && self.window_visible
            && !cx.reduce_motion();
        if should_run {
            self.start_animation(cx);
        } else if self.anim_running {
            self.anim_generation += 1;
            self.anim_running = false;
        }
    }

    pub(super) fn start_animation(&mut self, cx: &mut Context<Self>) {
        let frame_count = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.image.frame_count())
            .unwrap_or(0);
        if frame_count <= 1
            || !self.settings.autoplay_animation
            || self.settings_open
            || !self.window_active
            || !self.window_visible
            || cx.reduce_motion()
            || self.anim_running
        {
            return;
        }
        self.anim_running = true;
        let generation = self.anim_generation;
        cx.spawn(async move |this, cx| {
            let mut deadline = match this.update(cx, |this, cx| {
                if this.anim_generation != generation || cx.reduce_motion() {
                    return None;
                }
                let displayed = this.displayed.as_ref()?;
                let count = displayed.image.frame_count();
                if count <= 1 {
                    return None;
                }
                let frame = this.anim_frame % count;
                Some(Duration::from_millis(animation_frame_delay(
                    &displayed.image,
                    frame,
                )))
            }) {
                Ok(Some(delay)) => Instant::now() + delay,
                _ => {
                    let _ = this.update(cx, |this, _| {
                        if this.anim_generation == generation {
                            this.anim_running = false;
                        }
                    });
                    return;
                }
            };
            loop {
                let wait = deadline.saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let now = Instant::now();
                let step = this.update(cx, |this, cx| {
                    if this.anim_generation != generation || cx.reduce_motion() {
                        return None;
                    }
                    let displayed = this.displayed.as_ref()?;
                    let count = displayed.image.frame_count();
                    if count <= 1 {
                        return None;
                    }
                    let mut late = now.saturating_duration_since(deadline);
                    let mut frame = (this.anim_frame + 1) % count;
                    let mut delay =
                        Duration::from_millis(animation_frame_delay(&displayed.image, frame));
                    let mut skipped = 0usize;
                    let max_skips = count.min(256);
                    while late >= delay && skipped < max_skips {
                        late -= delay;
                        frame = (frame + 1) % count;
                        delay =
                            Duration::from_millis(animation_frame_delay(&displayed.image, frame));
                        skipped += 1;
                    }
                    if skipped == max_skips {
                        late = Duration::ZERO;
                    }
                    this.anim_frame = frame;
                    cx.notify();
                    Some((delay, late))
                });
                match step {
                    Ok(Some((delay, late))) => {
                        deadline = now - late + delay;
                    }
                    _ => {
                        let _ = this.update(cx, |this, _| {
                            if this.anim_generation == generation {
                                this.anim_running = false;
                            }
                        });
                        break;
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn preload_neighbors(&mut self, cx: &mut Context<Self>) {
        if !self.settings.preload_neighbors || self.preload_in_flight.is_some() {
            return;
        }
        let index = self.index;
        if self
            .displayed
            .as_ref()
            .is_none_or(|image| self.entries.get(index) != Some(&image.path))
        {
            return;
        }
        let mut candidates = Vec::with_capacity(2);
        if self.nav_direction >= 0 {
            if index + 1 < self.entries.len() {
                candidates.push(self.entries[index + 1].clone());
            }
            if index > 0 {
                candidates.push(self.entries[index - 1].clone());
            }
        } else {
            if index > 0 {
                candidates.push(self.entries[index - 1].clone());
            }
            if index + 1 < self.entries.len() {
                candidates.push(self.entries[index + 1].clone());
            }
        }
        let budget = self.settings.cache_budget_bytes();
        for path in candidates {
            if self.cache.contains_key(&path)
                || self.in_flight.contains(&path)
                || self.preload_skipped.contains(&path)
            {
                continue;
            }
            self.start_preload(path, budget, cx);
            break;
        }
    }

    pub(super) fn start_preload(&mut self, path: PathBuf, budget: usize, cx: &mut Context<Self>) {
        if !self.in_flight.insert(path.clone()) {
            return;
        }
        self.preload_in_flight = Some(path.clone());
        let svg_renderer = cx.svg_renderer();
        let task_path = path.clone();
        let loader = cx
            .background_executor()
            .spawn_with_priority(Priority::Medium, async move {
                load_preload_image(&task_path, svg_renderer, budget)
            });
        cx.spawn(async move |this, cx| {
            let result = loader.await;
            let _ = this.update(cx, |this, cx| this.on_preload_done(path, result, cx));
        })
        .detach();
    }

    pub(super) fn on_preload_done(
        &mut self,
        path: PathBuf,
        result: Result<Option<LoadedImage>>,
        cx: &mut Context<Self>,
    ) {
        self.in_flight.remove(&path);
        if self.preload_in_flight.as_deref() == Some(path.as_path()) {
            self.preload_in_flight = None;
        }
        match result {
            Ok(Some(loaded)) => {
                let is_target = self.target.as_deref() == Some(path.as_path());
                let useful = is_target || self.is_neighbor_of_displayed(&path);
                if useful {
                    let LoadedImage {
                        image,
                        preview,
                        width,
                        height,
                        downsampled_from,
                        format_label,
                        file_size,
                    } = loaded;
                    self.cache_insert(
                        path.clone(),
                        image.clone(),
                        preview.clone(),
                        width,
                        height,
                        downsampled_from,
                        format_label.clone(),
                        file_size,
                        cx,
                    );
                    if is_target {
                        self.apply_displayed(
                            path,
                            image,
                            preview,
                            width,
                            height,
                            downsampled_from,
                            format_label,
                            file_size,
                            cx,
                        );
                    }
                }
            }
            Ok(None) | Err(_) => {
                self.preload_skipped.insert(path.clone());
                if self.target.as_deref() == Some(path.as_path()) {
                    self.request_decode(path, Priority::High, true, cx);
                }
            }
        }
        self.preload_neighbors(cx);
    }

    pub(super) fn is_neighbor_of_displayed(&self, path: &Path) -> bool {
        let Some(current) = self.displayed.as_ref().map(|displayed| &displayed.path) else {
            return false;
        };
        let Some(index) = self.entries.iter().position(|entry| entry == current) else {
            return false;
        };
        (index > 0 && self.entries[index - 1] == path)
            || (index + 1 < self.entries.len() && self.entries[index + 1] == path)
    }
}
