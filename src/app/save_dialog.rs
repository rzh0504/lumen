use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, Corners, Edges, Entity, Focusable,
    FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions,
    Pixels, Stateful, Window, canvas, div, point, prelude::*, px, quad, rgb, size,
};
use lumen::core::encode::{self, EncodeOptions, FillColor, OutputFormat, PngCompression};
use lumen::core::fileops;

use super::dialogs::dialog_button;
use super::text_input::TextInput;
use super::{LumenApp, display_name, format_bytes};
use crate::theme::*;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveTab {
    Simple,
    Professional,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Estimate {
    Pending,
    Ready(u64),
    Failed,
}

#[derive(Clone)]
struct SaveSourceInfo {
    width: u32,
    height: u32,
    file_size: u64,
    format_label: String,
    frame_count: usize,
    downsampled_from: Option<(u32, u32)>,
}

pub(super) struct SaveDialog {
    source: PathBuf,
    edited: bool,
    stem_input: Entity<TextInput>,
    dir: PathBuf,
    format: OutputFormat,
    tab: SaveTab,
    quality: u8,
    png_compression: PngCompression,
    fill: FillColor,
    estimate: Estimate,
    estimate_generation: u64,
    error: Option<String>,
    confirmed_overwrite: Option<PathBuf>,
    saving: bool,
    quality_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    quality_dragging: bool,
    source_info: SaveSourceInfo,
}

impl SaveDialog {
    fn encode_options(&self) -> EncodeOptions {
        EncodeOptions {
            format: self.format,
            quality: self.quality,
            png_compression: self.png_compression,
            fill: self.fill,
        }
    }
}

impl LumenApp {
    pub(super) fn open_save_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        if self.settings_open
            || self.rename_dialog.is_some()
            || self.save_dialog.is_some()
            || self.editor.is_some()
        {
            return;
        }
        if self.borderless {
            self.set_info_notice("请先退出无边框模式（Esc / F10）再另存为".into(), cx);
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
        let dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| display_name(&path));
        let input = cx.new(|cx| TextInput::new(cx, stem));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        let edited = displayed.edited;
        let (initial_format, initial_estimate) = if edited {
            (edited_output_format(&path), Estimate::Pending)
        } else {
            (OutputFormat::Original, Estimate::Ready(displayed.file_size))
        };
        let source_info = SaveSourceInfo {
            width: displayed.width,
            height: displayed.height,
            file_size: displayed.file_size,
            format_label: displayed.format_label.clone(),
            frame_count: displayed.image.frame_count(),
            downsampled_from: displayed.downsampled_from,
        };
        self.menu_open = false;
        self.zoom_menu_open = false;
        self.zoom_input = None;
        self.zoom_input_error = false;
        self.context_menu = None;
        self.context_edit_submenu = false;
        self.save_dialog = Some(SaveDialog {
            source: path,
            edited,
            stem_input: input,
            dir,
            format: initial_format,
            tab: SaveTab::Simple,
            quality: 90,
            png_compression: PngCompression::Standard,
            fill: FillColor::White,
            estimate: initial_estimate,
            estimate_generation: 1,
            error: None,
            confirmed_overwrite: None,
            saving: false,
            quality_bounds: Rc::new(RefCell::new(None)),
            quality_dragging: false,
            source_info,
        });
        cx.notify();
        if edited {
            self.refresh_save_estimate(cx);
        }
    }

    pub(super) fn cancel_save_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<LumenApp>,
    ) {
        let can_close = self
            .save_dialog
            .as_ref()
            .is_some_and(|dialog| !dialog.saving);
        if !can_close {
            return;
        }
        self.save_dialog = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn confirm_save_dialog(&mut self, cx: &mut Context<LumenApp>) {
        let Some(dialog) = self.save_dialog.as_ref() else {
            return;
        };
        if dialog.saving {
            return;
        }
        let stem = {
            let input = dialog.stem_input.read(cx);
            if input.is_composing() {
                return;
            }
            input.text().trim().to_string()
        };
        if let Some(message) = fileops::rename_stem_error(&stem) {
            self.set_save_dialog_error(message.to_string(), cx);
            return;
        }
        let source = dialog.source.clone();
        let edited = dialog.edited;
        let format = dialog.format;
        if edited && format == OutputFormat::Original {
            self.set_save_dialog_error("编辑后的图片需要选择输出格式".into(), cx);
            return;
        }
        let options = dialog.encode_options();
        let extension = format.extension(&source);
        let dest = dialog.dir.join(format!("{stem}.{extension}"));
        if fileops::same_path_ignore_case(&dest, &source) {
            self.set_save_dialog_error("保存位置与当前文件相同".into(), cx);
            return;
        }
        if dest.exists()
            && dialog
                .confirmed_overwrite
                .as_ref()
                .is_none_or(|confirmed| !fileops::same_path_ignore_case(confirmed, &dest))
        {
            if let Some(dialog) = self.save_dialog.as_mut() {
                dialog.confirmed_overwrite = Some(dest.clone());
            }
            self.set_save_dialog_error("已存在同名文件，再次点击「另存为」将覆盖".into(), cx);
            return;
        }
        let image = if format == OutputFormat::Original {
            None
        } else {
            self.displayed
                .as_ref()
                .map(|displayed| displayed.image.clone())
        };
        let window_handle = self.window_handle;
        let dest_name = display_name(&dest);
        if let Some(dialog) = self.save_dialog.as_mut() {
            dialog.saving = true;
            dialog.error = None;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let task = cx.background_executor().spawn(async move {
                match format {
                    OutputFormat::Original => std::fs::copy(&source, &dest)
                        .map(|_| ())
                        .map_err(|err| anyhow!("写入 {} 失败：{err}", dest.display())),
                    _ => {
                        let image = image.ok_or_else(|| anyhow!("当前图片不可用"))?;
                        let size = image.size(0);
                        let bytes = image.as_bytes(0).context("读取像素失败")?;
                        let data = encode::encode_bgra(
                            size.width.0.max(0) as u32,
                            size.height.0.max(0) as u32,
                            bytes,
                            options,
                        )?;
                        std::fs::write(&dest, data)
                            .map_err(|err| anyhow!("写入 {} 失败：{err}", dest.display()))
                    }
                }
            });
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.save_dialog.is_none() {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.save_dialog = None;
                        this.set_info_notice(format!("已另存为 {dest_name}"), cx);
                        cx.defer(move |cx| {
                            let _ = window_handle.update(cx, |this, window, cx| {
                                window.focus(&this.focus_handle, cx);
                            });
                        });
                    }
                    Err(err) => {
                        if let Some(dialog) = this.save_dialog.as_mut() {
                            dialog.saving = false;
                            dialog.error = Some(format!("保存失败：{err:#}"));
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn refresh_save_estimate(&mut self, cx: &mut Context<LumenApp>) {
        let Some(dialog) = self.save_dialog.as_mut() else {
            return;
        };
        dialog.estimate_generation += 1;
        let generation = dialog.estimate_generation;
        if dialog.format == OutputFormat::Original {
            dialog.estimate = Estimate::Ready(dialog.source_info.file_size);
            cx.notify();
            return;
        }
        let options = dialog.encode_options();
        dialog.estimate = Estimate::Pending;
        let Some(image) = self.displayed.as_ref().map(|displayed| displayed.image.clone()) else {
            if let Some(dialog) = self.save_dialog.as_mut() {
                dialog.estimate = Estimate::Failed;
            }
            cx.notify();
            return;
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let current = this
                .update(cx, |this, _| {
                    this.save_dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.estimate_generation == generation)
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            let task = cx.background_executor().spawn(async move {
                let size = image.size(0);
                let bytes = image.as_bytes(0).context("读取像素失败")?;
                encode::encode_bgra(
                    size.width.0.max(0) as u32,
                    size.height.0.max(0) as u32,
                    bytes,
                    options,
                )
                .map(|data| data.len() as u64)
            });
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this.save_dialog.as_mut() else {
                    return;
                };
                if dialog.estimate_generation != generation {
                    return;
                }
                dialog.estimate = match result {
                    Ok(bytes) => Estimate::Ready(bytes),
                    Err(_) => Estimate::Failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn set_save_dialog_error(&mut self, message: String, cx: &mut Context<LumenApp>) {
        if let Some(dialog) = self.save_dialog.as_mut() {
            dialog.error = Some(message);
            cx.notify();
        }
    }

    fn choose_save_directory(&mut self, cx: &mut Context<LumenApp>) {
        if self
            .save_dialog
            .as_ref()
            .is_none_or(|dialog| dialog.saving)
        {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择保存位置".into()),
        });
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(paths))) => {
                if let Some(dir) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(dialog) = this.save_dialog.as_mut() {
                            dialog.dir = dir;
                            dialog.confirmed_overwrite = None;
                            dialog.error = None;
                            cx.notify();
                        }
                    });
                }
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.set_save_dialog_error(format!("选择文件夹失败：{err}"), cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn begin_save_dialog_quality_drag(
        &mut self,
        pointer_x: f32,
        cx: &mut Context<LumenApp>,
    ) {
        let Some(dialog) = self.save_dialog.as_mut() else {
            return;
        };
        if dialog.saving {
            return;
        }
        dialog.quality_dragging = true;
        let mut changed = false;
        if let Some(bounds) = *dialog.quality_bounds.borrow() {
            let left = f32::from(bounds.origin.x) + 7.0;
            let right = f32::from(bounds.origin.x) + f32::from(bounds.size.width) - 7.0;
            let t = ((pointer_x - left) / (right - left).max(1.0)).clamp(0.0, 1.0);
            let quality = (1.0 + t * 99.0).round().clamp(1.0, 100.0) as u8;
            if quality != dialog.quality {
                dialog.quality = quality;
                changed = true;
            }
        }
        if changed {
            self.refresh_save_estimate(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn drag_save_dialog_quality(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<LumenApp>,
    ) -> bool {
        let Some(dialog) = self.save_dialog.as_ref() else {
            return false;
        };
        if !dialog.quality_dragging {
            return false;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            if let Some(dialog) = self.save_dialog.as_mut() {
                dialog.quality_dragging = false;
            }
            cx.notify();
            return true;
        }
        self.begin_save_dialog_quality_drag(f32::from(event.position.x), cx);
        true
    }

    pub(super) fn end_save_dialog_quality_drag(&mut self) {
        if let Some(dialog) = self.save_dialog.as_mut() {
            dialog.quality_dragging = false;
        }
    }
}

fn click(
    cx: &Context<LumenApp>,
    f: impl Fn(&mut LumenApp, &mut Context<LumenApp>) + 'static,
) -> ClickHandler {
    Box::new(cx.listener(move |this: &mut LumenApp, _: &ClickEvent, _window, cx| f(this, cx)))
}

fn edited_output_format(path: &Path) -> OutputFormat {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => OutputFormat::Jpeg,
        Some("webp") => OutputFormat::WebP,
        Some("bmp") => OutputFormat::Bmp,
        _ => OutputFormat::Png,
    }
}

pub(super) fn render(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> AnyElement {
    let Some(dialog) = app.save_dialog.as_ref() else {
        return div().into_any_element();
    };
    let format = dialog.format;
    let edited = dialog.edited;
    let tab = dialog.tab;
    let quality = dialog.quality;
    let png_compression = dialog.png_compression;
    let fill = dialog.fill;
    let saving = dialog.saving;
    let estimate = dialog.estimate;
    let extension = format.extension(&dialog.source);
    let dir_text = dialog.dir.display().to_string();
    let input = dialog.stem_input.clone();
    let quality_bounds = dialog.quality_bounds.clone();
    let quality_dragging = dialog.quality_dragging;
    let error = dialog.error.clone();
    let source_info = dialog.source_info.clone();

    let scrim = div()
        .id("save-scrim")
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .occlude()
        .bg(rgb(0x000000).opacity(0.45))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.cancel_save_dialog(window, cx);
            }),
        );

    let tab_options = vec![
        (
            "简洁",
            tab == SaveTab::Simple,
            click(cx, |this, cx| {
                if let Some(dialog) = this.save_dialog.as_mut()
                    && !dialog.saving
                    && dialog.tab != SaveTab::Simple
                {
                    dialog.tab = SaveTab::Simple;
                    cx.notify();
                }
            }),
        ),
        (
            "专业",
            tab == SaveTab::Professional,
            click(cx, |this, cx| {
                if let Some(dialog) = this.save_dialog.as_mut()
                    && !dialog.saving
                    && dialog.tab != SaveTab::Professional
                {
                    dialog.tab = SaveTab::Professional;
                    cx.notify();
                }
            }),
        ),
    ];

    let format_options: Vec<(&'static str, bool, ClickHandler)> = OutputFormat::ALL
        .into_iter()
        .filter(|option| !edited || *option != OutputFormat::Original)
        .map(|option| {
            (
                option.label(),
                option == format,
                click(cx, move |this, cx| {
                    let changed = this.save_dialog.as_mut().is_some_and(|dialog| {
                        if dialog.saving || dialog.format == option {
                            return false;
                        }
                        dialog.format = option;
                        dialog.confirmed_overwrite = None;
                        dialog.error = None;
                        true
                    });
                    if changed {
                        this.refresh_save_estimate(cx);
                    }
                }),
            )
        })
        .collect();

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .child("另存为"),
                )
                .child(segmented("save-tab", tab_options)),
        )
        .child(form_row(
            "文件名",
            div()
                .flex()
                .items_center()
                .gap(px(6.))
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
                        .child(format!(".{extension}")),
                ),
        ))
        .child(form_row(
            "位置",
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(rgb(palette().text_secondary))
                        .child(dir_text),
                )
                .child(
                    small_button(
                        "save-choose-dir",
                        "更改…",
                        click(cx, |this, cx| this.choose_save_directory(cx)),
                    )
                    .when(saving, |element| element.opacity(0.5)),
                ),
        ))
        .child(form_row(
            "格式",
            div().flex().child(segmented("save-format", format_options)),
        ));

    if edited && tab == SaveTab::Simple {
        body = body.child(note_line("已应用编辑，将按当前像素重新编码保存".into()));
    } else if format == OutputFormat::Original {
        body = body.child(note_line(
            format!("直接复制原文件（{}），保留动画与元数据", source_info.format_label),
        ));
    } else if source_info.frame_count > 1 {
        body = body.child(note_line("动图转换为静态格式后仅保留首帧".into()));
    }

    if format.supports_quality() {
        let fraction = (quality as f32 - 1.0) / 99.0;
        let bounds_slot = quality_bounds.clone();
        let slider = div()
            .id("save-quality-slider")
            .flex_1()
            .min_w(px(120.))
            .h(px(22.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.begin_save_dialog_quality_drag(f32::from(event.position.x), cx);
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        *bounds_slot.borrow_mut() = Some(bounds);
                    },
                    move |bounds, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        let left = f32::from(bounds.origin.x);
                        let top = f32::from(bounds.origin.y);
                        let inset = 7.0;
                        let usable = (width - inset * 2.0).max(0.0);
                        let track_height = 4.0;
                        let track_y = top + (height - track_height) / 2.0;
                        let transparent = rgb(0x000000).opacity(0.0);
                        window.paint_quad(quad(
                            Bounds {
                                origin: point(px(left + inset), px(track_y)),
                                size: size(px(usable), px(track_height)),
                            },
                            Corners::all(px(2.)),
                            rgb(palette().slider_track),
                            Edges::all(px(0.)),
                            transparent,
                            BorderStyle::Solid,
                        ));
                        let knob_x = left + inset + usable * fraction;
                        let filled = (knob_x - (left + inset)).max(0.0);
                        if filled > 0.5 {
                            window.paint_quad(quad(
                                Bounds {
                                    origin: point(px(left + inset), px(track_y)),
                                    size: size(px(filled), px(track_height)),
                                },
                                Corners::all(px(2.)),
                                rgb(palette().accent),
                                Edges::all(px(0.)),
                                transparent,
                                BorderStyle::Solid,
                            ));
                        }
                        let knob = 14.0;
                        window.paint_quad(quad(
                            Bounds {
                                origin: point(
                                    px(knob_x - knob / 2.0),
                                    px(top + (height - knob) / 2.0),
                                ),
                                size: size(px(knob), px(knob)),
                            },
                            Corners::all(px(knob / 2.0)),
                            rgb(palette().slider_knob),
                            Edges::all(px(0.)),
                            transparent,
                            BorderStyle::Solid,
                        ));
                    },
                )
                .size_full(),
            );
        body = body.child(form_row(
            "质量",
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(slider)
                .child(
                    div()
                        .w(px(26.))
                        .flex_none()
                        .text_size(px(12.5))
                        .text_color(rgb(palette().text))
                        .child(quality.to_string()),
                ),
        ));
    } else if format == OutputFormat::WebP && tab == SaveTab::Simple {
        body = body.child(note_line("WebP 为无损编码，无质量选项".into()));
    }

    if tab == SaveTab::Professional {
        if format == OutputFormat::Png {
            let options: Vec<(&'static str, bool, ClickHandler)> =
                [PngCompression::Fast, PngCompression::Standard, PngCompression::Best]
                    .into_iter()
                    .map(|option| {
                        (
                            option.label(),
                            option == png_compression,
                            click(cx, move |this, cx| {
                                let changed = this.save_dialog.as_mut().is_some_and(|dialog| {
                                    if dialog.saving || dialog.png_compression == option {
                                        return false;
                                    }
                                    dialog.png_compression = option;
                                    true
                                });
                                if changed {
                                    this.refresh_save_estimate(cx);
                                }
                            }),
                        )
                    })
                    .collect();
            body = body.child(form_row(
                "PNG 压缩",
                div().flex().child(segmented("save-png", options)),
            ));
        }
        if format.uses_fill() {
            let options: Vec<(&'static str, bool, ClickHandler)> = [FillColor::White, FillColor::Black]
                .into_iter()
                .map(|option| {
                    (
                        option.label(),
                        option == fill,
                        click(cx, move |this, cx| {
                            let changed = this.save_dialog.as_mut().is_some_and(|dialog| {
                                if dialog.saving || dialog.fill == option {
                                    return false;
                                }
                                dialog.fill = option;
                                true
                            });
                            if changed {
                                this.refresh_save_estimate(cx);
                            }
                        }),
                    )
                })
                .collect();
            body = body.child(form_row(
                "透明填充",
                div().flex().child(segmented("save-fill", options)),
            ));
        }
        body = body.child(form_row(
            "输出",
            div()
                .text_size(px(12.5))
                .text_color(rgb(palette().text_secondary))
                .child(format!(
                    "{} × {} · 源格式 {}",
                    source_info.width, source_info.height, source_info.format_label
                )),
        ));
        if let Some((source_width, source_height)) = source_info.downsampled_from {
            body = body.child(note_line(format!(
                "原图 {source_width}×{source_height}，转换将使用已降采样的像素"
            )));
        }
    }

    let estimate_text = match estimate {
        Estimate::Pending => "计算中…".to_string(),
        Estimate::Ready(bytes) if format == OutputFormat::Original => {
            format!("约 {}（原文件）", format_bytes(bytes))
        }
        Estimate::Ready(bytes) => format!("约 {}", format_bytes(bytes)),
        Estimate::Failed => "无法预估".to_string(),
    };
    body = body.child(form_row(
        "预估大小",
        div()
            .text_size(px(12.5))
            .text_color(rgb(palette().text_secondary))
            .child(estimate_text),
    ));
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
            .child(
                dialog_button(
                    "save-cancel",
                    "取消",
                    false,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.cancel_save_dialog(window, cx);
                    }),
                )
                .when(saving, |element| element.opacity(0.5)),
            )
            .child(
                dialog_button(
                    "save-confirm",
                    if saving { "保存中…" } else { "另存为" },
                    true,
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.confirm_save_dialog(cx);
                    }),
                )
                .when(saving, |element| element.opacity(0.6)),
            ),
    );

    let mut overlay = div()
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
                        .id("save-dialog")
                        .w(px(520.))
                        .occlude()
                        .rounded(px(6.))
                        .bg(rgb(palette().surface_elevated))
                        .border_1()
                        .border_color(rgb(palette().border_strong))
                        .shadow_lg()
                        .p(px(18.))
                        .child(body),
                ),
        );
    if quality_dragging {
        overlay = overlay.child(
            div()
                .id("save-drag-layer")
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .on_mouse_move(
                    cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                        this.drag_save_dialog_quality(event, cx);
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                        this.end_save_dialog_quality_drag();
                        cx.notify();
                    }),
                ),
        );
    }
    overlay.into_any_element()
}

fn form_row(label: &'static str, content: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .w(px(64.))
                .flex_none()
                .text_size(px(12.5))
                .text_color(rgb(palette().text_secondary))
                .child(label),
        )
        .child(div().flex_1().min_w(px(0.)).child(content))
}

fn note_line(text: String) -> gpui::Div {
    div()
        .pl(px(76.))
        .text_size(px(12.))
        .text_color(rgb(palette().text_muted))
        .child(text)
}

fn segmented(id_prefix: &'static str, options: Vec<(&'static str, bool, ClickHandler)>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(4.))
        .bg(rgb(palette().control_bg))
        .border_1()
        .border_color(rgb(palette().border))
        .children(
            options
                .into_iter()
                .enumerate()
                .map(|(index, (label, selected, on_click))| {
                    div()
                        .id((id_prefix, index))
                        .h(px(24.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(rgb(if selected {
                            palette().text
                        } else {
                            palette().text_secondary
                        }))
                        .when(selected, |element| element.bg(rgb(palette().surface_active)))
                        .when(!selected, |element| {
                            element.hover(|style| style.bg(rgb(palette().item_hover)))
                        })
                        .on_click(on_click)
                        .child(label)
                }),
        )
}

fn small_button(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .rounded(px(4.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(rgb(palette().control_bg))
        .border_1()
        .border_color(rgb(palette().border_strong))
        .text_size(px(12.))
        .text_color(rgb(palette().text))
        .hover(|style| style.bg(rgb(palette().item_hover)))
        .on_click(on_click)
        .child(label)
}
