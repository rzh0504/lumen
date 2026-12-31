use super::*;

const BAR_PADDING: f32 = 10.;
const NAV_WIDTH: f32 = 156.;
const ZOOM_WIDTH: f32 = 76.;
const FIT_WIDTH: f32 = 44.;
const BAR_GAP: f32 = 4.;

// On narrow windows the navigation moves left and yields space to zoom controls.
struct BarLayout {
    centered: bool,
    slider: bool,
    fit: bool,
    fullscreen: bool,
}

impl BarLayout {
    fn new(width: f32, editing: bool) -> Self {
        let available = width - 2. * BAR_PADDING - NAV_WIDTH;
        let centered = !editing && available >= 340.;
        let right = if centered { available / 2. } else { available };
        let fullscreen = !editing && width >= 310.;
        let after_zoom = right
            - ZOOM_WIDTH
            - if fullscreen {
                BAR_ICON_SIZE + BAR_GAP
            } else {
                0.
            };
        Self {
            centered,
            slider: after_zoom >= FIT_WIDTH + SLIDER_WIDTH + 2. * BAR_GAP && width >= 760.,
            fit: after_zoom >= FIT_WIDTH + BAR_GAP,
            fullscreen,
        }
    }

    fn menu_right(&self) -> f32 {
        BAR_PADDING
            + if self.fullscreen {
                BAR_ICON_SIZE + BAR_GAP
            } else {
                0.
            }
    }
}

impl LumenApp {
    pub(super) fn render_bottom_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let viewer = self.viewer_size(window);
        let layout = BarLayout::new(viewer.width, self.editor.is_some());
        let mut bar = div()
            .id("lumen-bottombar")
            .h(px(BOTTOM_BAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(rgb(palette().surface))
            .border_t_1()
            .border_color(rgb(palette().border))
            .occlude()
            .flex()
            .items_center()
            .justify_between()
            .px(px(BAR_PADDING))
            .text_size(px(12.5))
            .text_color(rgb(palette().text_secondary));
        if let Some(editor) = &self.editor {
            let (message, color) = match editor.error_text() {
                Some(error) => (error, palette().danger),
                None => (editor.hint(), palette().text_secondary),
            };
            if viewer.width >= 860. {
                bar = bar.child(self.render_metadata(viewer.width));
            } else if editor.is_dirty() {
                bar = bar.child(
                    div()
                        .flex_none()
                        .mr(px(10.))
                        .text_color(rgb(palette().accent))
                        .child("未保存"),
                );
            }
            bar = bar.child(
                div()
                    .id("edit-hint")
                    .flex_1()
                    .min_w(px(0.))
                    .mr(px(8.))
                    .truncate()
                    .text_color(rgb(color))
                    .tooltip(hint(message.to_owned()))
                    .child(message.to_owned()),
            );
        } else {
            if layout.centered || self.entries.len() <= 1 {
                bar = bar.child(self.render_metadata(viewer.width));
            }
            if self.entries.len() > 1 {
                bar = bar.child(self.render_navigation(viewer.width, cx));
            }
        }
        if let Some(image_size) = self.image_size() {
            let scale = view::effective_scale(
                self.view_state(),
                viewer,
                image_size,
                window.scale_factor(),
                self.fit_allow_upscale(),
            );
            bar = bar.child(self.render_zoom_controls(scale, layout, window, cx));
        }
        bar
    }

    fn render_metadata(&self, width: f32) -> Div {
        let mut row = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .items_center()
            .pr(px(10.));
        let Some(image) = self.displayed.as_ref() else {
            return row;
        };
        if self.target.as_ref() != Some(&image.path) {
            return row.child("正在加载…");
        }
        let (w, h) = self
            .editor
            .as_ref()
            .map(|e| e.dimensions())
            .unwrap_or((image.width, image.height));
        let format = &image.format_label;
        let size = format_bytes(image.file_size);
        let dimensions = format!("{w} × {h}");
        let dirty = self.editor.as_ref().is_some_and(editor::Editor::is_dirty);
        let mut details = format!("{format}  ·  {dimensions}  ·  {size}");
        let mut label = if width >= 700. && !dirty {
            details.clone()
        } else if width >= 480. {
            format!("{format}  ·  {dimensions}")
        } else {
            dimensions
        };
        if dirty {
            row = row.child(
                div()
                    .flex_none()
                    .mr(px(10.))
                    .text_color(rgb(palette().accent))
                    .child("未保存"),
            );
        } else if let Some((sw, sh)) = image.downsampled_from {
            let source = format!("已降采样，原图 {sw} × {sh}");
            details.push_str(&format!("  ·  {source}"));
            if width >= 1060. {
                label = details.clone();
            } else {
                label = format!("已降采样  ·  {w} × {h}");
            }
        }
        row.child(
            div()
                .id("image-metadata")
                .min_w(px(0.))
                .truncate()
                .tooltip(hint(details))
                .child(label),
        )
    }

    fn render_navigation(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let count = format!("{} / {}", self.index + 1, self.entries.len());
        let nav = |id, icon, label: &'static str, step, enabled: bool| {
            icon_button(
                id,
                icon,
                cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    if enabled && !this.modal_open() {
                        this.step(step, cx);
                    }
                }),
            )
            .when(!enabled, |el| el.opacity(0.32).cursor_default())
            .tooltip(hint(label))
        };
        div()
            .flex()
            .items_center()
            .justify_center()
            .min_w(px(0.))
            .w(px(NAV_WIDTH))
            .when(width >= 260., |row| {
                row.child(nav(
                    "bb-prev",
                    ICON_CHEVRON_LEFT,
                    "上一张  ←",
                    -1,
                    self.index > 0,
                ))
            })
            .child(
                div()
                    .id("bb-position")
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_center()
                    .tooltip(hint(count.clone()))
                    .child(count),
            )
            .when(width >= 260., |row| {
                row.child(nav(
                    "bb-next",
                    ICON_CHEVRON_RIGHT,
                    "下一张  →",
                    1,
                    self.index + 1 < self.entries.len(),
                ))
            })
    }

    fn render_zoom_controls(
        &self,
        scale: f32,
        layout: BarLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let fit = matches!(self.zoom, ZoomMode::Fit);
        let percent = format!("{}%", (scale * 100.).round().max(1.) as i32);
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(BAR_GAP))
            .when(layout.centered, |row| row.flex_1().min_w(px(0.)))
            .when(!layout.centered, |row| row.flex_none())
            .when(layout.fit, |row| {
                row.child(
                    div()
                        .id("bb-fit")
                        .w(px(FIT_WIDTH))
                        .h(px(28.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .occlude()
                        .when(fit, |el| el.text_color(rgb(palette().accent)))
                        .hover(|style| style.bg(rgb(palette().surface_hover)))
                        .tooltip(hint("适应窗口  0"))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.fit_view(window, cx);
                        }))
                        .child("适应"),
                )
            })
            .when(layout.slider, |row| {
                row.child(self.render_zoom_slider(scale, cx))
            })
            .child(
                div()
                    .id("bb-zoom-menu")
                    .w(px(ZOOM_WIDTH))
                    .h(px(28.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .occlude()
                    .text_color(rgb(palette().text))
                    .when(self.is_zoom_menu_open(), |el| {
                        el.bg(rgb(palette().surface_active))
                    })
                    .hover(|style| style.bg(rgb(palette().surface_hover)))
                    .tooltip(hint("缩放比例与预设"))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        if this.is_zoom_menu_open() {
                            this.close_zoom_menu(window, cx);
                        } else {
                            this.open_zoom_menu(window, cx);
                        }
                    }))
                    .child(percent)
                    .child(
                        svg()
                            .path(ICON_CHEVRON_DOWN)
                            .size(px(12.))
                            .text_color(rgb(palette().text_secondary)),
                    ),
            )
            .when(layout.fullscreen, |row| {
                row.child(
                    icon_button(
                        "bb-fullscreen",
                        ICON_FULLSCREEN,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.on_toggle_fullscreen(&ToggleFullscreen, window, cx);
                        }),
                    )
                    .tooltip(hint(if window.is_fullscreen() {
                        "退出全屏  F11"
                    } else {
                        "全屏  F11"
                    })),
                )
            })
    }

    fn render_zoom_slider(&self, scale: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let fraction = ((scale.max(SLIDER_MIN_SCALE) / SLIDER_MIN_SCALE).ln()
            / (SLIDER_MAX_SCALE / SLIDER_MIN_SCALE).ln())
        .clamp(0.0, 1.0);
        let bounds_slot = self.slider_bounds.clone();
        slider_widget(
            "zoom-slider",
            fraction,
            bounds_slot,
            cx.listener(Self::on_slider_mouse_down),
        )
        .on_mouse_move(cx.listener(Self::on_slider_mouse_move))
        .w(px(SLIDER_WIDTH))
        .h(px(SLIDER_HEIGHT))
    }

    pub(super) fn render_zoom_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let items: [(&'static str, Option<f32>); 5] = [
            ("适应窗口", None),
            ("50%", Some(0.5)),
            ("100%", Some(1.0)),
            ("200%", Some(2.0)),
            ("400%", Some(4.0)),
        ];
        let bottom = BOTTOM_BAR_HEIGHT
            + 6.0
            + if self.filmstrip_visible() {
                FILMSTRIP_HEIGHT
            } else {
                0.0
            };
        let layout = BarLayout::new(self.last_viewport_width, self.editor.is_some());
        let menu_height = viewport_size(window).height - bottom - 4.;
        let mut menu = menu_panel("zoom-menu", 160., menu_height)
            .bottom(px(bottom))
            .right(px(layout.menu_right()));
        if let Some(Popover::Zoom { input, input_error }) = self.popover.as_ref() {
            let input = input.clone();
            let invalid = *input_error;
            menu = menu
                .child(
                    div()
                        .flex_none()
                        .mx(px(10.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .h(px(28.))
                                        .px(px(7.))
                                        .rounded(px(4.))
                                        .bg(rgb(palette().control_bg))
                                        .border_1()
                                        .border_color(rgb(if invalid {
                                            palette().danger
                                        } else {
                                            palette().border_strong
                                        }))
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.5))
                                        .line_height(px(18.))
                                        .text_color(rgb(palette().text))
                                        .child(input),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(12.))
                                        .text_color(rgb(palette().text_secondary))
                                        .child("%"),
                                ),
                        )
                        .when(invalid, |element| {
                            element.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette().danger))
                                    .child("请输入 1–6400 的数值"),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette().text_muted))
                                .child("输入百分比后回车"),
                        ),
                )
                .child(horizontal_divider());
        }
        for (index, (label, target)) in items.into_iter().enumerate() {
            let selected = match (self.zoom, target) {
                (ZoomMode::Fit, None) => true,
                (ZoomMode::Fixed(scale), Some(value)) => (scale - value).abs() < 0.0001,
                _ => false,
            };
            menu = menu.child(
                menu_row(("zoom-item", index))
                    .justify_between()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.close_zoom_menu(window, cx);
                        match target {
                            None => this.fit_view(window, cx),
                            Some(scale) => this.animate_zoom_to(ZoomMode::Fixed(scale), window, cx),
                        }
                    }))
                    .child(label)
                    .when(selected, |row| {
                        row.child(
                            svg()
                                .path(ICON_CHECK)
                                .size(px(14.))
                                .text_color(rgb(palette().accent)),
                        )
                    }),
            );
        }
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_fit_when_the_window_is_resized() {
        for width in 260..=1280 {
            let width = width as f32;
            for editing in [true, false] {
                let layout = BarLayout::new(width, editing);
                let mut controls = ZOOM_WIDTH;
                if layout.fit {
                    controls += FIT_WIDTH + BAR_GAP;
                }
                if layout.slider {
                    controls += SLIDER_WIDTH + BAR_GAP;
                }
                if layout.fullscreen {
                    controls += BAR_ICON_SIZE + BAR_GAP;
                }
                let sides = if layout.centered { 2. } else { 1. };
                assert!(controls * sides + NAV_WIDTH + BAR_PADDING * 2. <= width);
                assert!(layout.menu_right() + 160. <= width);
            }
        }
    }

    #[test]
    fn compact_layout_preserves_zoom_and_navigation() {
        let compact = BarLayout::new(480., false);
        assert!(compact.fit && compact.fullscreen);
        assert!(!compact.slider && !compact.centered);
        let wide = BarLayout::new(1120., false);
        assert!(wide.centered && wide.slider);
        assert!(!BarLayout::new(1120., true).fullscreen);
    }
}
