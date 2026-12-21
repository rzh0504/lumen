use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, Corners, CursorStyle, Div, Edges,
    Entity, Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, RenderImage, Rgba, Stateful, Window, canvas, div, point,
    prelude::*, px, quad, rgb, size, svg, transparent_black,
};
use lumen::core::decode::RasterImage;
use lumen::core::edit;
use lumen::core::view::{self, SizeF};

use super::dialogs::dialog_button;
use super::text_input::TextInput;
use super::{LumenApp, TITLEBAR_HEIGHT, raster_to_render_image};
use crate::assets::*;
use crate::theme::*;

pub(super) const TOOL_SUBMENU_WIDTH: f32 = 196.0;
pub(super) const TOOL_SUBMENU_HEIGHT: f32 = 227.0;
const EDIT_MENU_WIDTH: f32 = 272.0;
const MENU_ROW_HEIGHT: f32 = 30.0;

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
static NEXT_EDITOR_SESSION: AtomicU64 = AtomicU64::new(1);

const EDIT_TOOLS: [EditTool; 7] = [
    EditTool::None,
    EditTool::Crop,
    EditTool::Mosaic,
    EditTool::Rect,
    EditTool::Ellipse,
    EditTool::Arrow,
    EditTool::Text,
];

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
    pub(super) fn label(self) -> &'static str {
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

    pub(super) fn hint(self) -> &'static str {
        match self {
            EditTool::None => "拖动平移、滚轮缩放；右键选择其他工具",
            EditTool::Crop => "在图片上拖动框选裁剪区域，松开即裁剪",
            EditTool::Mosaic => "在图片上拖动框选区域，松开即打马赛克",
            EditTool::Rect | EditTool::Ellipse | EditTool::Arrow => "在图片上拖动绘制，松开生效",
            EditTool::Text => "在上方输入文字后，点击图片放置",
        }
    }
}

pub(super) struct Editor {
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
    busy: bool,
    session: u64,
}

impl Editor {
    pub(super) fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(super) fn tool(&self) -> EditTool {
        self.tool
    }

    pub(super) fn active_tool_label(&self) -> &'static str {
        self.tool.label()
    }

    pub(super) fn hint(&self) -> &'static str {
        self.tool.hint()
    }

    pub(super) fn error_text(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn drop_transient_image(&self, image: Arc<RenderImage>, cx: &mut Context<LumenApp>) {
        if image.id != self.initial.id {
            cx.drop_image(image, None);
        }
    }

    fn push_history(&mut self, cx: &mut Context<LumenApp>) {
        let size = self.width as usize * self.height as usize * 4;
        let snapshot = self.preview.clone();
        while !self.history.is_empty()
            && (self.history.len() >= HISTORY_MAX_STEPS
                || self.history_bytes.saturating_add(size) > HISTORY_BYTE_BUDGET)
        {
            let (_, _, old) = self.history.remove(0);
            let old_size = old.size(0);
            self.history_bytes = self.history_bytes.saturating_sub(
                old_size.width.0.max(0) as usize * old_size.height.0.max(0) as usize * 4,
            );
            self.drop_transient_image(old, cx);
        }
        self.history_bytes = self.history_bytes.saturating_add(size);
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
        op: impl FnOnce(u32, u32, &[u8]) -> anyhow::Result<(u32, u32, Vec<u8>)> + Send + 'static,
        cx: &mut Context<LumenApp>,
    ) {
        if self.busy {
            return;
        }
        let image = self.preview.clone();
        let (width, height) = (self.width, self.height);
        let session = self.session;
        self.busy = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let Some(bytes) = image.as_bytes(0) else {
                        return Err(anyhow::anyhow!("读取像素失败"));
                    };
                    op(width, height, bytes)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(editor) = this.editor.as_mut()
                    && editor.session == session
                {
                    editor.finish_operation(result, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn apply_draw(
        &mut self,
        draw: impl FnOnce(&mut [u8], u32, u32) + Send + 'static,
        cx: &mut Context<LumenApp>,
    ) {
        if self.busy {
            return;
        }
        let image = self.preview.clone();
        let (width, height) = (self.width, self.height);
        let session = self.session;
        self.busy = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let Some(bytes) = image.as_bytes(0) else {
                        return Err(anyhow::anyhow!("读取像素失败"));
                    };
                    let mut buf = bytes.to_vec();
                    draw(&mut buf, width, height);
                    Ok((width, height, buf))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(editor) = this.editor.as_mut()
                    && editor.session == session
                {
                    editor.finish_operation(result, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn finish_operation(
        &mut self,
        result: anyhow::Result<(u32, u32, Vec<u8>)>,
        cx: &mut Context<LumenApp>,
    ) {
        self.busy = false;
        match result {
            Ok((width, height, bgra)) => {
                self.push_history(cx);
                self.error = None;
                if !self.set_image(width, height, bgra) {
                    self.pop_history_without_drop();
                }
            }
            Err(err) => self.error = Some(format!("{err:#}")),
        }
    }

    fn pop_history_without_drop(&mut self) {
        if let Some((_, _, snapshot)) = self.history.pop() {
            let size = snapshot.size(0);
            self.history_bytes = self.history_bytes.saturating_sub(
                size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4,
            );
        }
    }

    fn undo(&mut self, cx: &mut Context<LumenApp>) {
        if let Some((width, height, preview)) = self.history.pop() {
            let size = preview.size(0);
            self.history_bytes = self.history_bytes.saturating_sub(
                size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4,
            );
            let discarded = std::mem::replace(&mut self.preview, preview);
            self.drop_transient_image(discarded, cx);
            self.error = None;
            self.width = width;
            self.height = height;
            self.drag = None;
            self.dirty = self.preview.id != self.initial.id;
        }
    }

    fn reset(&mut self, cx: &mut Context<LumenApp>) {
        let current = std::mem::replace(&mut self.preview, self.initial.clone());
        self.drop_transient_image(current, cx);
        let history = std::mem::take(&mut self.history);
        for (_, _, snapshot) in history {
            self.drop_transient_image(snapshot, cx);
        }
        self.width = self.initial_width;
        self.height = self.initial_height;
        self.history_bytes = 0;
        self.error = None;
        self.drag = None;
        self.dirty = false;
    }

    fn release_transient_images(self, keep_current: bool, cx: &mut Context<LumenApp>) {
        let initial_id = self.initial.id;
        let current_id = self.preview.id;
        if !keep_current && current_id != initial_id {
            cx.drop_image(self.preview, None);
        }
        for (_, _, snapshot) in self.history {
            if snapshot.id != initial_id && (!keep_current || snapshot.id != current_id) {
                cx.drop_image(snapshot, None);
            }
        }
    }

    fn stroke(&self) -> u32 {
        EDIT_STROKES[self.width_index.min(EDIT_STROKES.len() - 1)]
    }

    fn color(&self) -> [u8; 3] {
        EDIT_COLORS[self.color_index.min(EDIT_COLORS.len() - 1)]
    }
}

impl LumenApp {
    pub(super) fn open_editor(
        &mut self,
        initial_tool: EditTool,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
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
        self.context_edit_submenu = false;
        self.dismiss_zoom_menu(cx);
        self.cancel_zoom_animation();
        self.zoom_osd = None;
        self.filmstrip_visible = false;
        self.drag = None;
        self.slider_drag = false;
        self.editor = Some(Editor {
            preview,
            initial,
            width,
            height,
            initial_width: width,
            initial_height: height,
            history: Vec::new(),
            history_bytes: 0,
            tool: initial_tool,
            color_index: 0,
            width_index: 1,
            text_input,
            drag: None,
            canvas_bounds: Rc::new(RefCell::new(None)),
            error: None,
            dirty: false,
            busy: false,
            session: NEXT_EDITOR_SESSION.fetch_add(1, Ordering::Relaxed),
        });
        if initial_tool == EditTool::Text {
            if let Some(input) = self.editor.as_ref().map(|editor| editor.text_input.clone()) {
                window.focus(&input.read(cx).focus_handle(cx), cx);
            }
        } else {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(super) fn open_editor_with_tool(
        &mut self,
        tool: EditTool,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        self.close_context_menu(cx);
        self.open_editor(tool, window, cx);
    }

    pub(super) fn cancel_editor(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        if let Some(editor) = self.editor.take() {
            editor.release_transient_images(false, cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn confirm_editor(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        if editor.busy {
            self.editor = Some(editor);
            return;
        }
        if !editor.dirty {
            editor.release_transient_images(false, cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            editor.release_transient_images(false, cx);
            return;
        };
        let edited_image = editor.preview.clone();
        let edited_width = editor.width;
        let edited_height = editor.height;
        editor.release_transient_images(true, cx);
        let downsampled_from = self
            .displayed
            .as_ref()
            .and_then(|displayed| displayed.downsampled_from);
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
        let mut old_displayed_image = None;
        let mut old_displayed_preview = None;
        if let Some(displayed) = self.displayed.as_mut() {
            displayed.path = path.clone();
            if displayed.image.id != edited_image.id {
                old_displayed_image =
                    Some(std::mem::replace(&mut displayed.image, edited_image.clone()));
            } else {
                displayed.image = edited_image.clone();
            }
            old_displayed_preview = displayed.preview.take();
            displayed.width = edited_width;
            displayed.height = edited_height;
            displayed.downsampled_from = downsampled_from;
            displayed.file_size = file_size;
            displayed.edited = true;
        }
        self.clear_tile_cache(cx);
        self.drag = None;
        self.cancel_zoom_animation();
        self.dismiss_zoom_menu(cx);
        self.context_menu = None;
        self.context_edit_submenu = false;
        self.menu_open = false;
        self.cache_insert(
            path.clone(),
            edited_image.clone(),
            None,
            edited_width,
            edited_height,
            downsampled_from,
            format_label,
            file_size,
            cx,
        );
        if let Some(old) = old_displayed_image {
            cx.drop_image(old, None);
        }
        if let Some(old) = old_displayed_preview {
            cx.drop_image(old, None);
        }
        self.request_display_preview(path, edited_image, cx);
        self.ensure_visible_thumbs(cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
        self.open_save_dialog(window, cx);
    }

    pub(super) fn choose_editor_tool(
        &mut self,
        tool: EditTool,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        self.close_context_menu(cx);
        self.select_editor_tool(tool, window, cx);
    }

    fn select_editor_tool(
        &mut self,
        tool: EditTool,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        let text_input = {
            let Some(editor) = self.editor.as_mut() else {
                return;
            };
            editor.tool = tool;
            editor.drag = None;
            editor.error = None;
            if tool == EditTool::Text {
                Some(editor.text_input.clone())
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

    fn refocus_editor(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        let input = self.editor.as_ref().and_then(|editor| {
            (editor.tool == EditTool::Text).then(|| editor.text_input.clone())
        });
        if let Some(input) = input {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn editor_rotate(
        &mut self,
        clockwise: bool,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if clockwise {
            editor.apply_transform(edit::rotate_90_cw, cx);
        } else {
            editor.apply_transform(edit::rotate_90_ccw, cx);
        }
        self.refocus_editor(window, cx);
        cx.notify();
    }

    fn editor_flip(
        &mut self,
        horizontal: bool,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if horizontal {
            editor.apply_transform(edit::flip_horizontal, cx);
        } else {
            editor.apply_transform(edit::flip_vertical, cx);
        }
        self.refocus_editor(window, cx);
        cx.notify();
    }

    fn editor_undo(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        if let Some(editor) = self.editor.as_mut()
            && !editor.busy
        {
            editor.undo(cx);
        }
        self.refocus_editor(window, cx);
        cx.notify();
    }

    fn editor_reset(&mut self, window: &mut Window, cx: &mut Context<LumenApp>) {
        if let Some(editor) = self.editor.as_mut()
            && !editor.busy
        {
            editor.reset(cx);
        }
        self.refocus_editor(window, cx);
        cx.notify();
    }

    fn editor_image_point(&self, position: Point<Pixels>, window: &Window) -> Option<(f32, f32)> {
        let editor = self.editor.as_ref()?;
        let bounds = (*editor.canvas_bounds.borrow())?;
        let box_width = f32::from(bounds.size.width);
        let box_height = f32::from(bounds.size.height);
        if box_width <= 0.0 || box_height <= 0.0 {
            return None;
        }
        let pixel_scale = window.scale_factor();
        let viewport = SizeF {
            width: box_width,
            height: box_height,
        };
        let image_size = SizeF {
            width: editor.width as f32,
            height: editor.height as f32,
        };
        let resolved = view::resolve(
            self.view_state(),
            viewport,
            image_size,
            pixel_scale,
            self.fit_allow_upscale(),
        );
        let logical = resolved.scale / pixel_scale;
        if logical <= 0.0 || !logical.is_finite() {
            return None;
        }
        let draw_width = image_size.width * logical;
        let draw_height = image_size.height * logical;
        let left = f32::from(bounds.origin.x) + (box_width - draw_width) / 2.0 + resolved.pan.x;
        let top = f32::from(bounds.origin.y) + (box_height - draw_height) / 2.0 + resolved.pan.y;
        Some((
            (f32::from(position.x) - left) / logical,
            (f32::from(position.y) - top) / logical,
        ))
    }

    pub(super) fn begin_editor_pointer(
        &mut self,
        event: &MouseDownEvent,
        window: &Window,
        cx: &mut Context<LumenApp>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        let Some((ix, iy)) = self.editor_image_point(event.position, window) else {
            return;
        };
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        if ix < 0.0 || iy < 0.0 || ix > editor.width as f32 || iy > editor.height as f32 {
            return;
        }
        let tool = editor.tool;
        if editor.busy {
            return;
        }
        if tool == EditTool::Text {
            let text = editor.text_input.read(cx).text().trim().to_string();
            if text.is_empty() {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some("请先在上方输入标注文字".into());
                }
                cx.notify();
                return;
            }
            let base = EDIT_TEXT_SIZES[editor.width_index.min(EDIT_TEXT_SIZES.len() - 1)];
            let scale = (editor.width.min(editor.height) as f32 / 1000.0).clamp(0.6, 3.0);
            let font_px = ((base as f32) * scale).round().max(10.0) as u32;
            let color = editor.color();
            match crate::platform::render_text_patch(&text, font_px, color) {
                Ok((patch_width, patch_height, patch)) => {
                    if let Some(editor) = self.editor.as_mut() {
                        editor.error = None;
                        let x0 = ix.round() as i32 - (patch_width / 2) as i32;
                        let y0 = iy.round() as i32 - (patch_height / 2) as i32;
                        editor.apply_draw(
                            move |buf, width, height| {
                                let _ = edit::composite_rgba(
                                    buf,
                                    width,
                                    height,
                                    x0,
                                    y0,
                                    patch_width,
                                    patch_height,
                                    &patch,
                                );
                            },
                            cx,
                        );
                    }
                }
                Err(err) => {
                    if let Some(editor) = self.editor.as_mut() {
                        editor.error = Some(format!("生成文字失败：{err:#}"));
                    }
                }
            }
            cx.notify();
            return;
        }
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if tool == EditTool::None {
            editor.drag = None;
            cx.notify();
            return;
        }
        editor.drag = Some(((ix, iy), (ix, iy)));
        editor.error = None;
        cx.notify();
    }

    pub(super) fn drag_editor(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<LumenApp>,
    ) -> bool {
        let Some(editor) = self.editor.as_ref() else {
            return false;
        };
        if editor.drag.is_none() {
            return false;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_editor_drag(cx);
            return true;
        }
        let Some((x, y)) = self.editor_image_point(event.position, window) else {
            return true;
        };
        let Some(editor) = self.editor.as_mut() else {
            return true;
        };
        let next = (
            x.clamp(0.0, editor.width as f32),
            y.clamp(0.0, editor.height as f32),
        );
        let changed = if let Some((_, current)) = editor.drag.as_mut() {
            let changed = *current != next;
            *current = next;
            changed
        } else {
            false
        };
        if changed {
            cx.notify();
        }
        true
    }

    pub(super) fn finish_editor_drag(&mut self, cx: &mut Context<LumenApp>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.busy {
            editor.drag = None;
            return;
        }
        let Some(((x0, y0), (x1, y1))) = editor.drag.take() else {
            return;
        };
        match editor.tool {
            EditTool::Crop => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, editor.width, editor.height)
                    && rect.width >= 2
                    && rect.height >= 2
                {
                    editor.apply_transform(
                        move |width, height, bytes| edit::crop(width, height, bytes, rect),
                        cx,
                    );
                }
            }
            EditTool::Mosaic => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, editor.width, editor.height)
                    && rect.width >= 4
                    && rect.height >= 4
                {
                    let block = (editor.width.min(editor.height) / 70).clamp(6, 40);
                    editor.apply_draw(
                        move |buf, width, height| edit::mosaic(buf, width, height, rect, block),
                        cx,
                    );
                }
            }
            EditTool::Rect => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, editor.width, editor.height)
                    && rect.width >= 2
                    && rect.height >= 2
                {
                    let thickness = editor.stroke();
                    let color = editor.color();
                    editor.apply_draw(
                        move |buf, width, height| {
                            edit::draw_rect_outline(buf, width, height, rect, thickness, color)
                        },
                        cx,
                    );
                }
            }
            EditTool::Ellipse => {
                if let Some(rect) =
                    edit::normalize_rect(x0, y0, x1, y1, editor.width, editor.height)
                    && rect.width >= 2
                    && rect.height >= 2
                {
                    let thickness = editor.stroke();
                    let color = editor.color();
                    editor.apply_draw(
                        move |buf, width, height| {
                            edit::draw_ellipse_outline(buf, width, height, rect, thickness, color)
                        },
                        cx,
                    );
                }
            }
            EditTool::Arrow => {
                if (x1 - x0).hypot(y1 - y0) >= 3.0 {
                    let thickness = editor.stroke();
                    let color = editor.color();
                    editor.apply_draw(
                        move |buf, width, height| {
                            edit::draw_arrow(
                                buf,
                                width,
                                height,
                                (x0, y0),
                                (x1, y1),
                                thickness,
                                color,
                            )
                        },
                        cx,
                    );
                }
            }
            EditTool::None | EditTool::Text => {}
        }
        cx.notify();
    }

    pub(super) fn render_editor_viewer(
        &mut self,
        window: &Window,
        cx: &mut Context<LumenApp>,
    ) -> AnyElement {
        let Some(editor) = self.editor.as_ref() else {
            return div().into_any_element();
        };
        let image = editor.preview.clone();
        let image_width = editor.width as f32;
        let image_height = editor.height as f32;
        let tool = editor.tool;
        let color = editor.color();
        let stroke = editor.stroke();
        let drag = editor.drag;
        let bounds_slot = editor.canvas_bounds.clone();
        let state = self.view_state();
        let allow_upscale = self.fit_allow_upscale();
        let pixel_scale = window.scale_factor();
        let viewer = self.viewer_size(window);
        let image_size = SizeF {
            width: image_width,
            height: image_height,
        };
        let resolved = view::resolve(state, viewer, image_size, pixel_scale, allow_upscale);
        let logical_width = image_width * resolved.scale / pixel_scale;
        let logical_height = image_height * resolved.scale / pixel_scale;
        let pannable = logical_width > viewer.width + 0.5 || logical_height > viewer.height + 0.5;
        let cursor = if tool != EditTool::None {
            CursorStyle::Crosshair
        } else if self.drag.is_some() {
            CursorStyle::ClosedHand
        } else if pannable {
            CursorStyle::OpenHand
        } else {
            CursorStyle::Arrow
        };
        let canvas_element = canvas(
            move |bounds, _, _| {
                *bounds_slot.borrow_mut() = Some(bounds);
            },
            move |bounds, _, window, _| {
                let pixel_scale = window.scale_factor();
                let viewport = SizeF {
                    width: f32::from(bounds.size.width),
                    height: f32::from(bounds.size.height),
                };
                let resolved = view::resolve(state, viewport, image_size, pixel_scale, allow_upscale);
                let logical = resolved.scale / pixel_scale;
                if logical <= 0.0 || !logical.is_finite() {
                    return;
                }
                let draw_width = image_width * logical;
                let draw_height = image_height * logical;
                if draw_width <= 0.0 || draw_height <= 0.0 {
                    return;
                }
                let left = f32::from(bounds.origin.x)
                    + (f32::from(bounds.size.width) - draw_width) / 2.0
                    + resolved.pan.x;
                let top = f32::from(bounds.origin.y)
                    + (f32::from(bounds.size.height) - draw_height) / 2.0
                    + resolved.pan.y;
                let image_bounds = Bounds {
                    origin: point(px(left), px(top)),
                    size: size(px(draw_width), px(draw_height)),
                };
                let _ = window.paint_image(
                    bounds,
                    image_bounds,
                    Corners::default(),
                    image,
                    0,
                    false,
                );
                let Some(((x0, y0), (x1, y1))) = drag else {
                    return;
                };
                paint_tool_overlay(
                    window,
                    left,
                    top,
                    logical,
                    draw_width,
                    draw_height,
                    (x0, y0),
                    (x1, y1),
                    tool,
                    color,
                    stroke,
                );
            },
        )
        .size_full();
        div()
            .id("lumen-viewer")
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    this.on_viewer_right_click(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_pinch(cx.listener(Self::on_pinch))
            .child(canvas_element)
            .into_any_element()
    }
}

fn menu_divider() -> Div {
    div()
        .h(px(1.))
        .mx(px(8.))
        .my(px(4.))
        .bg(rgb(palette().border))
}

fn toolbar_divider() -> Div {
    div()
        .w(px(1.))
        .h(px(18.))
        .flex_none()
        .mx(px(2.))
        .bg(rgb(palette().border_strong))
}

fn edit_menu_height(annotation: bool) -> f32 {
    let tools = EDIT_TOOLS.len() as f32 * MENU_ROW_HEIGHT;
    let style = if annotation {
        9.0 + 2.0 * MENU_ROW_HEIGHT
    } else {
        0.0
    };
    8.0 + tools + style + 9.0 + MENU_ROW_HEIGHT + MENU_ROW_HEIGHT + 9.0 + MENU_ROW_HEIGHT
}

fn color_hex(color: [u8; 3]) -> u32 {
    ((color[0] as u32) << 16) | ((color[1] as u32) << 8) | color[2] as u32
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

fn tool_menu_row(
    id: (&'static str, usize),
    label: &'static str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let mut row = div()
        .id(id)
        .h(px(MENU_ROW_HEIGHT))
        .mx(px(4.))
        .px(px(8.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(rgb(if selected {
            palette().accent
        } else {
            palette().text
        }))
        .when(selected, |element| {
            element.bg(rgb(palette().surface_active))
        })
        .hover(|style| style.bg(rgb(palette().surface_hover)))
        .on_click(on_click)
        .child(div().flex_1().child(label));
    if selected {
        row = row.child(
            svg()
                .path(ICON_CHECK)
                .size(px(14.))
                .text_color(rgb(palette().accent)),
        );
    }
    row
}

pub(super) fn render_tool_submenu(
    x: f32,
    y: f32,
    cx: &mut Context<LumenApp>,
) -> Stateful<Div> {
    let mut menu = div()
        .id("lumen-edit-submenu")
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(TOOL_SUBMENU_WIDTH))
        .py(px(4.))
        .rounded(px(6.))
        .bg(rgb(palette().surface_elevated))
        .border_1()
        .border_color(rgb(palette().border_strong))
        .shadow_lg()
        .flex()
        .flex_col()
        .occlude();
    for (index, tool) in EDIT_TOOLS.into_iter().enumerate() {
        if index == 1 {
            menu = menu.child(menu_divider());
        }
        menu = menu.child(tool_menu_row(
            ("edit-submenu-tool", index),
            tool.label(),
            false,
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.open_editor_with_tool(tool, window, cx);
            }),
        ));
    }
    menu
}

pub(super) fn render_edit_menu(
    app: &LumenApp,
    window: &Window,
    cx: &mut Context<LumenApp>,
) -> Stateful<Div> {
    let Some(position) = app.context_menu else {
        return div().id("lumen-edit-menu");
    };
    let Some(editor) = app.editor.as_ref() else {
        return div().id("lumen-edit-menu");
    };
    let tool = editor.tool;
    let color_index = editor.color_index;
    let width_index = editor.width_index;
    let can_undo = !editor.history.is_empty();
    let dirty = editor.dirty;
    let viewport = window.viewport_size();
    let height = edit_menu_height(tool.is_annotation());
    let max_x = (f32::from(viewport.width) - EDIT_MENU_WIDTH - 4.0).max(4.0);
    let max_y = (f32::from(viewport.height) - height - 4.0).max(4.0);
    let x = f32::from(position.x).clamp(4.0, max_x);
    let y = f32::from(position.y).clamp(4.0, max_y);

    let mut menu = div()
        .id("lumen-edit-menu")
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(EDIT_MENU_WIDTH))
        .py(px(4.))
        .rounded(px(6.))
        .bg(rgb(palette().surface_elevated))
        .border_1()
        .border_color(rgb(palette().border_strong))
        .shadow_lg()
        .flex()
        .flex_col()
        .occlude();
    for (index, candidate) in EDIT_TOOLS.into_iter().enumerate() {
        menu = menu.child(tool_menu_row(
            ("edit-menu-tool", index),
            candidate.label(),
            tool == candidate,
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.choose_editor_tool(candidate, window, cx);
            }),
        ));
    }
    if tool.is_annotation() {
        menu = menu.child(menu_divider());
        let mut color_row = div()
            .h(px(MENU_ROW_HEIGHT))
            .mx(px(4.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .w(px(40.))
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_secondary))
                    .child("颜色"),
            );
        for (index, [r, g, b]) in EDIT_COLORS.iter().enumerate() {
            color_row = color_row.child(
                div()
                    .id(("edit-menu-color", index))
                    .size(px(18.))
                    .flex_none()
                    .rounded(px(3.))
                    .bg(rgb(color_hex([*r, *g, *b])))
                    .border_1()
                    .border_color(rgb(if index == color_index {
                        palette().accent
                    } else {
                        palette().border_strong
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if let Some(editor) = this.editor.as_mut() {
                            editor.color_index = index;
                        }
                        this.refocus_editor(window, cx);
                        cx.notify();
                    })),
            );
        }
        menu = menu.child(color_row);
        let size_labels: [&'static str; 3] = if tool == EditTool::Text {
            ["小", "中", "大"]
        } else {
            ["细", "中", "粗"]
        };
        let mut stroke_row = div()
            .h(px(MENU_ROW_HEIGHT))
            .mx(px(4.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .w(px(40.))
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_secondary))
                    .child(if tool == EditTool::Text {
                        "字号"
                    } else {
                        "线宽"
                    }),
            );
        for (index, label) in size_labels.into_iter().enumerate() {
            stroke_row = stroke_row.child(chip(
                ("edit-menu-stroke", index),
                label,
                width_index == index,
                true,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if let Some(editor) = this.editor.as_mut() {
                        editor.width_index = index;
                    }
                    this.refocus_editor(window, cx);
                    cx.notify();
                }),
            ));
        }
        menu = menu.child(stroke_row);
    }
    menu = menu
        .child(menu_divider())
        .child(
            div()
                .h(px(MENU_ROW_HEIGHT))
                .mx(px(4.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(chip(
                    ("edit-menu-op", 0),
                    "左转",
                    false,
                    true,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.editor_rotate(false, window, cx);
                    }),
                ))
                .child(chip(
                    ("edit-menu-op", 1),
                    "右转",
                    false,
                    true,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.editor_rotate(true, window, cx);
                    }),
                ))
                .child(chip(
                    ("edit-menu-op", 2),
                    "水平镜像",
                    false,
                    true,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.editor_flip(true, window, cx);
                    }),
                ))
                .child(chip(
                    ("edit-menu-op", 3),
                    "垂直镜像",
                    false,
                    true,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.editor_flip(false, window, cx);
                    }),
                )),
        );
    let mut history_row = div()
        .h(px(MENU_ROW_HEIGHT))
        .mx(px(4.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .child(chip(
            ("edit-menu-op", 4),
            "撤销",
            false,
            can_undo,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.close_context_menu(cx);
                this.editor_undo(window, cx);
            }),
        ))
        .child(chip(
            ("edit-menu-op", 5),
            "重置",
            false,
            dirty,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.close_context_menu(cx);
                this.editor_reset(window, cx);
            }),
        ))
        .child(div().flex_1());
    if dirty {
        history_row = history_row.child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(palette().accent))
                .child("已修改"),
        );
    }
    menu = menu
        .child(history_row)
        .child(menu_divider())
        .child(
            div()
                .h(px(MENU_ROW_HEIGHT))
                .mx(px(4.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .child(dialog_button(
                    "edit-menu-cancel",
                    "取消",
                    false,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.cancel_editor(window, cx);
                    }),
                ))
                .child(dialog_button(
                    "edit-menu-save",
                    "保存…",
                    true,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.confirm_editor(window, cx);
                    }),
                )),
        );
    menu
}

pub(super) fn render_toolbar(app: &LumenApp, cx: &mut Context<LumenApp>) -> AnyElement {
    let Some(editor) = app.editor.as_ref() else {
        return div().into_any_element();
    };
    let can_undo = !editor.history.is_empty();
    let dirty = editor.dirty;
    let mut bar = div()
        .id("editor-toolbar")
        .h(px(40.))
        .px(px(10.))
        .rounded(px(6.))
        .bg(rgb(palette().surface_elevated))
        .border_1()
        .border_color(rgb(palette().border_strong))
        .shadow_lg()
        .occlude()
        .flex()
        .items_center()
        .gap(px(6.))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                window.prevent_default();
                this.refocus_editor(window, cx);
            }),
        )
        .child(chip(
            ("edit-bar-op", 0),
            "撤销",
            false,
            can_undo,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.editor_undo(window, cx);
            }),
        ))
        .child(chip(
            ("edit-bar-op", 1),
            "重置",
            false,
            dirty,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.editor_reset(window, cx);
            }),
        ));
    bar = bar
        .child(toolbar_divider())
        .child(dialog_button(
            "edit-bar-cancel",
            "取消",
            false,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.cancel_editor(window, cx);
            }),
        ))
        .child(dialog_button(
            "edit-bar-save",
            "保存…",
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.confirm_editor(window, cx);
            }),
        ));
    div()
        .absolute()
        .top(px(TITLEBAR_HEIGHT + 10.0))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(bar)
        .into_any_element()
}

pub(super) fn render_text_overlay(app: &LumenApp, cx: &mut Context<LumenApp>) -> AnyElement {
    let Some(editor) = app.editor.as_ref() else {
        return div().into_any_element();
    };
    if editor.tool != EditTool::Text {
        return div().into_any_element();
    }
    let text_input = editor.text_input.clone();
    div()
        .absolute()
        .top(px(TITLEBAR_HEIGHT + 58.0))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id("editor-text-bar")
                .h(px(36.))
                .px(px(8.))
                .rounded(px(5.))
                .bg(rgb(palette().surface_elevated))
                .border_1()
                .border_color(rgb(palette().border_strong))
                .shadow_lg()
                .occlude()
                .flex()
                .items_center()
                .gap(px(8.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        this.refocus_editor(window, cx);
                    }),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette().text_secondary))
                        .child("文字"),
                )
                .child(
                    div()
                        .w(px(220.))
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
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(palette().text_muted))
                        .child("输入后点击图片放置"),
                ),
        )
        .into_any_element()
}

fn fill_quad(window: &mut Window, bounds: Bounds<Pixels>, color: Rgba) {
    window.paint_quad(quad(
        bounds,
        Corners::default(),
        color,
        Edges::all(px(0.)),
        transparent_black(),
        BorderStyle::Solid,
    ));
}

fn stroke_quad(window: &mut Window, bounds: Bounds<Pixels>, color: Rgba, width: f32) {
    window.paint_quad(quad(
        bounds,
        Corners::default(),
        transparent_black(),
        Edges::all(px(width)),
        color,
        BorderStyle::Solid,
    ));
}

#[allow(clippy::too_many_arguments)]
fn paint_tool_overlay(
    window: &mut Window,
    left: f32,
    top: f32,
    scale: f32,
    draw_width: f32,
    draw_height: f32,
    start: (f32, f32),
    end: (f32, f32),
    tool: EditTool,
    color: [u8; 3],
    stroke: u32,
) {
    let map_point = |x: f32, y: f32| point(px(left + x * scale), px(top + y * scale));
    let xmin = start.0.min(end.0);
    let xmax = start.0.max(end.0);
    let ymin = start.1.min(end.1);
    let ymax = start.1.max(end.1);
    match tool {
        EditTool::Crop => {
            let sx0 = left + xmin * scale;
            let sy0 = top + ymin * scale;
            let sx1 = left + xmax * scale;
            let sy1 = top + ymax * scale;
            let ix0 = left;
            let iy0 = top;
            let ix1 = left + draw_width;
            let iy1 = top + draw_height;
            let dim = rgb(0x000000).opacity(0.45);
            if sy0 > iy0 + 0.01 {
                fill_quad(
                    window,
                    Bounds::from_corners(point(px(ix0), px(iy0)), point(px(ix1), px(sy0))),
                    dim,
                );
            }
            if sy1 < iy1 - 0.01 {
                fill_quad(
                    window,
                    Bounds::from_corners(point(px(ix0), px(sy1)), point(px(ix1), px(iy1))),
                    dim,
                );
            }
            if sx0 > ix0 + 0.01 && sy1 > sy0 + 0.01 {
                fill_quad(
                    window,
                    Bounds::from_corners(point(px(ix0), px(sy0)), point(px(sx0), px(sy1))),
                    dim,
                );
            }
            if sx1 < ix1 - 0.01 && sy1 > sy0 + 0.01 {
                fill_quad(
                    window,
                    Bounds::from_corners(point(px(sx1), px(sy0)), point(px(ix1), px(sy1))),
                    dim,
                );
            }
            if sx1 - sx0 >= 0.5 && sy1 - sy0 >= 0.5 {
                stroke_quad(
                    window,
                    Bounds::from_corners(point(px(sx0), px(sy0)), point(px(sx1), px(sy1))),
                    rgb(palette().accent),
                    2.0,
                );
            }
        }
        EditTool::Mosaic => {
            if xmax - xmin < 0.01 || ymax - ymin < 0.01 {
                return;
            }
            let rect_bounds = Bounds::from_corners(map_point(xmin, ymin), map_point(xmax, ymax));
            fill_quad(window, rect_bounds, rgb(palette().accent).opacity(0.16));
            stroke_quad(window, rect_bounds, rgb(palette().accent), 2.0);
        }
        EditTool::Rect => {
            if xmax - xmin < 0.01 || ymax - ymin < 0.01 {
                return;
            }
            let rect_bounds = Bounds::from_corners(map_point(xmin, ymin), map_point(xmax, ymax));
            let preview = (stroke as f32 * scale).clamp(1.5, 14.0);
            stroke_quad(window, rect_bounds, rgb(color_hex(color)), preview);
        }
        EditTool::Ellipse => {
            let cx = (xmin + xmax) / 2.0;
            let cy = (ymin + ymax) / 2.0;
            let rx = (xmax - xmin) / 2.0;
            let ry = (ymax - ymin) / 2.0;
            if rx < 0.5 || ry < 0.5 {
                return;
            }
            let preview = (stroke as f32 * scale).clamp(1.5, 14.0);
            let mut builder = PathBuilder::stroke(px(preview));
            for step in 0..=64 {
                let angle = std::f32::consts::TAU * step as f32 / 64.0;
                let p = map_point(cx + rx * angle.cos(), cy + ry * angle.sin());
                if step == 0 {
                    builder.move_to(p);
                } else {
                    builder.line_to(p);
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, rgb(color_hex(color)));
            }
        }
        EditTool::Arrow => {
            let length = (end.0 - start.0).hypot(end.1 - start.1);
            let preview = (stroke as f32 * scale).clamp(1.5, 14.0);
            let mut builder = PathBuilder::stroke(px(preview));
            builder.move_to(map_point(start.0, start.1));
            builder.line_to(map_point(end.0, end.1));
            if length >= 1.0 {
                let ux = (end.0 - start.0) / length;
                let uy = (end.1 - start.1) / length;
                let head = (stroke as f32 * 4.0).max(14.0).min(length * 0.6);
                let spread = 0.5f32;
                for sign in [-1.0f32, 1.0f32] {
                    let sin = (spread * sign).sin();
                    let cos = spread.cos();
                    let rx = -(ux * cos - uy * sin);
                    let ry = -(ux * sin + uy * cos);
                    let wing = (end.0 + rx * head, end.1 + ry * head);
                    builder.move_to(map_point(end.0, end.1));
                    builder.line_to(map_point(wing.0, wing.1));
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, rgb(color_hex(color)));
            }
        }
        EditTool::None | EditTool::Text => {}
    }
}

pub(super) fn render_drag_layer(cx: &mut Context<LumenApp>) -> AnyElement {
    div()
        .id("editor-drag-layer")
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
            this.drag_editor(event, window, cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                this.finish_editor_drag(cx);
            }),
        )
        .into_any_element()
}
