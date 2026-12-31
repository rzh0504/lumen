use super::*;

pub(super) type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub(super) fn slider_widget(
    id: &'static str,
    fraction: f32,
    bounds_slot: Rc<RefCell<Option<Bounds<Pixels>>>>,
    on_mouse_down: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_mouse_down)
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
                            origin: point(px(knob_x - knob / 2.0), px(top + (height - knob) / 2.0)),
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
        )
}

pub(super) fn segmented(
    id_prefix: &'static str,
    item_height: f32,
    options: Vec<(&'static str, bool, ClickHandler)>,
) -> Div {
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
                        .h(px(item_height))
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
                        .when(selected, |el| el.bg(rgb(palette().surface_active)))
                        .when(!selected, |el| {
                            el.hover(|style| style.bg(rgb(palette().item_hover)))
                        })
                        .on_click(on_click)
                        .child(label)
                }),
        )
}

struct Tooltip(gpui::SharedString);

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px((viewport_size(window).width - 24.).clamp(80., 560.)))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(5.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_md()
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(rgb(palette().text))
            .child(self.0.clone())
    }
}

pub(super) fn hint(
    text: impl Into<gpui::SharedString>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}

pub(super) const BAR_ICON_SIZE: f32 = 30.;

pub(super) fn icon_button(
    id: &'static str,
    icon: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(BAR_ICON_SIZE))
        .flex_none()
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .occlude()
        .text_color(rgb(palette().text))
        .hover(|style| style.bg(rgb(palette().surface_hover)))
        .active(|style| style.bg(rgb(palette().surface_active)))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(px(16.))
                .text_color(rgb(palette().text)),
        )
}

pub(super) fn borderless_nav_button(
    id: &'static str,
    icon: &'static str,
    delta: isize,
    left: bool,
    cx: &mut Context<LumenApp>,
) -> Div {
    let container = if left {
        div().absolute().top_0().bottom_0().left(px(10.))
    } else {
        div().absolute().top_0().bottom_0().right(px(10.))
    };
    container.flex().items_center().child(
        div()
            .id(id)
            .w(px(34.))
            .h(px(60.))
            .rounded(px(5.))
            .bg(rgb(0x000000).opacity(0.45))
            .hover(|style| style.bg(rgb(0x000000).opacity(0.7)))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .occlude()
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.step(delta, cx);
            }))
            .child(
                svg()
                    .path(icon)
                    .size(px(18.))
                    .text_color(rgb(palette().text)),
            ),
    )
}

pub(super) fn window_control_button(
    id: &'static str,
    icon: &'static str,
    area: WindowControlArea,
    close: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(46.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .occlude()
        .window_control_area(area)
        .on_click(on_click)
        .when(close, |el| {
            el.hover(|style| style.bg(rgb(palette().close_hover)))
        })
        .when(!close, |el| {
            el.hover(|style| style.bg(rgb(palette().surface_hover)))
        })
        .child(
            svg()
                .path(icon)
                .size(px(14.))
                .text_color(rgb(palette().text)),
        )
}

pub(super) const MENU_ROW_HEIGHT: f32 = 32.;
const MENU_INSET: f32 = 5.;
const DIVIDER_MARGIN: f32 = 4.;

pub(super) const fn menu_height(rows: usize, dividers: usize) -> f32 {
    2. * (MENU_INSET + 1.)
        + rows as f32 * MENU_ROW_HEIGHT
        + dividers as f32 * (2. * DIVIDER_MARGIN + 1.)
}

pub(super) fn menu_panel(id: &'static str, width: f32, available_height: f32) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .w(px(width))
        .max_h(px(available_height.max(0.)))
        .overflow_y_scroll()
        .py(px(MENU_INSET))
        .rounded(px(9.))
        .bg(rgb(palette().surface_elevated))
        .border_1()
        .border_color(rgb(palette().border_strong))
        .shadow_lg()
        .flex()
        .flex_col()
        .occlude()
}

pub(super) fn horizontal_divider() -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .mx(px(12.))
        .my(px(DIVIDER_MARGIN))
        .bg(rgb(palette().border_strong))
}

pub(super) fn menu_row(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(MENU_ROW_HEIGHT))
        .flex_none()
        .mx(px(MENU_INSET))
        .px(px(10.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .occlude()
        .text_size(px(13.))
        .text_color(rgb(palette().text))
        .hover(|style| style.bg(rgb(palette().item_hover)))
        .active(|style| style.bg(rgb(palette().surface_active)))
}

pub(super) fn menu_item(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    shortcut: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    menu_row(id)
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(px(16.))
                .flex_none()
                .text_color(rgb(palette().text_secondary)),
        )
        .child(div().flex_1().min_w(px(0.)).truncate().child(label))
        .when(!shortcut.is_empty(), |row| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_secondary))
                    .child(shortcut),
            )
        })
}

pub(super) fn render_zoom_osd(text: &str, bottom: f32) -> AnyElement {
    div()
        .absolute()
        .bottom(px(bottom))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .px(px(14.))
                .h(px(32.))
                .rounded(px(4.))
                .bg(rgb(0x101010).opacity(0.82))
                .border_1()
                .border_color(rgb(0xFFFFFF).opacity(0.1))
                .flex()
                .items_center()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(palette().text))
                .child(text.to_owned()),
        )
        .into_any_element()
}

pub(super) fn render_toast(notice: &Notice, bottom: f32, cx: &mut Context<LumenApp>) -> AnyElement {
    let (background, border, icon_color, icon) = if notice.error {
        (
            palette().toast_error_bg,
            palette().toast_error_border,
            palette().danger,
            ICON_ALERT,
        )
    } else {
        (
            palette().toast_success_bg,
            palette().toast_success_border,
            palette().success,
            ICON_CHECK_CIRCLE,
        )
    };
    div()
        .absolute()
        .bottom(px(bottom))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .h(px(40.))
                .max_w_full()
                .mx(px(8.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(5.))
                .bg(rgb(background))
                .border_1()
                .border_color(rgb(border))
                .child(svg().path(icon).size(px(16.)).text_color(rgb(icon_color)))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(palette().text))
                        .truncate()
                        .min_w(px(0.))
                        .child(notice.message.clone()),
                )
                .when_some(notice.saved_path.clone(), |toast, path| {
                    toast.child(
                        div()
                            .id("open-export")
                            .flex_none()
                            .occlude()
                            .cursor_pointer()
                            .text_size(px(13.))
                            .text_color(rgb(palette().accent))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                if !this.modal_open() && !this.settings_open {
                                    this.open_path(path.clone(), cx);
                                }
                            }))
                            .child("打开"),
                    )
                }),
        )
        .into_any_element()
}
