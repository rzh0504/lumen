use gpui::{
    ClickEvent, Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px, rgb, svg,
};
use lumen::core::formats;
use lumen::core::settings::{CanvasColor, DefaultZoom, FilmstripMode, InteractionQuality};

use super::{ClickHandler, LumenApp, SettingsSection, format_bytes};
use crate::assets::*;
use crate::theme::*;

fn click(
    cx: &Context<LumenApp>,
    f: impl Fn(&mut LumenApp, &mut Context<LumenApp>) + 'static,
) -> ClickHandler {
    Box::new(cx.listener(move |this: &mut LumenApp, _: &ClickEvent, _window, cx| f(this, cx)))
}

const SIDEBAR_WIDTH: f32 = 184.;
const MAX_CONTENT_WIDTH: f32 = 840.;

pub(super) fn render(app: &mut LumenApp, width: f32, cx: &mut Context<LumenApp>) -> Div {
    let section = app.settings_section;
    let compact = width < 760.;
    let padding = if width < 480. {
        12.
    } else if compact {
        20.
    } else {
        32.
    };
    let sidebar_width = if compact { 0. } else { SIDEBAR_WIDTH };
    let content_width = (width - sidebar_width - padding * 2.).min(MAX_CONTENT_WIDTH);
    let content = match section {
        SettingsSection::General => appearance_section(app, cx),
        SettingsSection::Browsing => browsing_section(app, cx),
        SettingsSection::Performance => performance_section(app, cx),
        SettingsSection::Associations => associations_section(app, content_width, cx),
        SettingsSection::About => about_section(app, cx),
    };
    div()
        .size_full()
        .flex()
        .when(compact, |el| el.flex_col())
        .bg(rgb(palette().surface))
        .child(navigation(section, compact, width < 480., cx))
        .child(
            div()
                .id(("settings-scroll", section as usize))
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .items_center()
                .px(px(padding))
                .child(
                    div()
                        .w_full()
                        .max_w(px(MAX_CONTENT_WIDTH))
                        .flex_none()
                        .pt(px(if compact { 16. } else { 28. }))
                        .pb(px(32.))
                        .child(content),
                ),
        )
}

fn navigation(
    current: SettingsSection,
    compact: bool,
    icons_only: bool,
    cx: &mut Context<LumenApp>,
) -> impl IntoElement {
    let nav = [
        (SettingsSection::General, "外观", ICON_PALETTE),
        (SettingsSection::Browsing, "浏览", ICON_EYE),
        (SettingsSection::Performance, "性能", ICON_GAUGE),
        (SettingsSection::Associations, "文件关联", ICON_LINK),
        (SettingsSection::About, "关于", ICON_INFO),
    ];
    div()
        .id("settings-navigation")
        .flex_none()
        .flex()
        .gap(px(4.))
        .bg(rgb(palette().control_bg))
        .border_color(rgb(palette().border))
        .when(compact, |nav| nav.p(px(6.)).border_b_1())
        .when(!compact, |nav| {
            nav.w(px(SIDEBAR_WIDTH))
                .px(px(10.))
                .py(px(18.))
                .flex_col()
                .border_r_1()
                .overflow_y_scroll()
        })
        .children(nav.into_iter().map(|(section, label, icon)| {
            let active = section == current;
            div()
                .id(label)
                .h(px(36.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(if compact { 5. } else { 10. }))
                .when(compact, |item| item.flex_1().justify_center())
                .when(!compact, |item| item.flex_none().px(px(12.)))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(rgb(palette().text_secondary))
                .when(active, |item| {
                    item.bg(rgb(palette().accent).opacity(0.12))
                        .text_color(rgb(palette().accent))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |item| {
                    item.hover(|style| {
                        style
                            .bg(rgb(palette().surface_hover))
                            .text_color(rgb(palette().text))
                    })
                })
                .on_click(click(cx, move |this, cx| {
                    this.settings_section = section;
                    this.font_list_open = false;
                    cx.notify();
                }))
                .child(
                    svg()
                        .path(icon)
                        .size(px(16.))
                        .flex_none()
                        .text_color(rgb(if active {
                            palette().accent
                        } else {
                            palette().text_secondary
                        })),
                )
                .when(!icons_only, |item| item.child(label))
                .when(icons_only, |item| item.tooltip(super::hint(label)))
        }))
        .when(!compact, |nav| {
            nav.child(div().flex_1()).child(
                div()
                    .pl(px(12.))
                    .pt(px(12.))
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child(format!("Lumen {}", env!("CARGO_PKG_VERSION"))),
            )
        })
}

fn appearance_section(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> Div {
    let (canvas, remember_window, ui_font) = {
        let settings = &app.settings;
        (
            settings.canvas,
            settings.remember_window,
            settings.ui_font.clone(),
        )
    };
    let font_list_open = app.font_list_open;
    let font_names = if font_list_open {
        app.font_names.clone()
    } else {
        Vec::new()
    };

    let colors = [
        ("深色", CanvasColor::Dark),
        ("纯黑", CanvasColor::Black),
        ("中性灰", CanvasColor::Gray),
        ("浅色", CanvasColor::Light),
    ];
    let swatches = colors
        .into_iter()
        .enumerate()
        .map(|(index, (name, color))| {
            let selected = color == canvas;
            let check = if color == CanvasColor::Light {
                palette().accent_text
            } else {
                palette().accent
            };
            let sample = div()
                .w(px(36.))
                .h(px(26.))
                .rounded(px(5.))
                .bg(rgb(canvas_color(color)))
                .border_1()
                .border_color(rgb(palette().text_muted))
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |swatch| {
                    swatch
                        .border_2()
                        .border_color(rgb(palette().accent))
                        .child(svg().path(ICON_CHECK).size(px(15.)).text_color(rgb(check)))
                });
            div()
                .id(("set-canvas", index))
                .w(px(44.))
                .flex_none()
                .py(px(4.))
                .rounded(px(6.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(rgb(if selected {
                    palette().accent
                } else {
                    palette().text_secondary
                }))
                .hover(|style| style.bg(rgb(palette().item_hover)))
                .on_click(click(cx, move |this, cx| {
                    this.mutate_settings(cx, |s| s.canvas = color)
                }))
                .child(sample)
                .child(name)
        });
    let canvas_picker = div().flex().flex_wrap().gap(px(6.)).children(swatches);

    let font_button = div()
        .id("font-select")
        .w(px(200.))
        .max_w_full()
        .h(px(32.))
        .px(px(10.))
        .rounded(px(4.))
        .bg(rgb(palette().control_bg))
        .border_1()
        .border_color(rgb(if font_list_open {
            palette().accent
        } else {
            palette().border_strong
        }))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(rgb(palette().text))
        .hover(|style| style.bg(rgb(palette().surface_hover)))
        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
            if !this.font_list_open {
                this.load_font_names(cx);
            }
            this.font_list_open = !this.font_list_open;
            cx.notify();
        }))
        .child(div().min_w(px(0.)).truncate().child(ui_font.clone()))
        .child(
            svg()
                .path(ICON_CHEVRON_DOWN)
                .flex_none()
                .size(px(13.))
                .text_color(rgb(palette().text_muted)),
        );

    let mut font_card = card().child(row(
        "界面字体",
        "用于标题栏、工具栏和设置页。展开列表可预览字体。",
        font_button,
    ));
    if font_list_open && !font_names.is_empty() {
        font_card = font_card.child(card_divider());
        let mut list = div()
            .id("font-list-scroll")
            .max_h(px(252.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .py(px(4.));
        for (index, name) in font_names.into_iter().enumerate() {
            let selected = name.eq_ignore_ascii_case(&ui_font);
            let value = name.clone();
            let display = name.clone();
            let mut item = div()
                .id(("font-item", index))
                .h(px(32.))
                .flex_none()
                .mx(px(6.))
                .px(px(10.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .cursor_pointer()
                .when(selected, |item| {
                    item.bg(rgb(palette().accent).opacity(0.10))
                })
                .hover(|style| style.bg(rgb(palette().item_hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.font_list_open = false;
                    let chosen = value.clone();
                    this.mutate_settings(cx, move |s| s.ui_font = chosen);
                }))
                .child(
                    div()
                        .font_family(name)
                        .text_size(px(13.))
                        .text_color(rgb(if selected {
                            palette().text
                        } else {
                            palette().text_secondary
                        }))
                        .truncate()
                        .child(display),
                );
            if selected {
                item = item.child(
                    svg()
                        .path(ICON_CHECK)
                        .size(px(14.))
                        .text_color(rgb(palette().accent)),
                );
            }
            list = list.child(item);
        }
        font_card = font_card.child(list);
    }

    div()
        .flex()
        .flex_col()
        .child(page_header("外观", "自定义看图窗口的显示效果"))
        .child(section_label("界面"))
        .child(font_card)
        .child(div().h(px(8.)))
        .child(group(vec![row(
            "画布背景",
            "仅改变图片周围的底色，界面主题保持不变。",
            canvas_picker,
        )]))
        .child(section_label("窗口"))
        .child(group(vec![row(
            "记住窗口位置和大小",
            "下次启动时恢复上次的窗口布局。",
            toggle(
                "set-remember-window",
                remember_window,
                click(cx, |this, cx| {
                    this.mutate_settings(cx, |s| s.remember_window = !s.remember_window);
                }),
            ),
        )]))
}

fn browsing_section(app: &mut LumenApp, cx: &mut Context<LumenApp>) -> Div {
    let (
        default_zoom,
        allow_upscale,
        zoom_osd,
        interaction_quality,
        borderless_mode,
        preload,
        autoplay,
    ) = {
        let settings = &app.settings;
        (
            settings.default_zoom,
            settings.fit_allow_upscale,
            settings.zoom_osd,
            settings.interaction_quality,
            settings.borderless_mode,
            settings.preload_neighbors,
            settings.autoplay_animation,
        )
    };
    let filmstrip_options = [
        ("自动", FilmstripMode::Auto),
        ("固定", FilmstripMode::Pinned),
        ("关闭", FilmstripMode::Hidden),
    ]
    .into_iter()
    .map(|(label, mode)| {
        (
            label,
            app.settings.filmstrip == mode,
            click(cx, move |this, cx| {
                this.mutate_settings(cx, |s| s.filmstrip = mode);
            }),
        )
    })
    .collect();
    let quality_options = vec![
        (
            "自动",
            interaction_quality == InteractionQuality::Auto,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.interaction_quality = InteractionQuality::Auto);
            }),
        ),
        (
            "高画质",
            interaction_quality == InteractionQuality::High,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.interaction_quality = InteractionQuality::High);
            }),
        ),
        (
            "流畅",
            interaction_quality == InteractionQuality::Smooth,
            click(cx, |this, cx| {
                this.mutate_settings(cx, |s| s.interaction_quality = InteractionQuality::Smooth);
            }),
        ),
    ];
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
        .child(page_header("浏览", "设置图片的显示方式、缩放和加载行为"))
        .child(section_label("显示"))
        .child(group(vec![
            row(
                "缩略图栏",
                match app.settings.filmstrip {
                    FilmstripMode::Auto => "鼠标靠近图片底部时显示缩略图。",
                    FilmstripMode::Pinned => "在图片下方为缩略图留出固定空间。",
                    FilmstripMode::Hidden => "隐藏缩略图，可从标题栏重新开启。",
                },
                super::segmented("set-filmstrip", 26.0, filmstrip_options),
            ),
            row(
                "默认以无边框贴图打开",
                "按 F10 或 Esc 可临时切回普通窗口。",
                toggle(
                    "set-borderless-mode",
                    borderless_mode,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |s| s.borderless_mode = !s.borderless_mode);
                    }),
                ),
            ),
        ]))
        .child(section_label("缩放"))
        .child(group(vec![
            row(
                "默认缩放",
                "打开或切换图片时使用此比例。",
                super::segmented("set-default-zoom", 26.0, zoom_options),
            ),
            row(
                "允许放大小图",
                "适应窗口时，允许小图放大到 100% 以上。",
                toggle(
                    "set-fit-upscale",
                    allow_upscale,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |s| s.fit_allow_upscale = !s.fit_allow_upscale);
                    }),
                ),
            ),
            row(
                "显示缩放提示",
                "缩放后短暂显示比例。贴图模式下可在顶部查看。",
                toggle(
                    "set-zoom-osd",
                    zoom_osd,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |s| s.zoom_osd = !s.zoom_osd);
                    }),
                ),
            ),
            row(
                "拖动与缩放画质",
                match interaction_quality {
                    InteractionQuality::Auto => "拖动或缩放大图时使用预览，停下后恢复高清。",
                    InteractionQuality::High => "优先显示大图细节，拖动或缩放时可能较慢。",
                    InteractionQuality::Smooth => "优先使用预览图，放大后细节可能较少。",
                },
                super::segmented("set-interaction-quality", 26.0, quality_options),
            ),
        ]))
        .child(section_label("加载"))
        .child(group(vec![
            row(
                "预加载相邻图片",
                "在后台加载前后各一张图片，加快切换速度。",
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
                "支持 GIF、WebP、APNG、AVIF、HEIC / HEIF 和 WebM。",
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
    let cache_summary = match app.thumb_cache_stats {
        Some((files, bytes)) => format!("{files} 个文件 · {}", format_bytes(bytes)),
        None => "正在统计…".to_string(),
    };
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
            "动图按帧计入。超出上限时，先清除最久未查看的图片。",
            super::segmented("set-cache-budget", 26.0, cache_options)
                .max_w_full()
                .flex_wrap(),
        )]))
        .child(section_label("缩略图"))
        .child(group(vec![row(
            "缩略图磁盘缓存",
            format!("{cache_summary}，位于 %LOCALAPPDATA%\\lumen\\thumbs"),
            button(
                "set-clear-thumbs",
                "清理缓存",
                Some(ICON_TRASH),
                ButtonKind::Secondary,
                click(cx, |this, cx| this.clear_thumb_cache(cx)),
            ),
        )]))
}

fn associations_section(app: &mut LumenApp, width: f32, cx: &mut Context<LumenApp>) -> Div {
    let exe_path = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "未知".into());
    let selected_ids = app.settings.selected_association_ids();
    let selected_count = selected_ids.len();
    let total_count = formats::all_formats().count();

    let select_header = div()
        .pt(px(20.))
        .pb(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette().text_secondary))
                .child("文件类型"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette().accent))
                        .child(format!("已选 {selected_count} / {total_count}")),
                )
                .child(text_button(
                    "assoc-select-all",
                    "全选",
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |settings| {
                            settings.set_all_association_formats(true);
                        });
                    }),
                ))
                .child(text_button(
                    "assoc-select-none",
                    "全不选",
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |settings| {
                            settings.set_all_association_formats(false);
                        });
                    }),
                )),
        );

    // Reserve 12 px on each side and an 8 px gap between format tiles.
    let columns = ((width - 26. + 8.) / (164. + 8.)).floor().clamp(1., 4.) as u16;
    let mut categories = card().p(px(12.)).gap(px(10.));
    for category in formats::FORMAT_CATEGORIES {
        let items: Vec<Stateful<Div>> = category
            .formats
            .iter()
            .map(|format| {
                let id = format.id;
                format_option(
                    id,
                    format.label,
                    format.extensions,
                    selected_ids.iter().any(|selected| selected.as_str() == id),
                    click(cx, move |this, cx| {
                        this.mutate_settings(cx, |settings| {
                            settings.toggle_association_format(id);
                        });
                    }),
                )
            })
            .collect();
        categories = categories
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_secondary))
                    .child(category.label),
            )
            .child(div().grid().grid_cols(columns).gap(px(8.)).children(items));
    }

    div()
        .flex()
        .flex_col()
        .child(page_header("文件关联", "在资源管理器中使用 Lumen 打开图片"))
        .child(select_header)
        .child(categories)
        .child(section_label("注册到「打开方式」"))
        .child(
            card()
                .px(px(16.))
                .py(px(14.))
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.))
                        .text_color(rgb(palette().text_secondary))
                        .child("仅为当前用户注册所选格式，保留现有默认应用。若要默认使用 Lumen，请在注册后点击「设为默认…」。"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(6.))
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
                        ))
                        .child(button(
                            "assoc-default-apps",
                            "设为默认…",
                            None,
                            ButtonKind::Secondary,
                            click(cx, |this, cx| this.open_default_apps(cx)),
                        )),
                ),
        )
        .child(section_label("程序位置"))
        .child(card().p(px(14.)).child(
            div().id("settings-exe-path").truncate().text_size(px(12.5))
                .text_color(rgb(palette().text_secondary))
                .tooltip(super::hint(exe_path.clone())).child(exe_path)
        ))
}

fn about_section(app: &LumenApp, cx: &mut Context<LumenApp>) -> Div {
    let update_description = if app.update_checking {
        "正在检查更新…".to_string()
    } else {
        app.update_status
            .clone()
            .unwrap_or_else(|| format!("当前版本 {}", env!("CARGO_PKG_VERSION")))
    };
    let update_button_label = if app.update_checking {
        "检查中…"
    } else if app.latest_release.is_some() {
        "查看更新"
    } else {
        "检查更新"
    };
    let shortcuts: [(&str, &str); 18] = [
        ("打开图片", "Ctrl+O"),
        ("打开文件夹", "Ctrl+Shift+O"),
        ("打开设置", "Ctrl+,"),
        ("上一张 / 下一张", "← → / Space"),
        ("第一张 / 最后一张", "Home / End"),
        ("适应窗口 / 100%", "0 / 1"),
        ("放大 / 缩小", "= / -"),
        ("全屏", "F11"),
        ("无边框贴图 / 退出", "F10 / Esc"),
        ("缩放（以光标为中心）", "滚轮"),
        ("平移 / 移动贴图", "按住左键拖动"),
        ("切换适应 / 100%", "双击"),
        ("输入精确缩放", "点击缩放比例"),
        ("图片右键菜单", "鼠标右键"),
        ("复制图片", "Ctrl+C"),
        ("另存为 / 格式转换", "Ctrl+Shift+S"),
        ("编辑图片", "Ctrl+E"),
        ("重命名 / 删除到回收站", "F2 / Delete"),
    ];
    div()
        .flex()
        .flex_col()
        .child(page_header("关于", "版本信息与快捷键"))
        .child(section_label("版本"))
        .child(group(vec![row(
            "Lumen",
            format!("Windows 看图工具 · v{}", env!("CARGO_PKG_VERSION")),
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child("基于 GPUI 0.3.0"),
        )]))
        .child(section_label("更新"))
        .child(group(vec![
            row(
                "检查更新",
                update_description,
                button(
                    "settings-check-update",
                    update_button_label,
                    None,
                    ButtonKind::Secondary,
                    click(cx, |this, cx| this.check_updates_manually(cx)),
                ),
            ),
            row(
                "启动时自动检查更新",
                "后台检查 GitHub Releases，发现新版本时提示",
                toggle(
                    "settings-auto-check-update",
                    app.settings.auto_check_update,
                    click(cx, |this, cx| {
                        this.mutate_settings(cx, |settings| {
                            settings.auto_check_update = !settings.auto_check_update;
                        });
                    }),
                ),
            ),
        ]))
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
        .child(
            div()
                .text_size(px(22.))
                .line_height(px(30.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette().text))
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(palette().text_secondary))
                .child(subtitle),
        )
}

fn section_label(label: &'static str) -> Div {
    div()
        .pt(px(20.))
        .pb(px(8.))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette().text_secondary))
        .child(label)
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .bg(rgb(palette().surface_elevated))
        .border_1()
        .border_color(rgb(palette().border))
        .overflow_hidden()
}

fn card_divider() -> Div {
    div().h(px(1.)).mx(px(16.)).bg(rgb(palette().border_strong))
}

fn group(rows: Vec<Div>) -> Div {
    let mut container = card();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            container = container.child(card_divider());
        }
        container = container.child(row);
    }
    container
}

fn row(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(px(20.))
        .gap_y(px(10.))
        .px(px(16.))
        .py(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .flex_grow_1()
                .flex_basis(px(228.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.))
                        .text_color(rgb(palette().text_secondary))
                        .child(description.into()),
                ),
        )
        .child(div().flex_none().max_w_full().child(control))
}

fn shortcut_row(action: &'static str, keys: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(8.))
        .px(px(16.))
        .py(px(9.))
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(palette().text_secondary))
                .child(action),
        )
        .child(
            div()
                .px(px(8.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(rgb(palette().control_bg))
                .border_1()
                .border_color(rgb(palette().border))
                .text_size(px(12.))
                .font_family("Consolas")
                .text_color(rgb(palette().text))
                .child(keys),
        )
}

fn toggle(id: &'static str, on: bool, on_click: ClickHandler) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .w(px(40.))
        .h(px(20.))
        .rounded_full()
        .bg(rgb(if on {
            palette().accent
        } else {
            palette().control_bg
        }))
        .border_1()
        .border_color(rgb(if on {
            palette().accent
        } else {
            palette().border_strong
        }))
        .cursor_pointer()
        .hover(move |style| {
            if on {
                style.bg(rgb(palette().accent_hover))
            } else {
                style.border_color(rgb(palette().text_secondary))
            }
        })
        .on_click(on_click)
        .child(
            div()
                .absolute()
                .top(px(3.))
                .left(px(if on { 23. } else { 3. }))
                .size(px(12.))
                .rounded_full()
                .bg(rgb(if on {
                    palette().accent_text
                } else {
                    palette().text_secondary
                })),
        )
}

fn text_button(id: &'static str, label: &'static str, on_click: ClickHandler) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(24.))
        .px(px(8.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(rgb(palette().text_secondary))
        .hover(|style| {
            style
                .bg(rgb(palette().item_hover))
                .text_color(rgb(palette().text))
        })
        .on_click(on_click)
        .child(label)
}

fn format_option(
    id: &'static str,
    label: &'static str,
    extensions: &'static [&'static str],
    selected: bool,
    on_click: ClickHandler,
) -> Stateful<Div> {
    let ext_text = extensions
        .iter()
        .map(|ext| format!(".{ext}"))
        .collect::<Vec<_>>()
        .join(" ");
    div()
        .id(id)
        .min_w(px(0.))
        .py(px(8.))
        .px(px(10.))
        .rounded(px(6.))
        .bg(if selected {
            rgb(palette().accent).opacity(0.08)
        } else {
            rgb(palette().surface)
        })
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(palette().item_hover)))
        .on_click(on_click)
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(if selected {
                    palette().accent
                } else {
                    palette().border_strong
                }))
                .bg(rgb(if selected {
                    palette().accent
                } else {
                    palette().control_bg
                }))
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| {
                    el.child(
                        svg()
                            .path(ICON_CHECK)
                            .size(px(11.))
                            .text_color(rgb(palette().accent_text)),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(16.))
                        .text_color(rgb(palette().text_secondary))
                        .child(ext_text),
                ),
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
        ButtonKind::Primary => (
            palette().accent,
            palette().accent_hover,
            palette().accent,
            palette().accent_text,
        ),
        ButtonKind::Secondary => (
            palette().control_bg,
            palette().item_hover,
            palette().border_strong,
            palette().text,
        ),
    };
    let mut element = div()
        .id(id)
        .h(px(32.))
        .px(px(14.))
        .rounded(px(4.))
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
            ButtonKind::Primary => palette().accent_text,
            ButtonKind::Secondary => palette().text_secondary,
        };
        element = element.child(svg().path(icon).size(px(13.)).text_color(rgb(icon_color)));
    }
    element.child(label)
}
