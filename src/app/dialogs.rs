use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, MouseButton, MouseDownEvent,
    Stateful, Window, div, prelude::*, px, rgb,
};
use lumen::core::fileops;

use super::text_input::TextInput;
use super::{LumenApp, display_name};
use crate::theme::*;

pub(super) struct RenameDialog {
    path: PathBuf,
    input: Entity<TextInput>,
    error: Option<String>,
}

impl LumenApp {
    pub(super) fn open_rename_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        if self.settings_open || self.borderless || self.modal_open() {
            return;
        }
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| display_name(&path));
        let input = cx.new(|cx| TextInput::new(cx, stem));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.menu_open = false;
        self.zoom_menu_open = false;
        self.zoom_input = None;
        self.zoom_input_error = false;
        self.context_menu = None;
        self.context_edit_submenu = false;
        self.rename_dialog = Some(RenameDialog {
            path,
            input,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn cancel_rename_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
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
        let Some(path) = self.rename_dialog.as_ref().map(|dialog| dialog.path.clone()) else {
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
        if new_path.exists() && !fileops::same_path_ignore_case(&path, &new_path) {
            self.set_rename_error("已存在同名文件".into(), cx);
            return;
        }
        match std::fs::rename(&path, &new_path) {
            Ok(()) => {
                self.apply_renamed_path(&path, &new_path);
                self.rename_dialog = None;
                window.focus(&self.focus_handle, cx);
                self.set_info_notice(format!("已重命名为 {}", display_name(&new_path)), cx);
            }
            Err(err) => self.set_rename_error(format!("重命名失败：{err}"), cx),
        }
    }

    fn set_rename_error(&mut self, message: String, cx: &mut Context<LumenApp>) {
        if let Some(dialog) = self.rename_dialog.as_mut() {
            dialog.error = Some(message);
            cx.notify();
        }
    }

    fn apply_renamed_path(&mut self, old: &Path, new: &Path) {
        for entry in &mut self.entries {
            if entry == old {
                *entry = new.to_path_buf();
            }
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
        if self.edited_paths.remove(old) {
            self.edited_paths.insert(new.to_path_buf());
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
