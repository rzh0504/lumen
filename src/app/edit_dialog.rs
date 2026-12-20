use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, Corners, CursorStyle, Div, Edges,
    Entity, Focusable, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder,
    Pixels, Point, RenderImage, Stateful, Window, canvas, div, point, prelude::*, px, quad, rgb,
    size,
};
use lumen::core::decode::RasterImage;
use lumen::core::edit;
use lumen::core::view::{PointF, ZoomMode};

use super::dialogs::dialog_button;
use super::text_input::TextInput;
use super::{LumenApp, raster_to_render_image};
use crate::theme::*;

const EDIT_COLORS: [[u8; 3]; 6] = [
    [255, 59, 48],
    [255, 204, 0],
    [52, 199, 89],
    [10, 132, 255],
    [255, 255, 255],
    [0, 0, 0],
];
const EDIT_STROKES: [u32; 3] = [2, 4, 8];
const EDIT_TEXT_SIZES: [u32; 3] = [22, 34, 52];
const HISTORY_MAX_STEPS: usize = 12;
const HISTORY_BYTE_BUDGET: usize = 128 * 1024 * 1024;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditTool {
    None,
    Crop,
    Mosaic,
    Rect,
    Ellipse,
    Arrow,
    Text,
}

impl EditTool {
    fn label(self) -> &'static str {
        match self {
            EditTool::None => "选择",
            EditTool::Crop => "裁剪",
            EditTool::Mosaic => "马赛克",
            EditTool::Rect => "矩形",
            EditTool::Ellipse => "椭圆",
            EditTool::Arrow => "箭头",
            EditTool::Text => "文字",
        }
    }

    fn is_annotation(self) -> bool {
        matches!(
            self,
            EditTool::Rect | EditTool::Ellipse | EditTool::Arrow | EditTool::Text
        )
    }

    fn hint(self) -> &'static str {
        match self {
            EditTool::None => "选择工具后在图片上操作；可撤销或重置",
            EditTool::Crop => "在图片上拖动框选裁剪区域，松开即裁剪",
            EditTool::Mosaic => "在图片上拖动框选区域，松开即打马赛克",
            EditTool::Rect | EditTool::Ellipse | EditTool::Arrow => "在图片上拖动绘制，松开生效",
            EditTool::Text => "输入文字后，点击图片放置",
        }
    }
}

pub(super) struct EditDialog {
    source: PathBuf,
    preview: Arc<RenderImage>,
    initial: Arc<RenderImage>,
    width: u32,
    height: u32,
    initial_width: u32,
    initial_height: u32,
    history: Vec<(u32, u32, Arc<RenderImage>)>,
    history_bytes: usize,
    tool: EditTool,
    color_index: usize,
    width_index: usize,
    text_input: Entity<TextInput>,
    drag: Option<((f32, f32), (f32, f32))>,
    canvas_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    error: Option<String>,
    dirty: bool,
}

impl EditDialog {
    fn push_history(&mut self) {
        let size = self.width as usize * self.height as usize * 4;
        if size > HISTORY_BYTE_BUDGET / 2 {
            return;
        }
        let snapshot = self.preview.clone();
        while !self.history.is_empty()
            && (self.history.len() >= HISTORY_MAX_STEPS
                || self.history_bytes + size > HISTORY_BYTE_BUDGET)
        {
            let (_, _, old) = self.history.remove(0);
            let old_size = old.size(0);
            self.history_bytes = self
                .history_bytes
                .saturating_sub(old_size.width.0.max(0) as usize * old_size.height.0.max(0) as usize * 4);
        }
        self.history_bytes += size;
        self.history.push((self.width, self.height, snapshot));
    }

    fn set_image(&mut self, width: u32, height: u32, bgra: Vec<u8>) -> bool {
        match raster_to_render_image(RasterImage {
            width,
            height,
            bgra,
            downsampled_from: None,
        }) {
            Ok(preview) => {
                self.preview = preview;
                self.width = width;
                self.height = height;
                self.drag = None;
                self.dirty = self.preview.id != self.initial.id;
                true
            }
            Err(err) => {
                self.error = Some(format!("{err:#}"));
                false
            }
        }
    }

    fn apply_transform(
        &mut self,
        op: impl FnOnce(u32, u32, &[u8]) -> anyhow::Result<(u32, u32, Vec<u8>)>,
    ) {
        let result = {
            let Some(bytes) = self.preview.as_bytes(0) else {
                return;
            };
            op(self.width, self.height, bytes)
        };
        match result {
            Ok((width, height, bgra)) => {
                self.push_history();
                self.error = None;
                if !self.set_image(width, height, bgra) {
                    self.history.pop();
                }
            }
            Err(err) => self.error = Some(format!("{err:#}")),
        }
    }

    fn apply_draw(&mut self, draw: impl FnOnce(&mut [u8], u32, u32)) {
        let Some(bytes) = self.preview.as_bytes(0) else {
            return;
        };
        let mut buf = bytes.to_vec();
        let (width, height) = (self.width, self.height);
        draw(&mut buf, width, height);
        self.push_history();
        self.error = None;
        if !self.set_image(width, height, buf) {
            self.history.pop();
        }
    }

    fn undo(&mut self) {
        if let Some((width, height, preview)) = self.history.pop() {
            let size = preview.size(0);
            self.history_bytes = self.history_bytes.saturating_sub(
                size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4,
            );
            self.error = None;
            self.preview = preview;
            self.width = width;
            self.height = height;
            self.drag = None;
            self.dirty = self.preview.id != self.initial.id;
        }
    }

    fn reset(&mut self) {
        self.preview = self.initial.clone();
        self.width = self.initial_width;
        self.height = self.initial_height;
        self.history.clear();
        self.history_bytes = 0;
        self.error = None;
        self.drag = None;
        self.dirty = false;
    }

    fn stroke(&self) -> u32 {
        EDIT_STROKES[self.width_index.min(EDIT_STROKES.len() - 1)]
    }

    fn color(&self) -> [u8; 3] {
        EDIT_COLORS[self.color_index.min(EDIT_COLORS.len() - 1)]
    }
}

impl LumenApp {
    pub(super) fn open_edit_dialog(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        if self.settings_open || self.modal_open() {
            return;
        }
        if self.borderless {
            self.set_info_notice("请先退出无边框模式（Esc / F10）再编辑".into(), cx);
            return;
        }
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let Some(displayed) = self
            .displayed
            .as_ref()
            .filter(|displayed| displayed.path == path)
        else {
            return;
        };
        if displayed.image.frame_count() > 1 {
            self.set_info_notice("暂不支持编辑动图或多帧图片".into(), cx);
            return;
        }
        let Some(bytes) = displayed.image.as_bytes(0) else {
            return;
        };
        let (width, height) = (displayed.width, displayed.height);
        if bytes.len() != width as usize * height as usize * 4 {
            return;
        }
        let preview = displayed.image.clone();
        let initial = preview.clone();
        let text_input = cx.new(|cx| TextInput::new(cx, ""));
        self.menu_open = false;
        self.context_menu = None;
        self.dismiss_zoom_menu(cx);
        self.edit_dialog = Some(EditDialog {
            source: path,
            preview,
            initial,
            width,
            height,
            initial_width: width,
            initial_height: height,
            history: Vec::new(),
            history_bytes: 0,
            tool: EditTool::None,
            color_index: 0,
            width_index: 1,
            text_input,
            drag: None,
            canvas_bounds: Rc::new(RefCell::new(None)),
            error: None,
            dirty: false,
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn cancel_edit_dialog(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        if self.edit_dialog.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn confirm_edit_dialog(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        let Some(dialog) = self.edit_dialog.take() else {
            return;
        };
        if !dialog.dirty {
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let format_label = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.format_label.clone())
            .unwrap_or_default();
        let file_size = self
            .displayed
            .as_ref()
            .map(|displayed| displayed.file_size)
            .unwrap_or(0);
        self.edited_paths.insert(path.clone());
        if let Some(displayed) = self.displayed.as_mut() {
            displayed.path = path.clone();
            displayed.image = dialog.preview.clone();
            displayed.preview = None;
            displayed.width = dialog.width;
            displayed.height = dialog.height;
            displayed.downsampled_from = None;
            displayed.file_size = file_size;
            displayed.edited = true;
        }
        self.tile_cache.borrow_mut().entries.clear();
        self.zoom = ZoomMode::Fit;
        self.pan = PointF::default();
        self.drag = None;
        self.cancel_zoom_animation();
        self.dismiss_zoom_menu(cx);
        self.context_menu = None;
        self.menu_open = false;
        self.cache_insert(
            path.clone(),
            dialog.preview.clone(),
            None,
            dialog.width,
            dialog.height,
            None,
            format_label,
            file_size,
            cx,
        );
        self.request_display_preview(path, dialog.preview.clone(), cx);
        self.ensure_visible_thumbs(cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
        self.open_save_dialog(window, cx);
    }

    fn select_edit_tool(
        &mut self,
        tool: EditTool,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        let text_input = {
            let Some(dialog) = self.edit_dialog.as_mut() else {
                return;
            };
            dialog.tool = tool;
            dialog.drag = None;
            dialog.error = None;
            if tool == EditTool::Text {
                Some(dialog.text_input.clone())
            } else {
                None
            }
        };
        if let Some(input) = text_input {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn edit_rotate(&mut self, clockwise: bool, cx: &mut Context<LumenApp>) {
        let Some(dialog) = self.edit_dialog.as_mut() else {
            return;
        };
        if clockwise {
            dialog.apply_transform(edit::rotate_90_cw);
        } else {
            dialog.apply_transform(edit::rotate_90_ccw);
        }
        cx.notify();
    }

    fn edit_flip(&mut self, horizontal: bool, cx: &mut Context<LumenApp>) {
        let Some(dialog) = self.edit_dialog.as_mut() else {
            return;
        };
        if horizontal {
            dialog.apply_transform(edit::flip_horizontal);
        } else {
            dialog.apply_transform(edit::flip_vertical);
        }
        cx.notify();
    }

    fn edit_undo(&mut self, cx: &mut Context<LumenApp>) {
        if let Some(dialog) = self.edit_dialog.as_mut() {
            dialog.undo();
        }
        cx.notify();
    }

    fn edit_reset(&mut self, cx: &mut Context<LumenApp>) {
        if let Some(dialog) = self.edit_dialog.as_mut() {
            dialog.reset();
        }
        cx.notify();
    }

    fn begin_edit_pointer(&mut self, event: &MouseDownEvent, cx: &mut Context<LumenApp>) {
        let Some(dialog) = self.edit_dialog.as_mut() else {
            return;
        };
        if event.button != MouseButton::Left {
            return;
        }
        let Some((ix, iy)) = canvas_to_image(dialog, event.position) else {
            return;
        };
        match dialog.tool {
            EditTool::None => {}
            EditTool::Text => {
                let text = dialog.text_input.read(cx).text().trim().to_string();
                if text.is_empty() {
                    dialog.error = Some("请先在上方输入标注文字".into());
                    cx.notify();
                    return;
                }
                let base = EDIT_TEXT_SIZES[dialog.width_index.min(EDIT_TEXT_SIZES.len() - 1)];
                let scale = (dialog.width.min(dialog.height) as f32 / 1000.0).clamp(0.6, 3.0);
                let font_px = ((base as f32) * scale).round().max(10.0) as u32;
                let color = dialog.color();
                match crate::platform::render_text_patch(&text, font_px, color) {
                    Ok((patch_width, patch_height, patch)) => {
                        dialog.error = None;
                        dialog.apply_draw(|buf, width, height| {
                            let _ = edit::composite_rgba(
                                buf,
                                width,
                                height,
                                ix.round() as i32 - 2,
                                iy.round() as i32 - 2,
                                patch_width,
                                patch_height,
                                &patch,
                            );
                        });
                    }
                    Err(err) => dialog.error = Some(format!("生成文字失败：{err:#}")),
                }
            }
            _ => {
                dialog.drag = Some(((ix, iy), (ix, iy)));
                dialog.error = None;
            }
        }
        cx.notify();
    }

    pub(super) fn drag_edit_dialog(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<LumenApp>,
    ) -> bool {
        let Some(dialog) = self.edit_dialog.as_mut() else {
            return false;
        };
        if dialog.drag.is_none() {
            return false;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            return true;
        }
        if let Some((current_x, current_y)) = canvas_to_image(dialog, event.position)
            && let Some((_, current)) = dialog.drag.as_mut()
        {
            *current = (current_x, current_y);
            cx.notify();
        }
        true
    }

    pub(super) fn finish_edit_dialog_drag(&mut self, cx: &mut Context<LumenApp>) {
        let Some(dialog) = self.edit_dialog.as_mut() else {
            return;
        };
        let Some(((x0, y0), (x1, y1))) = dialog.drag.take() else {
            return;
        };
        match dialog.tool {
            EditTool::Crop => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, dialog.width, dialog.height)
                    && rect.width >= 2
                    && rect.height >= 2
                {
                    dialog.apply_transform(|width, height, bytes| {
                        edit::crop(width, height, bytes, rect)
                    });
                }
            }
            EditTool::Mosaic => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, dialog.width, dialog.height)
                    && rect.width >= 4
                    && rect.height >= 4
                {
                    let block = (dialog.width.min(dialog.height) / 70).clamp(6, 40);
                    dialog.apply_draw(|buf, width, height| {
                        edit::mosaic(buf, width, height, rect, block)
                    });
                }
            }
            EditTool::Rect => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, dialog.width, dialog.height)
                    && rect.width >= 2
                    && rect.height >= 2
                {
                    let thickness = dialog.stroke();
                    let color = dialog.color();
                    dialog.apply_draw(|buf, width, height| {
                        edit::draw_rect_outline(buf, width, height, rect, thickness, color)
                    });
                }
            }
            EditTool::Ellipse => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, dialog.width, dialog.height)
                    && rect.width >= 2
                    && rect.height >= 2
                {
                    let thickness = dialog.stroke();
                    let color = dialog.color();
                    dialog.apply_draw(|buf, width, height| {
                        edit::draw_ellipse_outline(buf, width, height, rect, thickness, color)
                    });
                }
            }
            EditTool::Arrow => {
                if (x1 - x0).hypot(y1 - y0) >= 3.0 {
                    let thickness = dialog.stroke();
                    let color = dialog.color();
                    dialog.apply_draw(|buf, width, height| {
                        edit::draw_arrow(buf, width, height, (x0, y0), (x1, y1), thickness, color)
                    });
                }
            }
            EditTool::None | EditTool::Text => {}
        }
        cx.notify();
    }
}

fn fit_image_rect(
    bounds: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
) -> (f32, f32, f32, f32, f32) {
    let box_width = f32::from(bounds.size.width);
    let box_height = f32::from(bounds.size.height);
    if image_width <= 0.0 || image_height <= 0.0 || box_width <= 0.0 || box_height <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0, 1.0);
    }
    let scale = (box_width / image_width).min(box_height / image_height);
    let draw_width = image_width * scale;
    let draw_height = image_height * scale;
    let left = f32::from(bounds.origin.x) + (box_width - draw_width) / 2.0;
    let top = f32::from(bounds.origin.y) + (box_height - draw_height) / 2.0;
    (left, top, draw_width, draw_height, scale)
}

fn canvas_to_image(dialog: &EditDialog, position: Point<Pixels>) -> Option<(f32, f32)> {
    let bounds = (*dialog.canvas_bounds.borrow())?;
    let (left, top, _, _, scale) =
        fit_image_rect(bounds, dialog.width as f32, dialog.height as f32);
    if scale <= 0.0 {
        return None;
    }
    let x = ((f32::from(position.x) - left) / scale).clamp(0.0, dialog.width as f32);
    let y = ((f32::from(position.y) - top) / scale).clamp(0.0, dialog.height as f32);
    Some((x, y))
}

fn color_hex(color: [u8; 3]) -> u32 {
    ((color[0] as u32) << 16) | ((color[1] as u32) << 8) | color[2] as u32
}

fn click(
    cx: &Context<LumenApp>,
    f: impl Fn(&mut LumenApp, &mut Context<LumenApp>) + 'static,
) -> ClickHandler {
    Box::new(cx.listener(move |this: &mut LumenApp, _: &ClickEvent, _window, cx| f(this, cx)))
}

fn chip(
    id: (&'static str, usize),
    label: &'static str,
    selected: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let mut element = div()
        .id(id)
        .h(px(26.))
        .px(px(9.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(if selected {
            palette().accent
        } else {
            palette().border_strong
        }))
        .bg(rgb(if selected {
            palette().surface_active
        } else {
            palette().control_bg
        }))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .text_color(rgb(if selected {
            palette().text
        } else {
            palette().text_secondary
        }))
        .child(label);
    if enabled {
        element = element
            .cursor_pointer()
            .hover(|style| style.bg(rgb(palette().item_hover)))
            .on_click(on_click);
    } else {
        element = element.opacity(0.45);
    }
    element
}

pub(super) fn render(
    app: &mut LumenApp,
    window: &Window,
    cx: &mut Context<LumenApp>,
) -> AnyElement {
    let (
        width,
        height,
        preview,
        tool,
        color,
        color_index,
        width_index,
        thickness,
        drag,
        can_undo,
        dirty,
        error,
        text_input,
        canvas_bounds,
        source_name,
        canvas_bg,
    ) = {
        let Some(dialog) = app.edit_dialog.as_ref() else {
            return div().into_any_element();
        };
        (
            dialog.width,
            dialog.height,
            dialog.preview.clone(),
            dialog.tool,
            dialog.color(),
            dialog.color_index,
            dialog.width_index,
            dialog.stroke(),
            dialog.drag,
            !dialog.history.is_empty(),
            dialog.dirty,
            dialog.error.clone(),
            dialog.text_input.clone(),
            dialog.canvas_bounds.clone(),
            super::display_name(&dialog.source),
            canvas_color(app.settings.canvas),
        )
    };
    let _ = thickness;
    let viewport = window.viewport_size();
    let card_width = (f32::from(viewport.width) - 56.0).clamp(360.0, 980.0);
    let card_height = (f32::from(viewport.height) - 56.0).clamp(300.0, 720.0);

    let scrim = div()
        .id("edit-scrim")
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .occlude()
        .bg(rgb(0x000000).opacity(0.45))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.cancel_edit_dialog(window, cx);
            }),
        );

    let transform_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(chip(
            ("edit-op", 0),
            "左转",
            false,
            true,
            click(cx, |this, cx| this.edit_rotate(false, cx)),
        ))
        .child(chip(
            ("edit-op", 1),
            "右转",
            false,
            true,
            click(cx, |this, cx| this.edit_rotate(true, cx)),
        ))
        .child(chip(
            ("edit-op", 2),
            "水平镜像",
            false,
            true,
            click(cx, |this, cx| this.edit_flip(true, cx)),
        ))
        .child(chip(
            ("edit-op", 3),
            "垂直镜像",
            false,
            true,
            click(cx, |this, cx| this.edit_flip(false, cx)),
        ))
        .child(
            div()
                .w(px(1.))
                .h(px(18.))
                .bg(rgb(palette().border_strong))
                .mx(px(4.)),
        )
        .child(chip(
            ("edit-op", 4),
            "撤销",
            false,
            can_undo,
            click(cx, |this, cx| this.edit_undo(cx)),
        ))
        .child(chip(
            ("edit-op", 5),
            "重置",
            false,
            dirty,
            click(cx, |this, cx| this.edit_reset(cx)),
        ));

    let tool_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .w(px(64.))
                .flex_none()
                .text_size(px(12.5))
                .text_color(rgb(palette().text_secondary))
                .child("工具"),
        )
        .child(chip(
            ("edit-tool", 0),
            EditTool::Crop.label(),
            tool == EditTool::Crop,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.select_edit_tool(EditTool::Crop, window, cx)
            }),
        ))
        .child(chip(
            ("edit-tool", 1),
            EditTool::Mosaic.label(),
            tool == EditTool::Mosaic,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.select_edit_tool(EditTool::Mosaic, window, cx)
            }),
        ))
        .child(chip(
            ("edit-tool", 2),
            EditTool::Rect.label(),
            tool == EditTool::Rect,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.select_edit_tool(EditTool::Rect, window, cx)
            }),
        ))
        .child(chip(
            ("edit-tool", 3),
            EditTool::Ellipse.label(),
            tool == EditTool::Ellipse,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.select_edit_tool(EditTool::Ellipse, window, cx)
            }),
        ))
        .child(chip(
            ("edit-tool", 4),
            EditTool::Arrow.label(),
            tool == EditTool::Arrow,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.select_edit_tool(EditTool::Arrow, window, cx)
            }),
        ))
        .child(chip(
            ("edit-tool", 5),
            EditTool::Text.label(),
            tool == EditTool::Text,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.select_edit_tool(EditTool::Text, window, cx)
            }),
        ));

    let mut palette_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .w(px(64.))
                .flex_none()
                .text_size(px(12.5))
                .text_color(rgb(palette().text_secondary))
                .child("样式"),
        );
    for (index, [r, g, b]) in EDIT_COLORS.iter().enumerate() {
        palette_row = palette_row.child(
            div()
                .id(("edit-color", index))
                .size(px(20.))
                .rounded(px(3.))
                .bg(rgb(color_hex([*r, *g, *b])))
                .border_1()
                .border_color(rgb(if index == color_index {
                    palette().accent
                } else {
                    palette().border_strong
                }))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                        if let Some(dialog) = this.edit_dialog.as_mut() {
                            dialog.color_index = index;
                            cx.notify();
                        }
                    }),
                ),
        );
    }
    palette_row = palette_row.child(
        div()
            .w(px(1.))
            .h(px(18.))
            .bg(rgb(palette().border_strong))
            .mx(px(2.)),
    );
    for (index, label) in ["细", "中", "粗"].iter().enumerate() {
        palette_row = palette_row.child(chip(
            ("edit-stroke", index),
            label,
            width_index == index,
            true,
            click(cx, move |this, cx| {
                if let Some(dialog) = this.edit_dialog.as_mut() {
                    dialog.width_index = index;
                    cx.notify();
                }
            }),
        ));
    }
    if tool == EditTool::Text {
        palette_row = palette_row.child(
            div()
                .flex_1()
                .min_w(px(140.))
                .h(px(26.))
                .px(px(7.))
                .rounded(px(4.))
                .bg(rgb(palette().control_bg))
                .border_1()
                .border_color(rgb(palette().border_strong))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .line_height(px(18.))
                .text_color(rgb(palette().text))
                .child(text_input),
        );
    }

    let preview_for_paint = preview.clone();
    let bounds_slot = canvas_bounds.clone();
    let image_w = width as f32;
    let image_h = height as f32;
    let tool_overlay = tool;
    let color_overlay = color;
    let cursor = if tool == EditTool::None {
        CursorStyle::Arrow
    } else {
        CursorStyle::Crosshair
    };
    let canvas_element = div()
        .id("edit-canvas")
        .relative()
        .flex_1()
        .min_h(px(140.))
        .rounded(px(4.))
        .overflow_hidden()
        .border_1()
        .border_color(rgb(palette().border))
        .bg(rgb(canvas_bg))
        .cursor(cursor)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                this.begin_edit_pointer(event, cx)
            }),
        )
        .child(
            div().absolute().left_0().top_0().size_full().child(
            canvas(
                move |bounds, _, _| {
                    *bounds_slot.borrow_mut() = Some(bounds);
                },
                move |bounds, _, window, _| {
                    let (left, top, draw_width, draw_height, scale) =
                        fit_image_rect(bounds, image_w, image_h);
                    if draw_width <= 0.0 || draw_height <= 0.0 {
                        return;
                    }
                    let image_bounds = Bounds {
                        origin: point(px(left), px(top)),
                        size: size(px(draw_width), px(draw_height)),
                    };
                    let _ = window.paint_image(
                        bounds,
                        image_bounds,
                        Corners::default(),
                        preview_for_paint,
                        0,
                        false,
                    );
                    let Some(((x0, y0), (x1, y1))) = drag else {
                        return;
                    };
                    let map_point = |x: f32, y: f32| {
                        point(px(left + x * scale), px(top + y * scale))
                    };
                    match tool_overlay {
                        EditTool::Crop | EditTool::Mosaic | EditTool::Rect => {
                            let p0 = map_point(x0.min(x1), y0.min(y1));
                            let p1 = map_point(x0.max(x1), y0.max(y1));
                            let rect_bounds = Bounds::from_corners(p0, p1);
                            let transparent = rgb(0x000000).opacity(0.0);
                            let (fill, border) = if tool_overlay == EditTool::Rect {
                                (transparent, rgb(color_hex(color_overlay)))
                            } else {
                                (
                                    rgb(palette().accent).opacity(0.12),
                                    rgb(palette().accent),
                                )
                            };
                            window.paint_quad(quad(
                                rect_bounds,
                                Corners::default(),
                                fill,
                                Edges::all(px(2.)),
                                border,
                                BorderStyle::Solid,
                            ));
                        }
                        EditTool::Ellipse => {
                            let xmin = x0.min(x1);
                            let xmax = x0.max(x1);
                            let ymin = y0.min(y1);
                            let ymax = y0.max(y1);
                            let cx = (xmin + xmax) / 2.0;
                            let cy = (ymin + ymax) / 2.0;
                            let rx = (xmax - xmin) / 2.0;
                            let ry = (ymax - ymin) / 2.0;
                            if rx < 0.5 || ry < 0.5 {
                                return;
                            }
                            let mut builder = PathBuilder::stroke(px(2.));
                            for step in 0..=64 {
                                let angle =
                                    std::f32::consts::TAU * step as f32 / 64.0;
                                let p = map_point(
                                    cx + rx * angle.cos(),
                                    cy + ry * angle.sin(),
                                );
                                if step == 0 {
                                    builder.move_to(p);
                                } else {
                                    builder.line_to(p);
                                }
                            }
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, rgb(color_hex(color_overlay)));
                            }
                        }
                        EditTool::Arrow => {
                            let mut builder = PathBuilder::stroke(px(2.));
                            builder.move_to(map_point(x0, y0));
                            builder.line_to(map_point(x1, y1));
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, rgb(color_hex(color_overlay)));
                            }
                        }
                        _ => {}
                    }
                },
            )
            .size_full(),
            ),
        );

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .flex_1()
        .min_h(px(0.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .child("编辑"),
                )
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(rgb(palette().text_muted))
                        .child(source_name),
                ),
        )
        .child(transform_row)
        .child(tool_row);
    if tool.is_annotation() {
        body = body.child(palette_row);
    }
    body = body.child(
        div()
            .text_size(px(11.5))
            .text_color(rgb(palette().text_muted))
            .child(tool.hint()),
    );
    body = body.child(canvas_element);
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
            .child(dialog_button(
                "edit-cancel",
                "取消",
                false,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.cancel_edit_dialog(window, cx);
                }),
            ))
            .child(dialog_button(
                "edit-save",
                "保存…",
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.confirm_edit_dialog(window, cx);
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
                        .id("edit-dialog")
                        .w(px(card_width))
                        .h(px(card_height))
                        .flex()
                        .flex_col()
                        .occlude()
                        .rounded(px(6.))
                        .bg(rgb(palette().surface_elevated))
                        .border_1()
                        .border_color(rgb(palette().border_strong))
                        .shadow_lg()
                        .p(px(16.))
                        .child(body),
                ),
        )
        .into_any_element()
}
