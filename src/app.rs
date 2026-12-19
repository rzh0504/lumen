use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, anyhow};
use gpui::{
    Context, Div, ExternalPaths, FocusHandle, ObjectFit, PathPromptOptions, Render, RenderImage,
    StyledImage, SvgRenderer, Window, actions, div, img, prelude::*, px, rgb,
};
use lumen::core::decode::{self, DecodedFile, RasterImage};
use lumen::core::formats;

actions!(lumen, [OpenFile]);

const CANVAS: u32 = 0x0E0F11;
const TEXT: u32 = 0xE7E9EC;
const TEXT_MUTED: u32 = 0x878D96;
const HUD_BG: u32 = 0x1A1C20;

enum Status {
    Empty,
    Loading { name: String },
    Ready {
        name: String,
        width: u32,
        height: u32,
        decode_ms: f64,
    },
    Error { message: String },
}

pub struct LumenApp {
    focus_handle: FocusHandle,
    image: Option<Arc<RenderImage>>,
    status: Status,
    request_id: u64,
}

impl LumenApp {
    pub fn new(initial: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut app = Self {
            focus_handle,
            image: None,
            status: Status::Empty,
            request_id: 0,
        };
        if let Some(path) = initial {
            app.open_path(path, cx);
        }
        app
    }

    fn on_open_file(&mut self, _: &OpenFile, _window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("打开图片".into()),
        });
        cx.spawn(async move |this, cx| {
            match receiver.await {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        let _ = this.update(cx, |this, cx| this.open_path(path, cx));
                    }
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(err)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.fail(format!("打开文件对话框失败：{err}"), cx);
                    });
                }
            }
        })
        .detach();
    }

    fn on_drop_paths(
        &mut self,
        paths: &ExternalPaths,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        if path.is_dir() {
            self.fail(format!("暂不支持文件夹：{}", display_name(&path)), cx);
        } else {
            self.open_path(path, cx);
        }
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.status = Status::Error { message };
        cx.notify();
    }

    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = display_name(&path);
        if !formats::is_supported_path(&path) {
            self.fail(format!("不支持的格式：{name}"), cx);
            return;
        }

        self.request_id += 1;
        let request_id = self.request_id;
        if let Some(old) = self.image.take() {
            cx.drop_image(old, None);
        }
        self.status = Status::Loading { name };
        cx.notify();

        let svg_renderer = cx.svg_renderer();
        let loader = cx
            .background_executor()
            .spawn(async move { load_image(&path, svg_renderer) });
        cx.spawn(async move |this, cx| {
            let result = loader.await;
            let _ = this.update(cx, |this, cx| {
                if this.request_id != request_id {
                    return;
                }
                match result {
                    Ok(loaded) => {
                        this.image = Some(loaded.image);
                        this.status = Status::Ready {
                            name: loaded.name,
                            width: loaded.width,
                            height: loaded.height,
                            decode_ms: loaded.decode_ms,
                        };
                    }
                    Err(err) => {
                        this.status = Status::Error {
                            message: format!("解码失败：{err:#}"),
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn status_line(&self) -> Option<String> {
        match &self.status {
            Status::Ready {
                name,
                width,
                height,
                decode_ms,
            } => Some(format!("{name} · {width} × {height} · {decode_ms:.1} ms")),
            _ => None,
        }
    }
}

struct LoadedImage {
    name: String,
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    decode_ms: f64,
}

fn load_image(path: &Path, svg_renderer: SvgRenderer) -> Result<LoadedImage> {
    let started = Instant::now();
    let decoded = decode::decode_file(path)?;
    let image = match decoded {
        DecodedFile::Raster(raster) => raster_to_render_image(raster)?,
        DecodedFile::Svg(bytes) => svg_renderer.render_single_frame(&bytes, 1.0)?,
    };
    let decode_ms = started.elapsed().as_secs_f64() * 1000.0;
    let size = image.size(0);
    Ok(LoadedImage {
        name: display_name(path),
        image,
        width: size.width.0 as u32,
        height: size.height.0 as u32,
        decode_ms,
    })
}

fn raster_to_render_image(raster: RasterImage) -> Result<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(raster.width, raster.height, raster.bgra)
        .ok_or_else(|| anyhow!("像素缓冲区尺寸不符"))?;
    let frame = image::Frame::new(buffer);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn empty_state(title: String, hint: Option<&str>) -> Div {
    let mut element = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(div().text_lg().text_color(rgb(TEXT)).child(title));
    if let Some(hint) = hint {
        element = element.child(
            div()
                .text_sm()
                .text_color(rgb(TEXT_MUTED))
                .child(hint.to_owned()),
        );
    }
    element
}

impl Render for LumenApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if let Some(image) = self.image.clone() {
            img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            match &self.status {
                Status::Empty => empty_state(
                    "把图片或 SVG 拖到这里".into(),
                    Some("或按 Ctrl+O 打开文件 · 支持 JPEG / PNG / WebP / GIF / BMP / ICO / TIFF / SVG"),
                )
                .into_any_element(),
                Status::Loading { name } => {
                    empty_state(format!("正在解码 {name}"), None).into_any_element()
                }
                Status::Error { message } => {
                    empty_state(message.clone(), Some("也可以把图片或 SVG 拖到这里")).into_any_element()
                }
                Status::Ready { .. } => empty_state("正在等待图片".into(), None).into_any_element(),
            }
        };

        let mut root = div()
            .id("lumen-root")
            .relative()
            .size_full()
            .bg(rgb(CANVAS))
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .track_focus(&self.focus_handle)
            .on_drop(cx.listener(Self::on_drop_paths))
            .on_action(cx.listener(Self::on_open_file))
            .child(body);

        if let Some(line) = self.status_line() {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(14.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(rgb(HUD_BG))
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(line),
                    ),
            );
        }
        root
    }
}
