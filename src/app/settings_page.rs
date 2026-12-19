use gpui::{
    App, ClickEvent, Context, Div, FontWeight, SharedString, Stateful, Window, div, prelude::*, px,
    rgb, svg,
};
use lumen::core::settings::{CanvasColor, DefaultZoom};

use super::{LumenApp, SettingsSection, format_bytes};
use crate::assets::*;
use crate::theme::*;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn click(
    cx: &Context<LumenApp>,
    f: impl Fn(&mut LumenApp, &mut Context<LumenApp>) + 'static,
) -> ClickHandler {
    Box::new(cx.listener(move |this: &mut LumenApp, _: &ClickEvent, _window, cx| f(this, cx)))
}

pub(super) fn render(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> Div {
    let section = app.settings_section;
    let sidebar = sidebar(section, cx);
    let content = match section {
        SettingsSection::General => general_section(app, cx),
        SettingsSection::Browsing => browsing_section(app, cx),
        SettingsSection::Performance => performance_section(app, cx),
        SettingsSection::Associations => associations_section(cx),
        SettingsSection::About => about_section(),
    };
    div()
        .size_full()
        .flex()
        .bg(rgb(PAGE_BG))
        .child(sidebar)
        .child(
            div()
                .id("settings-scroll")
                .flex_1()
                .h_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .w(px(760.))
                        .pl(px(48.))
                        .pr(px(32.))
                        .py(px(34.))
                        .child(content),
                ),
        )
}

fn sidebar(current: SettingsSection, cx: &mut Context<LumenApp>) -> Div {
    let nav = [
        (SettingsSection::General, "常规", ICON_SLIDERS),
        (SettingsSection::Browsing, "浏览", ICON_EYE),
        (SettingsSection::Performance, "性能", ICON_GAUGE),
        (SettingsSection::Associations, "文件关联", ICON_LINK),
        (SettingsSection::About, "关于", ICON_INFO),
    ];
    div()
        .w(px(212.))
        .h_full()
        .flex()
        .flex_col()
        .bg(rgb(SURFACE))
        .border_r_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .h(px(52.))
                .px(px(16.))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child("设置"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(8.))
                .pt(px(6.))
                .children(nav.into_iter().map(|(section, label, icon)| {
                    nav_item(
                        label,
                        icon,
                        section == current,
                        click(cx, move |this, cx| {
                            this.settings_section = section;
                            cx.notify();
                        }),
                    )
                })),
        )
        .child(div().flex_1())
        .child(
            div()
                .px(px(16.))
                .pb(px(14.))
                .text_size(px(11.))
                .text_color(rgb(TEXT_MUTED))
                .child(format!("Lumen {}", env!("CARGO_PKG_VERSION"))),
        )
}

fn nav_item(label: &'static str, icon: &'static str, active: bool, on_click: ClickHandler) -> Stateful<Div> {
    div()
        .id(label)
        .h(px(32.))
        .px(px(10.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(rgb(if active { TEXT } else { TEXT_SECONDARY }))
        .when(active, |el| el.bg(rgb(SURFACE_ACTIVE)))
        .when(!active, |el| el.hover(|style| style.bg(rgb(SURFACE_HOVER))))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(px(15.))
                .text_color(rgb(if active { TEXT } else { TEXT_MUTED })),
        )
        .child(label)
}

fn general_section(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> Div {
    let (canvas, remember_window) = {
        let settings = &app.settings;
        (settings.canvas, settings.remember_window)
    };
    let canvas_options = vec![
        (
            "深色",
            canvas == CanvasColor::Dark,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.canvas = CanvasColor::Dark);
            }),
        ),
        (
            "纯黑",
            canvas == CanvasColor::Black,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.canvas = CanvasColor::Black);
            }),
        ),
        (
            "中性灰",
            canvas == CanvasColor::Gray,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.canvas = CanvasColor::Gray);
            }),
        ),
    ];
    div()
        .flex()
        .flex_col()
        .child(page_header("常规", "窗口行为与画布背景"))
        .child(section_label("窗口"))
        .child(group(vec![
            row(
                "记住窗口位置和大小",
                "下次启动时恢复上次关闭时的窗口位置与尺寸",
                toggle(
                    "set-remember-window",
                    remember_window,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |s| s.remember_window = !s.remember_window);
                    }),
                ),
            ),
        ]))
        .child(section_label("画布背景"))
        .child(group(vec![row(
            "查看图片时的背景色",
            "衬托图片画面的中性底色，不影响界面主题",
            segmented("set-canvas", canvas_options),
        )]))
}

fn browsing_section(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> Div {
    let (default_zoom, allow_upscale, preload, autoplay) = {
        let settings = &app.settings;
        (
            settings.default_zoom,
            settings.fit_allow_upscale,
            settings.preload_neighbors,
            settings.autoplay_animation,
        )
    };
    let zoom_options = vec![
        (
            "适应窗口",
            default_zoom == DefaultZoom::Fit,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.default_zoom = DefaultZoom::Fit);
            }),
        ),
        (
            "100%",
            default_zoom == DefaultZoom::Actual,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.default_zoom = DefaultZoom::Actual);
            }),
        ),
    ];
    div()
        .flex()
        .flex_col()
        .child(page_header("浏览", "缩放、预加载与动图播放"))
        .child(section_label("缩放"))
        .child(group(vec![
            row(
                "打开图片时的默认缩放",
                "切换图片时使用适应窗口或 100% 实际大小",
                segmented("set-default-zoom", zoom_options),
            ),
            row(
                "适应窗口时允许放大超过 100%",
                "关闭时小图按 100% 显示；开启后小图会被放大铺满窗口",
                toggle(
                    "set-fit-upscale",
                    allow_upscale,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |s| s.fit_allow_upscale = !s.fit_allow_upscale);
                    }),
                ),
            ),
        ]))
        .child(section_label("加载"))
        .child(group(vec![
            row(
                "预加载相邻图片",
                "在后台提前解码前后各一张，切换时更快",
                toggle(
                    "set-preload",
                    preload,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |s| s.preload_neighbors = !s.preload_neighbors);
                    }),
                ),
            ),
            row(
                "自动播放动图",
                "自动播放 GIF、WebP、APNG 与 WebM 动画",
                toggle(
                    "set-autoplay",
                    autoplay,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |s| s.autoplay_animation = !s.autoplay_animation);
                    }),
                ),
            ),
        ]))
}

fn performance_section(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> Div {
    let cache_budget = app.settings.cache_budget_mb;
    let (thumb_files, thumb_bytes) = app.thumb_cache_stats.unwrap_or((0, 0));
    let cache_options: Vec<(&'static str, bool, ClickHandler)> = [
        ("128 MB", 128u32),
        ("256 MB", 256),
        ("512 MB", 512),
        ("1 GB", 1024),
    ]
    .into_iter()
    .map(|(label, megabytes)| {
        (
            label,
            cache_budget == megabytes,
            click(cx, move |this, cx| {
                this.mutate_settings(cx, |s| s.cache_budget_mb = megabytes);
            }),
        )
    })
    .collect();
    div()
        .flex()
        .flex_col()
        .child(page_header("性能", "内存与磁盘缓存"))
        .child(section_label("内存缓存"))
        .child(group(vec![row(
            "解码缓存上限",
            "保留已解码图片的内存预算，动图按帧数计入；超出后按最近使用顺序淘汰",
            segmented("set-cache-budget", cache_options),
        )]))
        .child(section_label("缩略图"))
        .child(group(vec![row(
            "缩略图磁盘缓存",
            format!(
                "{} 个文件 · {}，位于 %LOCALAPPDATA%\\lumen\\thumbs",
                thumb_files,
                format_bytes(thumb_bytes)
            ),
            button(
                "set-clear-thumbs",
                "清理缓存",
                Some(ICON_TRASH),
                ButtonKind::Secondary,
                click(cx, |this, cx| this.clear_thumb_cache(cx)),
            ),
        )]))
}

fn associations_section(cx: &mut Context<LumenApp>) -> Div {
    let exe_path = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "未知".into());
    div()
        .flex()
        .flex_col()
        .child(page_header("文件关联", "资源管理器「打开方式」集成"))
        .child(section_label("注册"))
        .child(group(vec![row(
            "注册到「打开方式」",
            "写入当前用户注册表（HKCU\\Software\\Classes），不会修改系统默认打开程序；支持 JPEG、PNG、WebP、GIF、BMP、ICO、TIFF、SVG、WebM",
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(button(
                    "assoc-register",
                    "注册",
                    None,
                    ButtonKind::Primary,
                    click(cx, |this, cx| this.register_associations(cx)),
                ))
                .child(button(
                    "assoc-unregister",
                    "取消注册",
                    None,
                    ButtonKind::Secondary,
                    click(cx, |this, cx| this.unregister_associations(cx)),
                )),
        )]))
        .child(section_label("程序位置"))
        .child(group(vec![row("Lumen 可执行文件", exe_path, div())]))
}

fn about_section() -> Div {
    let shortcuts: [(&str, &str); 10] = [
        ("打开文件", "Ctrl+O"),
        ("打开文件夹", "Ctrl+Shift+O"),
        ("打开设置", "Ctrl+,"),
        ("上一张 / 下一张", "← → / Space"),
        ("第一张 / 最后一张", "Home / End"),
        ("适应窗口 / 100%", "0 / 1"),
        ("放大 / 缩小", "= / -"),
        ("缩放（以光标为中心）", "滚轮"),
        ("平移", "按住左键拖动"),
        ("切换适应 / 100%", "双击"),
    ];
    div()
        .flex()
        .flex_col()
        .child(page_header("关于", "版本信息与快捷键"))
        .child(section_label("Lumen"))
        .child(group(vec![row(
            "Lumen",
            format!("版本 {} · Windows 优先的看图工具", env!("CARGO_PKG_VERSION")),
            div()
                .text_size(px(12.))
                .text_color(rgb(TEXT_MUTED))
                .child("基于 GPUI 0.3.0"),
        )]))
        .child(section_label("快捷键"))
        .child(group(
            shortcuts
                .into_iter()
                .map(|(action, keys)| shortcut_row(action, keys))
                .collect(),
        ))
}

// ----- widgets -----

fn page_header(title: &'static str, subtitle: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .pb(px(22.))
        .child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(TEXT_MUTED))
                .child(subtitle),
        )
}

fn section_label(label: &'static str) -> Div {
    div()
        .pt(px(20.))
        .pb(px(8.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT_MUTED))
        .child(label)
}

fn group(rows: Vec<Div>) -> Div {
    let mut group = div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .overflow_hidden();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            group = group.child(div().h(px(1.)).bg(rgb(BORDER)));
        }
        group = group.child(row.px(px(16.)).py(px(14.)));
    }
    group
}

fn row(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .flex_1()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(TEXT_MUTED))
                        .child(description.into()),
                ),
        )
        .child(div().flex_none().child(control))
}

fn shortcut_row(action: &'static str, keys: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.))
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(TEXT_SECONDARY))
                .child(action),
        )
        .child(
            div()
                .px(px(8.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(rgb(SURFACE_ELEVATED))
                .border_1()
                .border_color(rgb(BORDER_STRONG))
                .text_size(px(12.))
                .font_family("Consolas")
                .text_color(rgb(TEXT))
                .child(keys),
        )
}

fn toggle(id: &'static str, on: bool, on_click: ClickHandler) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .w(px(34.))
        .h(px(20.))
        .rounded_full()
        .bg(rgb(if on { ACCENT } else { SWITCH_OFF }))
        .cursor_pointer()
        .on_click(on_click)
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(if on { 16. } else { 2. }))
                .size(px(16.))
                .rounded_full()
                .bg(rgb(0xFFFFFF)),
        )
}

fn segmented(id_prefix: &'static str, options: Vec<(&'static str, bool, ClickHandler)>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(6.))
        .bg(rgb(PAGE_BG))
        .border_1()
        .border_color(rgb(BORDER))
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
                        .rounded(px(4.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(rgb(if selected { TEXT } else { TEXT_SECONDARY }))
                        .when(selected, |el| el.bg(rgb(SURFACE_ACTIVE)))
                        .when(!selected, |el| el.hover(|style| style.bg(rgb(SURFACE_HOVER))))
                        .on_click(on_click)
                        .child(label)
                }),
        )
}

#[derive(Clone, Copy)]
enum ButtonKind {
    Primary,
    Secondary,
}

fn button(
    id: &'static str,
    label: &'static str,
    icon: Option<&'static str>,
    kind: ButtonKind,
    on_click: ClickHandler,
) -> Stateful<Div> {
    let (background, hover, border, text) = match kind {
        ButtonKind::Primary => (ACCENT, ACCENT_HOVER, ACCENT, ACCENT_TEXT),
        ButtonKind::Secondary => (SURFACE_ELEVATED, SURFACE_HOVER, BORDER_STRONG, TEXT),
    };
    let mut element = div()
        .id(id)
        .h(px(30.))
        .px(px(12.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .bg(rgb(background))
        .border_1()
        .border_color(rgb(border))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(text))
        .hover(move |style| style.bg(rgb(hover)))
        .on_click(on_click);
    if let Some(icon) = icon {
        let icon_color = match kind {
            ButtonKind::Primary => ACCENT_TEXT,
            ButtonKind::Secondary => TEXT_SECONDARY,
        };
        element = element.child(svg().path(icon).size(px(13.)).text_color(rgb(icon_color)));
    }
    element.child(label)
}
