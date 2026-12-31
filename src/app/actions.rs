use super::*;

impl LumenApp {
    // ----- menu / associations -----

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.is_menu_open() || self.is_zoom_menu_open() {
            self.close_all_popovers(cx);
        }
        cx.notify();
    }

    pub(super) fn register_associations(&mut self, cx: &mut Context<Self>) {
        let selected = self.settings.selected_association_ids();
        let extensions: Vec<&'static str> = formats::all_formats()
            .filter(|format| selected.iter().any(|id| id == format.id))
            .flat_map(|format| format.extensions.iter().copied())
            .collect();
        if extensions.is_empty() {
            self.set_error_notice("请先选择至少一种文件格式".into(), cx);
            return;
        }
        let count = selected.len();
        let task = cx
            .background_executor()
            .spawn(async move { crate::associations::register(&extensions) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice(
                    format!(
                        "已注册 {count} 种格式；如默认应用未切换，请点「设为默认…」或右键选择 Lumen"
                    ),
                    cx,
                ),
                Err(err) => this.set_error_notice(format!("注册文件关联失败：{err:#}"), cx),
            });
        })
        .detach();
    }

    pub(super) fn open_default_apps(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = crate::associations::open_default_apps_settings() {
            self.set_error_notice(format!("打开默认应用设置失败：{err:#}"), cx);
        }
    }

    pub(super) fn unregister_associations(&mut self, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { crate::associations::unregister() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice("已取消文件关联注册".into(), cx),
                Err(err) => this.set_error_notice(format!("取消文件关联注册失败：{err:#}"), cx),
            });
        })
        .detach();
    }

    // ----- context menu / file actions -----

    pub(super) fn current_path(&self) -> Option<&Path> {
        self.target.as_deref().or_else(|| {
            self.displayed
                .as_ref()
                .map(|displayed| displayed.path.as_path())
        })
    }

    pub(super) fn file_action_path(&mut self, cx: &mut Context<Self>) -> Option<PathBuf> {
        let displayed = self.displayed.as_ref().map(|image| image.path.as_path());
        let path = ready_file_path(self.target.as_deref(), displayed).map(Path::to_owned);
        if path.is_none() && self.target.is_some() {
            self.set_info_notice("图片仍在加载，请稍后再操作".into(), cx);
        }
        path
    }

    pub(super) fn modal_open(&self) -> bool {
        self.rename_dialog.is_some()
            || self.save_dialog.is_some()
            || self.update_dialog.is_some()
            || self.editor.is_some()
    }

    pub(super) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if matches!(self.popover, Some(Popover::Context { .. })) {
            self.popover = None;
            cx.notify();
        }
    }

    pub(super) fn collapse_edit_submenu(
        &mut self,
        _: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_context_edit_submenu(false, cx);
    }

    pub(super) fn set_context_edit_submenu(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(Popover::Context { edit_submenu, .. }) = self.popover.as_mut()
            && *edit_submenu != open
        {
            *edit_submenu = open;
            cx.notify();
        }
    }

    pub(super) fn is_menu_open(&self) -> bool {
        matches!(self.popover, Some(Popover::Main))
    }

    pub(super) fn is_zoom_menu_open(&self) -> bool {
        matches!(self.popover, Some(Popover::Zoom { .. }))
    }

    pub(super) fn toggle_main_menu(&mut self, cx: &mut Context<Self>) {
        if self.is_menu_open() {
            self.popover = None;
        } else {
            self.dismiss_zoom_menu(cx);
            self.popover = Some(Popover::Main);
        }
        cx.notify();
    }

    pub(super) fn context_menu_position(&self) -> Option<Point<Pixels>> {
        match self.popover {
            Some(Popover::Context { position, .. }) => Some(position),
            _ => None,
        }
    }

    pub(super) fn context_edit_submenu_open(&self) -> bool {
        matches!(
            self.popover,
            Some(Popover::Context {
                edit_submenu: true,
                ..
            })
        )
    }

    pub(super) fn restore_focus_after_zoom_menu(&mut self, cx: &mut Context<Self>) {
        let handle = self.window_handle;
        cx.defer(move |cx| {
            let _ = handle.update(cx, |this, window, cx| {
                if !this.modal_open() && !this.settings_open && !this.borderless {
                    window.focus(&this.focus_handle, cx);
                }
            });
        });
    }

    pub(super) fn close_all_popovers(&mut self, cx: &mut Context<Self>) {
        let had_zoom_input = matches!(self.popover.take(), Some(Popover::Zoom { .. }));
        if had_zoom_input {
            self.restore_focus_after_zoom_menu(cx);
        }
    }

    pub(super) fn on_viewer_right_click(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open
            || self.borderless
            || self.rename_dialog.is_some()
            || self.save_dialog.is_some()
            || self.current_path().is_none()
        {
            return;
        }
        self.dismiss_zoom_menu(cx);
        self.popover = Some(Popover::Context {
            position: event.position,
            edit_submenu: false,
        });
        cx.notify();
    }

    pub(super) fn on_context_backdrop_right(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open
            || self.borderless
            || self.rename_dialog.is_some()
            || self.save_dialog.is_some()
            || self.current_path().is_none()
        {
            self.close_context_menu(cx);
            return;
        }
        let viewport = viewport_size(window);
        let y = f32::from(event.position.y);
        let in_viewer = y >= TITLEBAR_HEIGHT && y <= viewport.height - BOTTOM_BAR_HEIGHT;
        if in_viewer {
            self.popover = Some(Popover::Context {
                position: event.position,
                edit_submenu: false,
            });
            cx.notify();
        } else {
            self.close_context_menu(cx);
        }
    }

    pub(super) fn on_copy_image(
        &mut self,
        _: &CopyImage,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.copy_current_image(cx);
    }

    pub(super) fn on_save_image_as(
        &mut self,
        _: &SaveImageAs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.open_save_dialog(window, cx);
    }

    pub(super) fn on_delete_image(
        &mut self,
        _: &DeleteImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.delete_current_image(window, cx);
    }

    pub(super) fn on_rename_image(
        &mut self,
        _: &RenameImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.open_rename_dialog(window, cx);
    }

    pub(super) fn on_edit_image(
        &mut self,
        _: &EditImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open || self.modal_open() {
            return;
        }
        self.open_editor(editor::EditTool::None, window, cx);
    }

    pub(super) fn on_confirm_rename(
        &mut self,
        _: &ConfirmRename,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rename_dialog.is_some() {
            self.confirm_rename_dialog(window, cx);
        } else if self.save_dialog.is_some() {
            self.confirm_save_dialog(cx);
        } else if self.is_zoom_menu_open() {
            self.apply_zoom_input(window, cx);
        }
    }

    pub(super) fn copy_current_image(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let Some(displayed) = self
            .displayed
            .as_ref()
            .filter(|displayed| paths_match(&displayed.path, &target))
        else {
            self.set_info_notice("图片仍在加载，请稍后再复制".into(), cx);
            return;
        };
        let frame_count = displayed.image.frame_count().max(1);
        let frame = if frame_count > 1 {
            self.anim_frame % frame_count
        } else {
            0
        };
        let image = displayed.image.clone();
        let size = image.size(frame);
        let width = size.width.0.max(0) as u32;
        let height = size.height.0.max(0) as u32;
        let executor = cx.background_executor().clone();
        let task = executor.spawn(async move {
            let bytes = image.as_bytes(frame).context("读取像素失败")?;
            let dib = fileops::clipboard_dib(width, height, bytes)?;
            let png = fileops::clipboard_png(width, height, bytes)?;
            Ok::<_, anyhow::Error>((dib, png))
        });
        let copied_path = target;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let still_current = this
                .update(cx, |this, _| {
                    this.current_path()
                        .is_some_and(|current| paths_match(current, &copied_path))
                        && this
                            .displayed
                            .as_ref()
                            .is_some_and(|displayed| paths_match(&displayed.path, &copied_path))
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let result = match result {
                Ok((dib, png)) => {
                    executor
                        .spawn(async move { crate::platform::copy_image_to_clipboard(&dib, &png) })
                        .await
                }
                Err(err) => Err(err),
            };
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice("已复制图片".into(), cx),
                Err(err) => this.set_error_notice(format!("复制图片失败：{err:#}"), cx),
            });
        })
        .detach();
    }

    pub(super) fn copy_current_path(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_path() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
        self.set_info_notice("已复制文件路径".into(), cx);
    }

    pub(super) fn reveal_current_in_explorer(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        cx.reveal_path(&path);
    }

    pub(super) fn delete_current_image(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.file_action_path(cx) else {
            return;
        };
        self.close_all_popovers(cx);
        let task_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { crate::platform::recycle_path(&task_path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.on_current_image_deleted(path, result, cx);
            });
        })
        .detach();
    }

    pub(super) fn on_current_image_deleted(
        &mut self,
        path: PathBuf,
        result: Result<()>,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = result {
            let message = format!("删除 {} 失败：{err:#}", display_name(&path));
            self.set_error_notice(message, cx);
            return;
        }
        let selected_path = self.current_path().map(Path::to_path_buf);
        let removed = self.entries.iter().position(|entry| entry == &path);
        if let Some(entry) = self.cache.remove(&path) {
            self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
            self.drop_cache_entry(entry, cx);
        }
        if let Some(thumb) = self.thumbs.remove(&path)
            && self
                .preview
                .as_ref()
                .is_none_or(|preview| preview.image.id != thumb.id)
        {
            cx.drop_image(thumb, None);
        }
        self.thumb_failed.remove(&path);
        self.preload_skipped.remove(&path);
        self.edited_paths.remove(&path);
        self.in_flight.remove(&path);
        let Some(index) = removed else {
            self.set_info_notice(format!("已删除 {}", display_name(&path)), cx);
            return;
        };
        let selection =
            delete_selection_after_removal(&self.entries, index, &path, selected_path.as_deref());
        self.entries.remove(index);
        if self.entries.is_empty() && matches!(selection, DeleteSelection::DeletedSelected(_)) {
            if let Some(displayed) = self.displayed.take() {
                if !self.cache_uses_image(displayed.image.id) {
                    cx.drop_image(displayed.image, None);
                }
                if let Some(preview) = displayed.preview
                    && !self.cache_uses_image(preview.id)
                {
                    cx.drop_image(preview, None);
                }
            }
            self.target = None;
            self.clear_preview(cx);
            self.dir = None;
            self.index = 0;
            self.filmstrip_visible = false;
            self.drag = None;
            self.sticker_drag = None;
            self.clear_tile_cache(cx);
            self.reset_thumbs(cx);
            for (_, entry) in self.cache.drain() {
                cx.drop_image(entry.image, None);
                if let Some(preview) = entry.preview {
                    cx.drop_image(preview, None);
                }
            }
            self.cache_bytes = 0;
            self.anim_frame = 0;
            self.anim_generation += 1;
            self.anim_running = false;
            self.sync_animation(cx);
            if self.borderless {
                self.leave_borderless_if_empty(cx);
            }
            self.set_info_notice(
                format!("已删除 {}，文件夹已没有图片", display_name(&path)),
                cx,
            );
            cx.notify();
            return;
        }
        match selection {
            DeleteSelection::DeletedSelected(Some(next)) => self.show_index(next, cx),
            DeleteSelection::DeletedSelected(None) => {}
            DeleteSelection::Preserve(Some(selected_index)) => {
                self.index = selected_index;
                self.ensure_visible_thumbs(cx);
                cx.notify();
            }
            DeleteSelection::Preserve(None) => {}
        }
        self.set_info_notice(format!("已删除 {}", display_name(&path)), cx);
        cx.notify();
    }

    pub(super) fn set_current_wallpaper(&mut self, cx: &mut Context<Self>) {
        let Some(displayed) = self.displayed.as_ref() else {
            return;
        };
        let frame_count = displayed.image.frame_count().max(1);
        let frame = if frame_count > 1 {
            self.anim_frame % frame_count
        } else {
            0
        };
        let image = displayed.image.clone();
        let size = image.size(frame);
        let width = size.width.0.max(0) as u32;
        let height = size.height.0.max(0) as u32;
        let task = cx.background_executor().spawn(async move {
            let bytes = image.as_bytes(frame).context("读取像素失败")?;
            let bmp = fileops::wallpaper_bmp(width, height, bytes)?;
            let dir = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("lumen");
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("创建目录失败：{}", dir.display()))?;
            let target = dir.join("wallpaper.bmp");
            std::fs::write(&target, bmp)
                .with_context(|| format!("写入壁纸失败：{}", target.display()))?;
            crate::platform::set_wallpaper(&target)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.set_info_notice("已设为桌面壁纸".into(), cx),
                Err(err) => this.set_error_notice(format!("设置壁纸失败：{err:#}"), cx),
            });
        })
        .detach();
    }
}
