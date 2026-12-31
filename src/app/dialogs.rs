use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, MouseButton, MouseDownEvent, Stateful,
    Window, div, prelude::*, px, rgb,
};
use lumen::core::{fileops, scan};

use super::text_input::TextInput;
use super::{LumenApp, display_name, paths_match};
use crate::theme::*;

pub(super) struct RenameDialog {
    path: PathBuf,
    input: Entity<TextInput>,
    error: Option<String>,
    renaming: bool,
}

impl LumenApp {
    pub(super) fn open_rename_dialog(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        if self.settings_open || self.borderless || self.modal_open() {
            return;
        }
        let Some(path) = self.file_action_path(cx) else {
            return;
        };
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| display_name(&path));
        let input = cx.new(|cx| TextInput::new(cx, stem));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.close_all_popovers(cx);
        self.rename_dialog = Some(RenameDialog {
            path,
            input,
            error: None,
            renaming: false,
        });
        cx.notify();
    }

    pub(super) fn cancel_rename_dialog(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        if self
            .rename_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.renaming)
        {
            return;
        }
        if self.rename_dialog.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn confirm_rename_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        if self
            .rename_dialog
            .as_ref()
            .is_none_or(|dialog| dialog.renaming)
        {
            return;
        }
        let Some(path) = self
            .rename_dialog
            .as_ref()
            .map(|dialog| dialog.path.clone())
        else {
            return;
        };
        let (stem, composing) = match self.rename_dialog.as_ref() {
            Some(dialog) => {
                let input = dialog.input.read(cx);
                (input.text().trim().to_string(), input.is_composing())
            }
            None => return,
        };
        if composing {
            return;
        }
        if let Some(message) = fileops::rename_stem_error(&stem) {
            self.set_rename_error(message.to_string(), cx);
            return;
        }
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            self.set_rename_error("无法定位文件所在文件夹".into(), cx);
            return;
        };
        let file_name = match path.extension() {
            Some(ext) if !ext.is_empty() => format!("{stem}.{}", ext.to_string_lossy()),
            _ => stem.clone(),
        };
        let new_path = parent.join(file_name);
        if new_path == path {
            self.cancel_rename_dialog(window, cx);
            return;
        }
        if let Some(dialog) = self.rename_dialog.as_mut() {
            dialog.renaming = true;
            dialog.error = None;
        }
        cx.notify();
        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let rename_from = path.clone();
            let rename_to = new_path.clone();
            let task = cx.background_executor().spawn(async move {
                if rename_to.exists() && !fileops::same_path_ignore_case(&rename_from, &rename_to) {
                    anyhow::bail!("已存在同名文件");
                }
                std::fs::rename(&rename_from, &rename_to)
                    .map_err(|err| anyhow::anyhow!("重命名失败：{err}"))
            });
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    let needs_decode = this
                        .target
                        .as_deref()
                        .is_some_and(|target| paths_match(target, &path))
                        && !this
                            .displayed
                            .as_ref()
                            .is_some_and(|displayed| paths_match(&displayed.path, &path));
                    this.apply_renamed_path(&path, &new_path, cx);
                    this.rename_dialog = None;
                    if needs_decode
                        && let Some(index) = this
                            .entries
                            .iter()
                            .position(|entry| paths_match(entry, &new_path))
                    {
                        this.show_index(index, cx);
                    }
                    this.set_info_notice(format!("已重命名为 {}", display_name(&new_path)), cx);
                    cx.defer(move |cx| {
                        let _ = window_handle.update(cx, |this, window, cx| {
                            window.focus(&this.focus_handle, cx);
                        });
                    });
                }
                Err(err) => {
                    if let Some(dialog) = this.rename_dialog.as_mut() {
                        dialog.renaming = false;
                        dialog.error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn set_rename_error(&mut self, message: String, cx: &mut Context<LumenApp>) {
        if let Some(dialog) = self.rename_dialog.as_mut() {
            dialog.error = Some(message);
            cx.notify();
        }
    }

    fn apply_renamed_path(&mut self, old: &Path, new: &Path, cx: &mut Context<LumenApp>) {
        for entry in &mut self.entries {
            if entry == old {
                *entry = new.to_path_buf();
            }
        }
        if self.entries.iter().any(|entry| entry == new) {
            let selected = self.target.as_ref().map(|selected| {
                if selected == old {
                    new.to_path_buf()
                } else {
                    selected.clone()
                }
            });
            scan::sort_paths_naturally(&mut self.entries);
            if let Some(index) = selected
                .as_ref()
                .and_then(|selected| self.entries.iter().position(|entry| entry == selected))
            {
                self.index = index;
            }
            self.ensure_visible_thumbs(cx);
        }
        if self.target.as_deref() == Some(old) {
            self.target = Some(new.to_path_buf());
        }
        if let Some(displayed) = self.displayed.as_mut()
            && displayed.path == old
        {
            displayed.path = new.to_path_buf();
        }
        if let Some(preview) = self.preview.as_mut()
            && preview.path == old
        {
            preview.path = new.to_path_buf();
        }
        if let Some(entry) = self.cache.remove(old) {
            self.cache.insert(new.to_path_buf(), entry);
        }
        if let Some(thumb) = self.thumbs.remove(old) {
            self.thumbs.insert(new.to_path_buf(), thumb);
        }
        if self.thumb_failed.remove(old) {
            self.thumb_failed.insert(new.to_path_buf());
        }
        self.preload_skipped.remove(old);
        self.in_flight.remove(old);
        if self.dir.is_none()
            && self.target.as_deref() == Some(new)
            && let Some(dir) = new.parent()
        {
            self.scan_neighbors(dir.to_owned(), new.to_owned(), cx);
        }
    }
}

pub(super) fn render(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> AnyElement {
    let Some(dialog) = app.rename_dialog.as_ref() else {
        return div().into_any_element();
    };
    let extension = dialog
        .path
        .extension()
        .filter(|ext| !ext.is_empty())
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let error = dialog.error.clone();
    let input = dialog.input.clone();

    let scrim = div()
        .id("rename-scrim")
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .occlude()
        .bg(rgb(0x000000).opacity(0.45))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.cancel_rename_dialog(window, cx);
            }),
        );
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(palette().text))
                .child("重命名"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(32.))
                        .px(px(8.))
                        .rounded(px(4.))
                        .bg(rgb(palette().control_bg))
                        .border_1()
                        .border_color(rgb(palette().border_strong))
                        .flex()
                        .items_center()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(rgb(palette().text))
                        .child(input),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(13.))
                        .text_color(rgb(palette().text_secondary))
                        .child(extension),
                ),
        );
    if let Some(error) = error {
        body = body.child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().danger))
                .child(error),
        );
    }
    body = body.child(
        div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .pt(px(4.))
            .child(dialog_button(
                "rename-cancel",
                "取消",
                false,
                cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                    this.cancel_rename_dialog(window, cx);
                }),
            ))
            .child(dialog_button(
                "rename-confirm",
                "确定",
                true,
                cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                    this.confirm_rename_dialog(window, cx);
                }),
            )),
    );

    div()
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .child(scrim)
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("rename-dialog")
                        .w(px(440.))
                        .occlude()
                        .rounded(px(6.))
                        .bg(rgb(palette().surface_elevated))
                        .border_1()
                        .border_color(rgb(palette().border_strong))
                        .shadow_lg()
                        .p(px(18.))
                        .child(body),
                ),
        )
        .into_any_element()
}

pub(super) fn dialog_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let (background, hover, border, text) = if primary {
        (
            palette().accent,
            palette().accent_hover,
            palette().accent,
            palette().accent_text,
        )
    } else {
        (
            palette().control_bg,
            palette().item_hover,
            palette().border_strong,
            palette().text,
        )
    };
    div()
        .id(id)
        .h(px(30.))
        .px(px(16.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(rgb(background))
        .border_1()
        .border_color(rgb(border))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(text))
        .hover(move |style| style.bg(rgb(hover)))
        .on_click(on_click)
        .child(label)
}
