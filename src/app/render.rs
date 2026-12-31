use super::*;

impl LumenApp {
    // ----- rendering -----

    fn render_titlebar(&mut self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_maximized = window.is_maximized();
        let width = viewport_size(window).width;
        let path = self.current_path().filter(|_| !self.settings_open);
        let title_text = if self.settings_open {
            "设置".to_owned()
        } else {
            path.map(display_name).unwrap_or_else(|| "Lumen".into())
        };
        let mut left = div().flex().items_center().gap(px(3.)).flex_none();
        if self.settings_open {
            left = left.child(
                icon_button(
                    "title-back",
                    ICON_CHEVRON_LEFT,
                    cx.listener(|this, _: &ClickEvent, window, cx| this.close_settings(window, cx)),
                )
                .tooltip(hint("返回看图  Esc")),
            );
        } else if let Some(editor) = self.editor.as_ref() {
            left = left.child(
                div()
                    .pl(px(6.))
                    .text_size(px(12.5))
                    .text_color(rgb(palette().text_secondary))
                    .child(format!("编辑中 · {}", editor.active_tool_label())),
            );
        } else {
            left = left.child(
                icon_button(
                    "title-menu",
                    ICON_MORE,
                    cx.listener(|this, _: &ClickEvent, _window, cx| this.toggle_main_menu(cx)),
                )
                .when(self.is_menu_open(), |el| el.bg(rgb(palette().surface_active)))
                .tooltip(hint("打开文件、文件夹或设置")),
            );
            if width >= 400.
                && let Some(image) = &self.displayed
            {
                let ready = self.target.as_ref() == Some(&image.path);
                let editable = image.image.frame_count() == 1;
                left = left
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(16.))
                            .mx(px(4.))
                            .bg(rgb(palette().border_strong)),
                    )
                    .child(
                        icon_button(
                            "title-edit",
                            ICON_PENCIL,
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if ready && editable {
                                    this.open_editor(editor::EditTool::None, window, cx);
                                }
                            }),
                        )
                        .when(width >= 600., |el| {
                            el.w(px(62.)).gap(px(5.)).text_size(px(12.5)).child("编辑")
                        })
                        .when(!ready || !editable, |el| el.opacity(0.45).cursor_default())
                        .tooltip(hint(if !ready {
                            "图片加载中"
                        } else if !editable {
                            "暂不支持编辑动图或多帧图片"
                        } else {
                            "编辑图片  Ctrl+E"
                        })),
                    )
                    .child(
                        icon_button(
                            "title-sticker",
                            ICON_PIN,
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if ready {
                                    this.toggle_borderless(window, cx);
                                }
                            }),
                        )
                        .when(!ready, |el| el.opacity(0.45).cursor_default())
                        .tooltip(hint("无边框贴图  F10")),
                    );
            }
        }

        let mut right = div().flex().items_center().h_full();
        right = right
            .child(window_control_button(
                "win-min",
                ICON_MINIMIZE,
                WindowControlArea::Min,
                false,
                cx.listener(|_, _: &ClickEvent, window, _cx| window.minimize_window()),
            ))
            .child(window_control_button(
                "win-max",
                if is_maximized {
                    ICON_RESTORE
                } else {
                    ICON_MAXIMIZE
                },
                WindowControlArea::Max,
                false,
                cx.listener(|_, _: &ClickEvent, window, _cx| {
                    if window.is_fullscreen() {
                        window.toggle_fullscreen();
                    } else {
                        window.zoom_window();
                    }
                }),
            ))
            .child(window_control_button(
                "win-close",
                ICON_CLOSE,
                WindowControlArea::Close,
                true,
                cx.listener(|_, _: &ClickEvent, window, _cx| close_window(window)),
            ));

        div()
            .id("lumen-titlebar")
            .relative()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(rgb(palette().surface))
            .border_b_1()
            .border_color(rgb(palette().border))
            .occlude()
            .flex()
            .items_center()
            .justify_between()
            .pl(px(8.))
            .window_control_area(WindowControlArea::Drag)
            .child(left)
            .when(width >= 340., |bar| {
                // Reserve matching gutters for the actions and native caption controls.
                let gutter = if width >= 600. { 180. } else { 146. };
                bar.child(
                    div()
                        .absolute()
                        .left(px(gutter))
                        .right(px(gutter))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .id("title-filename")
                                .min_w(px(0.))
                                .max_w_full()
                                .truncate()
                                .text_size(px(13.))
                                .text_color(rgb(palette().text))
                                .when_some(path, |el, path| {
                                    el.tooltip(hint(path.display().to_string()))
                                })
                                .child(title_text),
                        ),
                )
            })
            .child(right)
    }

    fn render_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let total = viewport_size(window);
        self.last_viewport_width = total.width;
        let pixel_scale = window.scale_factor();

        if !self.borderless && self.editor.is_some() && self.displayed.is_some() {
            return self.render_editor_viewer(window, cx);
        }

        if !self.borderless
            && let Some(preview) = self.preview.as_ref()
            && self.target.as_deref() == Some(preview.path.as_path())
        {
            let image = preview.image.clone();
            let image_size = SizeF {
                width: preview.width as f32,
                height: preview.height as f32,
            };
            let original_is_small = preview.width < thumbs::THUMB_MAX_WIDTH
                && preview.height < thumbs::THUMB_MAX_HEIGHT;
            let allow_upscale = if original_is_small {
                self.fit_allow_upscale()
            } else {
                true
            };
            return div()
                .id("lumen-viewer")
                .size_full()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Right, cx.listener(Self::on_viewer_right_click))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let pixel_scale = window.scale_factor();
                            let viewport = SizeF {
                                width: f32::from(bounds.size.width),
                                height: f32::from(bounds.size.height),
                            };
                            let scale =
                                view::fit_scale(viewport, image_size, pixel_scale, allow_upscale);
                            let width = image_size.width * scale / pixel_scale;
                            let height = image_size.height * scale / pixel_scale;
                            let origin_x = f32::from(bounds.origin.x)
                                + f32::from(bounds.size.width) / 2.0
                                - width / 2.0;
                            let origin_y = f32::from(bounds.origin.y)
                                + f32::from(bounds.size.height) / 2.0
                                - height / 2.0;
                            let image_bounds = Bounds {
                                origin: point(px(origin_x), px(origin_y)),
                                size: size(px(width), px(height)),
                            };
                            let _ = window.paint_image(
                                bounds,
                                image_bounds,
                                Corners::default(),
                                image,
                                0,
                                false,
                            );
                        },
                    )
                    .size_full(),
                )
                .into_any_element();
        }

        if let Some(displayed) = &self.displayed {
            let allow_upscale = self.fit_allow_upscale();
            let image_size = SizeF {
                width: displayed.width as f32,
                height: displayed.height as f32,
            };
            let state = self.view_state();
            let viewer = self.viewer_size(window);
            let resolved = view::resolve(state, viewer, image_size, pixel_scale, allow_upscale);
            let logical_width = image_size.width * resolved.scale / pixel_scale;
            let logical_height = image_size.height * resolved.scale / pixel_scale;
            let pannable =
                logical_width > viewer.width + 0.5 || logical_height > viewer.height + 0.5;
            let cursor = if self.borderless {
                if self.sticker_drag.is_some() {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                }
            } else if self.drag.is_some() {
                CursorStyle::ClosedHand
            } else if pannable {
                CursorStyle::OpenHand
            } else {
                CursorStyle::Arrow
            };
            let full_image = displayed.image.clone();
            let frame_count = full_image.frame_count();
            let mut tiled = false;
            let mut tile_coords = Vec::new();
            let interaction_quality = self.settings.interaction_quality;
            let fast_interaction = !self.borderless
                && (self.drag.is_some()
                    || self
                        .interaction_until
                        .is_some_and(|until| Instant::now() < until));
            let (mut render_image, mut frame_index) = if frame_count > 1 {
                (full_image.clone(), self.anim_frame % frame_count)
            } else if let Some(preview) = &displayed.preview {
                let preview_size = preview.size(0);
                let use_preview = view::preview_sufficient(
                    displayed.width as f32 * resolved.scale,
                    displayed.height as f32 * resolved.scale,
                    preview_size.width.0.max(0) as u32,
                    preview_size.height.0.max(0) as u32,
                ) || match interaction_quality {
                    InteractionQuality::High => false,
                    InteractionQuality::Auto => fast_interaction,
                    InteractionQuality::Smooth => !self.borderless,
                };
                if use_preview {
                    (preview.clone(), 0)
                } else {
                    let scale = resolved.scale.max(f32::EPSILON);
                    let visible_source_width = (viewer.width * pixel_scale / scale)
                        .min(displayed.width as f32)
                        .max(1.0);
                    let visible_source_height = (viewer.height * pixel_scale / scale)
                        .min(displayed.height as f32)
                        .max(1.0);
                    let tiles_x = (visible_source_width / TILE_SIZE as f32).ceil() as u32;
                    let tiles_y = (visible_source_height / TILE_SIZE as f32).ceil() as u32;
                    tiled =
                        !self.borderless && tiles_x.saturating_mul(tiles_y) <= MAX_TILED_VISIBLE;
                    if tiled {
                        tile_coords = visible_tile_coords(
                            viewer,
                            state,
                            image_size,
                            pixel_scale,
                            allow_upscale,
                            displayed.width,
                            displayed.height,
                        );
                        tiled = !tile_coords.is_empty();
                    }
                    (full_image.clone(), 0)
                }
            } else {
                (full_image.clone(), 0)
            };
            if tiled {
                let tile_cache = self.tile_cache.clone();
                let image_id = full_image.id.0;
                if !tiles_ready(&tile_cache, image_id, &tile_coords) {
                    schedule_tiles(
                        &tile_cache,
                        full_image.clone(),
                        displayed.width,
                        displayed.height,
                        &tile_coords,
                        cx,
                    );
                    if let Some(preview) = displayed.preview.clone() {
                        render_image = preview;
                        frame_index = 0;
                    }
                    tiled = false;
                }
            }
            let canvas_element = if tiled {
                let source_width = displayed.width;
                let source_height = displayed.height;
                let tile_cache = self.tile_cache.clone();
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let pixel_scale = window.scale_factor();
                        let viewport = SizeF {
                            width: f32::from(bounds.size.width),
                            height: f32::from(bounds.size.height),
                        };
                        let resolved =
                            view::resolve(state, viewport, image_size, pixel_scale, allow_upscale);
                        let width = image_size.width * resolved.scale / pixel_scale;
                        let height = image_size.height * resolved.scale / pixel_scale;
                        if width <= 0.0 || height <= 0.0 {
                            return;
                        }
                        let left = f32::from(bounds.origin.x)
                            + f32::from(bounds.size.width) / 2.0
                            + resolved.pan.x
                            - width / 2.0;
                        let top = f32::from(bounds.origin.y)
                            + f32::from(bounds.size.height) / 2.0
                            + resolved.pan.y
                            - height / 2.0;
                        let right = left + width;
                        let bottom = top + height;
                        let canvas_left = f32::from(bounds.origin.x);
                        let canvas_top = f32::from(bounds.origin.y);
                        let canvas_right = canvas_left + f32::from(bounds.size.width);
                        let canvas_bottom = canvas_top + f32::from(bounds.size.height);
                        let visible_left = left.max(canvas_left);
                        let visible_top = top.max(canvas_top);
                        let visible_right = right.min(canvas_right);
                        let visible_bottom = bottom.min(canvas_bottom);
                        if visible_right <= visible_left || visible_bottom <= visible_top {
                            return;
                        }
                        let image_width = source_width as f32;
                        let image_height = source_height as f32;
                        let src_x0 = (((visible_left - left) / width) * image_width)
                            .floor()
                            .clamp(0.0, image_width) as u32;
                        let src_x1 = (((visible_right - left) / width) * image_width)
                            .ceil()
                            .clamp(0.0, image_width) as u32;
                        let src_y0 = (((visible_top - top) / height) * image_height)
                            .floor()
                            .clamp(0.0, image_height) as u32;
                        let src_y1 = (((visible_bottom - top) / height) * image_height)
                            .ceil()
                            .clamp(0.0, image_height) as u32;
                        if src_x1 <= src_x0 || src_y1 <= src_y0 {
                            return;
                        }
                        let tile_x0 = src_x0 / TILE_SIZE;
                        let tile_x1 = (src_x1 - 1) / TILE_SIZE;
                        let tile_y0 = src_y0 / TILE_SIZE;
                        let tile_y1 = (src_y1 - 1) / TILE_SIZE;
                        for tile_y in tile_y0..=tile_y1 {
                            for tile_x in tile_x0..=tile_x1 {
                                let Some(tile) =
                                    lookup_tile(&tile_cache, full_image.id.0, tile_x, tile_y)
                                else {
                                    continue;
                                };
                                let tile_px_x = tile_x * TILE_SIZE;
                                let tile_px_y = tile_y * TILE_SIZE;
                                let tile_width = (source_width - tile_px_x).min(TILE_SIZE);
                                let tile_height = (source_height - tile_px_y).min(TILE_SIZE);
                                let tile_left = left + (tile_px_x as f32 / image_width) * width;
                                let tile_right =
                                    left + ((tile_px_x + tile_width) as f32 / image_width) * width;
                                let tile_top = top + (tile_px_y as f32 / image_height) * height;
                                let tile_bottom = top
                                    + ((tile_px_y + tile_height) as f32 / image_height) * height;
                                let tile_bounds = Bounds {
                                    origin: point(px(tile_left), px(tile_top)),
                                    size: size(
                                        px(tile_right - tile_left),
                                        px(tile_bottom - tile_top),
                                    ),
                                };
                                let _ = window.paint_image(
                                    tile_bounds,
                                    tile_bounds,
                                    Corners::default(),
                                    tile,
                                    0,
                                    false,
                                );
                            }
                        }
                    },
                )
                .size_full()
                .into_any_element()
            } else {
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let pixel_scale = window.scale_factor();
                        let viewport = SizeF {
                            width: f32::from(bounds.size.width),
                            height: f32::from(bounds.size.height),
                        };
                        let resolved =
                            view::resolve(state, viewport, image_size, pixel_scale, allow_upscale);
                        let width = image_size.width * resolved.scale / pixel_scale;
                        let height = image_size.height * resolved.scale / pixel_scale;
                        let origin_x = f32::from(bounds.origin.x)
                            + f32::from(bounds.size.width) / 2.0
                            + resolved.pan.x
                            - width / 2.0;
                        let origin_y = f32::from(bounds.origin.y)
                            + f32::from(bounds.size.height) / 2.0
                            + resolved.pan.y
                            - height / 2.0;
                        let image_bounds = Bounds {
                            origin: point(px(origin_x), px(origin_y)),
                            size: size(px(width), px(height)),
                        };
                        let _ = window.paint_image(
                            bounds,
                            image_bounds,
                            Corners::default(),
                            render_image,
                            frame_index,
                            false,
                        );
                    },
                )
                .size_full()
                .into_any_element()
            };
            div()
                .id("lumen-viewer")
                .size_full()
                .overflow_hidden()
                .cursor(cursor)
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::on_viewer_right_click))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_scroll(cx.listener(Self::on_scroll))
                .on_pinch(cx.listener(Self::on_pinch))
                .child(canvas_element)
                .into_any_element()
        } else {
            let content: AnyElement = if let Some(notice) = &self.notice {
                empty_state(
                    notice.message.clone(),
                    Some("把图片或 SVG 拖到这里 · 或按 Ctrl+O 打开文件"),
                    None,
                    if notice.error {
                        palette().danger
                    } else {
                        palette().text
                    },
                )
                .into_any_element()
            } else if let Some(target) = &self.target {
                empty_state(
                    format!("正在打开 {}", display_name(target)),
                    None,
                    None,
                    palette().text,
                )
                .into_any_element()
            } else {
                empty_state(
                    "拖入图片或文件夹".into(),
                    Some("或按 Ctrl+O 打开文件、Ctrl+Shift+O 打开文件夹"),
                    None,
                    palette().text,
                )
                .into_any_element()
            };
            div().size_full().child(content).into_any_element()
        }
    }

    fn render_bottom_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let viewer = self.viewer_size(window);
        let pixel_scale = window.scale_factor();
        let editing = self.editor.is_some();
        let dims = self
            .editor
            .as_ref()
            .map(|editor| editor.dimensions())
            .or_else(|| {
                self.displayed
                    .as_ref()
                    .map(|displayed| (displayed.width, displayed.height))
            });
        let scale = self
            .displayed
            .as_ref()
            .map(|displayed| {
                let (width, height) = dims.unwrap_or((displayed.width, displayed.height));
                view::effective_scale(
                    self.view_state(),
                    viewer,
                    SizeF {
                        width: width as f32,
                        height: height as f32,
                    },
                    pixel_scale,
                    self.fit_allow_upscale(),
                )
            })
            .unwrap_or(1.0);
        let percent = format!("{}%", (scale * 100.0).round() as i32);
        let mut left = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .text_size(px(12.))
            .text_color(rgb(palette().text_secondary));
        if let Some(displayed) = &self.displayed {
            left = left
                .child(
                    svg()
                        .path(ICON_IMAGE)
                        .size(px(14.))
                        .text_color(rgb(palette().text_muted)),
                )
                .child(div().flex_none().child(displayed.format_label.clone()));
            if let Some((width, height)) = dims {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format!("{} × {}", width, height)),
                );
            }
            if self.editor.as_ref().is_some_and(editor::Editor::is_dirty) {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().accent))
                        .child("已编辑（未保存）"),
                );
            } else {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format_bytes(displayed.file_size)),
                );
            }
            if !editing && let Some((source_width, source_height)) = displayed.downsampled_from {
                left = left.child(
                    div()
                        .flex_none()
                        .text_color(rgb(palette().text_muted))
                        .child(format!("已降采样 {source_width}×{source_height}")),
                );
            }
        }

        let center: AnyElement = if let Some(editor) = self.editor.as_ref() {
            let (text, color) = match editor.error_text() {
                Some(error) => (error.to_string(), palette().danger),
                None => (editor.hint().to_string(), palette().text_secondary),
            };
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .px(px(140.))
                .child(
                    div()
                        .max_w(px(560.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(rgb(color))
                        .child(text),
                )
                .into_any_element()
        } else if self.entries.is_empty() {
            div().into_any_element()
        } else {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette().text_muted))
                        .child(format!("{} / {}", self.index + 1, self.entries.len())),
                )
                .into_any_element()
        };

        let right = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id("bb-zoom-menu")
                    .w(px(72.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .occlude()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_secondary))
                    .hover(|style| style.bg(rgb(palette().surface_hover)))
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
                            .text_color(rgb(palette().text_muted)),
                    ),
            )
            .child(
                div()
                    .id("bb-fit")
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .occlude()
                    .text_size(px(12.))
                    .text_color(rgb(if matches!(self.zoom, ZoomMode::Fit) {
                        palette().accent
                    } else {
                        palette().text_secondary
                    }))
                    .hover(|style| style.bg(rgb(palette().surface_hover)))
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.fit_view(window, cx)),
                    )
                    .child("适应"),
            )
            .child(self.render_zoom_slider(scale, cx))
            .child(icon_button(
                "bb-fullscreen",
                ICON_FULLSCREEN,
                cx.listener(|this, _: &ClickEvent, window, _cx| {
                    if !this.borderless && !this.borderless_pending && !this.modal_open() {
                        window.toggle_fullscreen();
                    }
                }),
            ));

        div()
            .id("lumen-bottombar")
            .relative()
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
            .pl(px(14.))
            .pr(px(8.))
            .child(left)
            .child(center)
            .child(right)
    }

    fn render_zoom_slider(&mut self, scale: f32, cx: &mut Context<Self>) -> Stateful<Div> {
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
        .w(px(SLIDER_WIDTH))
        .h(px(SLIDER_HEIGHT))
    }

    fn render_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let backdrop = div()
            .id("lumen-menu-backdrop")
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| this.close_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| this.close_menu(cx)),
            );
        let menu = div()
            .id("lumen-menu")
            .absolute()
            .top(px(TITLEBAR_HEIGHT + 4.))
            .left(px(8.))
            .w(px(228.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .child(menu_item(
                "menu-open-file",
                ICON_FILE,
                "打开文件",
                "Ctrl+O",
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.close_menu(cx);
                    this.pick_file(cx);
                }),
            ))
            .child(menu_item(
                "menu-open-folder",
                ICON_FOLDER,
                "打开文件夹",
                "Ctrl+Shift+O",
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.close_menu(cx);
                    this.pick_folder(cx);
                }),
            ))
            .child(horizontal_divider())
            .child(menu_item(
                "menu-settings",
                ICON_GEAR,
                "设置",
                "Ctrl+,",
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_menu(cx);
                    this.open_settings(window, cx);
                }),
            ))
            .child(horizontal_divider())
            .child(menu_item(
                "menu-quit",
                ICON_CLOSE,
                "退出",
                "",
                cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.close_menu(cx);
                    cx.quit();
                }),
            ));
        div()
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .child(backdrop)
            .child(menu)
            .into_any_element()
    }

    fn render_zoom_menu(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let items: [(&'static str, Option<f32>); 5] = [
            ("适应窗口", None),
            ("50%", Some(0.5)),
            ("100%", Some(1.0)),
            ("200%", Some(2.0)),
            ("400%", Some(4.0)),
        ];
        let bottom = BOTTOM_BAR_HEIGHT
            + 6.0
            + if self.filmstrip_visible && self.entries.len() > 1 {
                FILMSTRIP_HEIGHT
            } else {
                0.0
            };
        let mut menu = div()
            .id("zoom-menu")
            .absolute()
            .bottom(px(bottom))
            .right(px(ZOOM_MENU_RIGHT))
            .w(px(160.))
            .py(px(4.))
            .flex()
            .flex_col()
            .rounded(px(6.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_lg()
            .occlude();
        if let Some(Popover::Zoom { input, input_error }) = self.popover.as_ref() {
            let input = input.clone();
            let invalid = *input_error;
            menu = menu
                .child(
                    div()
                        .mx(px(6.))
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
            menu = menu.child(
                div()
                    .id(("zoom-item", index))
                    .h(px(30.))
                    .mx(px(4.))
                    .px(px(10.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .occlude()
                    .text_size(px(12.5))
                    .text_color(rgb(palette().text))
                    .hover(|style| style.bg(rgb(palette().surface_hover)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.close_zoom_menu(window, cx);
                        match target {
                            None => this.fit_view(window, cx),
                            Some(scale) => this.animate_zoom_to(ZoomMode::Fixed(scale), window, cx),
                        }
                    }))
                    .child(label),
            );
        }
        menu
    }

    fn render_context_menu(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(position) = self.context_menu_position() else {
            return div().into_any_element();
        };
        let viewport = window.viewport_size();
        let backdrop = div()
            .id("context-menu-backdrop")
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| this.close_context_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(Self::on_context_backdrop_right),
            );
        let mut overlay = div()
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .child(backdrop);
        if self.editor.is_some() {
            overlay = overlay.child(editor::render_edit_menu(self, window, cx));
            return overlay.into_any_element();
        }
        let max_x = (f32::from(viewport.width) - CONTEXT_MENU_WIDTH - 4.0).max(4.0);
        let max_y = (f32::from(viewport.height) - CONTEXT_MENU_HEIGHT - 4.0).max(4.0);
        let x = f32::from(position.x).clamp(4.0, max_x);
        let y = f32::from(position.y).clamp(4.0, max_y);
        let submenu_open = self.context_edit_submenu_open();
        let edit_item = div()
            .id("ctx-edit")
            .h(px(30.))
            .mx(px(4.))
            .px(px(8.))
            .rounded(px(4.))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .occlude()
            .text_size(px(13.))
            .text_color(rgb(palette().text))
            .when(submenu_open, |element| {
                element.bg(rgb(palette().surface_active))
            })
            .hover(|style| style.bg(rgb(palette().surface_hover)))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _window, cx| {
                this.set_context_edit_submenu(true, cx);
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.set_context_edit_submenu(true, cx);
            }))
            .child(
                svg()
                    .path(ICON_CROP)
                    .size(px(14.))
                    .text_color(rgb(palette().text_muted)),
            )
            .child(div().flex_1().child("编辑"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child("Ctrl+E"),
            )
            .child(
                svg()
                    .path(ICON_CHEVRON_RIGHT)
                    .size(px(12.))
                    .text_color(rgb(palette().text_muted)),
            );
        let menu = div()
            .id("lumen-context-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(CONTEXT_MENU_WIDTH))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(palette().surface_elevated))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .child(
                menu_item(
                    "ctx-copy-image",
                    ICON_COPY,
                    "复制图片",
                    "Ctrl+C",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.copy_current_image(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-copy-path",
                    ICON_LINK,
                    "复制路径",
                    "",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.copy_current_path(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-save-as",
                    ICON_FILE,
                    "另存为…",
                    "Ctrl+Shift+S",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.open_save_dialog(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(edit_item)
            .child(horizontal_divider())
            .child(
                menu_item(
                    "ctx-reveal",
                    ICON_FOLDER,
                    "在资源管理器中显示",
                    "",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.reveal_current_in_explorer(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-wallpaper",
                    ICON_IMAGE,
                    "设为桌面壁纸",
                    "",
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.close_context_menu(cx);
                        this.set_current_wallpaper(cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-borderless",
                    ICON_MAXIMIZE,
                    "无边框模式",
                    "F10",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.toggle_borderless(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(horizontal_divider())
            .child(
                menu_item(
                    "ctx-rename",
                    ICON_PENCIL,
                    "重命名",
                    "F2",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.open_rename_dialog(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            )
            .child(
                menu_item(
                    "ctx-delete",
                    ICON_TRASH,
                    "删除到回收站",
                    "Delete",
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_context_menu(cx);
                        this.delete_current_image(window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(Self::collapse_edit_submenu)),
            );
        overlay = overlay.child(menu);
        if submenu_open {
            let sub_width = editor::TOOL_SUBMENU_WIDTH;
            let sub_height = editor::TOOL_SUBMENU_HEIGHT;
            let right_edge = x + CONTEXT_MENU_WIDTH - 2.0;
            let sub_x = if right_edge + sub_width <= f32::from(viewport.width) - 4.0 {
                right_edge
            } else {
                (x - sub_width + 2.0).max(4.0)
            };
            let row_top = y + 4.0 + 3.0 * 30.0;
            let sub_y = (row_top - 4.0).clamp(
                4.0,
                (f32::from(viewport.height) - sub_height - 4.0).max(4.0),
            );
            overlay = overlay.child(editor::render_tool_submenu(sub_x, sub_y, cx));
        }
        overlay.into_any_element()
    }
}

impl Render for LumenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = if self.settings_open {
            Some(palette().surface)
        } else if self.borderless {
            None
        } else {
            Some(canvas_color(self.settings.canvas))
        };
        let mut root = div()
            .id("lumen-root")
            .relative()
            .size_full()
            .text_color(rgb(palette().text))
            .font_family(self.settings.ui_font.clone())
            .track_focus(&self.focus_handle)
            .on_drop(cx.listener(Self::on_drop_paths))
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_toggle_fullscreen))
            .on_action(cx.listener(Self::on_toggle_borderless))
            .on_action(cx.listener(Self::on_prev_image))
            .on_action(cx.listener(Self::on_next_image))
            .on_action(cx.listener(Self::on_first_image))
            .on_action(cx.listener(Self::on_last_image))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_fit))
            .on_action(cx.listener(Self::on_zoom_actual))
            .on_action(cx.listener(Self::on_copy_image))
            .on_action(cx.listener(Self::on_save_image_as))
            .on_action(cx.listener(Self::on_delete_image))
            .on_action(cx.listener(Self::on_rename_image))
            .on_action(cx.listener(Self::on_edit_image))
            .on_action(cx.listener(Self::on_confirm_rename))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .flex()
            .flex_col();
        root = match background {
            Some(background) => root.bg(rgb(background)),
            None => root.bg(transparent_black()),
        };
        if !self.borderless {
            let titlebar = self.render_titlebar(window, cx);
            root = root.child(titlebar);
        }

        if self.settings_open {
            root = root.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(settings_page::render(self, cx)),
            );
        } else {
            let viewer = self.render_viewer(window, cx);
            let mut viewer_area = div().flex_1().min_h(px(0.)).relative().child(viewer);
            if !self.borderless
                && self.editor.is_none()
                && self.entries.len() > 1
                && self.filmstrip_visible
            {
                viewer_area = viewer_area.child(self.render_filmstrip(cx));
            }
            if !self.borderless
                && self.editor.is_none()
                && self.displayed.is_some()
                && window.is_window_hovered()
            {
                let has_multiple = self.entries.len() > 1;
                let show_prev = has_multiple
                    && self.index > 0
                    && matches!(self.borderless_hover_side, Some(BorderlessSide::Prev));
                let show_next = has_multiple
                    && self.index + 1 < self.entries.len()
                    && matches!(self.borderless_hover_side, Some(BorderlessSide::Next));
                if show_prev {
                    viewer_area = viewer_area.child(borderless_nav_button(
                        "viewer-prev",
                        ICON_CHEVRON_LEFT,
                        -1,
                        true,
                        cx,
                    ));
                }
                if show_next {
                    viewer_area = viewer_area.child(borderless_nav_button(
                        "viewer-next",
                        ICON_CHEVRON_RIGHT,
                        1,
                        false,
                        cx,
                    ));
                }
            }
            root = root.child(viewer_area);
            if self.editor.is_some() {
                root = root.child(editor::render_toolbar(self, cx));
                root = root.child(editor::render_text_overlay(self, cx));
            }
            if self.borderless {
                if self.displayed.is_some()
                    && window.is_window_hovered()
                    && self.borderless_hover_top
                {
                    let name = self
                        .target
                        .as_ref()
                        .or_else(|| self.displayed.as_ref().map(|displayed| &displayed.path))
                        .map(|path| display_name(path))
                        .unwrap_or_else(|| "Lumen".into());
                    let zoom_text = self.displayed.as_ref().map(|displayed| {
                        let viewer = self.viewer_size(window);
                        let scale = view::effective_scale(
                            self.view_state(),
                            viewer,
                            SizeF {
                                width: displayed.width as f32,
                                height: displayed.height as f32,
                            },
                            window.scale_factor(),
                            self.fit_allow_upscale(),
                        );
                        format!("{}%", (scale * 100.0).round() as i32)
                    });
                    let mut label = div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(1.))
                        .min_w(px(0.))
                        .max_w(px(444.))
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(4.))
                        .bg(rgb(0x101010).opacity(0.72))
                        .border_1()
                        .border_color(rgb(0xFFFFFF).opacity(0.1))
                        .child(
                            div()
                                .max_w(px(420.))
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(palette().text))
                                .child(name),
                        );
                    if let Some(zoom_text) = zoom_text {
                        label = label.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(palette().text))
                                .child(zoom_text),
                        );
                    }
                    let control_bg = rgb(0x000000).opacity(0.45);
                    let control_hover = rgb(0x000000).opacity(0.7);
                    root = root.child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .left_0()
                            .right_0()
                            .pl(px(92.))
                            .pr(px(112.))
                            .flex()
                            .justify_center()
                            .child(label),
                    );
                    root = root.child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .right(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("borderless-pin")
                                    .size(px(30.))
                                    .rounded(px(4.))
                                    .bg(control_bg)
                                    .hover(|style| style.bg(control_hover))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .occlude()
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.toggle_borderless_pin(window, cx);
                                    }))
                                    .child(svg().path(ICON_PIN).size(px(14.)).text_color(rgb(
                                        if self.borderless_pinned {
                                            palette().accent
                                        } else {
                                            palette().text_secondary
                                        },
                                    ))),
                            )
                            .child(
                                div()
                                    .id("borderless-minimize")
                                    .size(px(30.))
                                    .rounded(px(4.))
                                    .bg(control_bg)
                                    .hover(|style| style.bg(control_hover))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .occlude()
                                    .on_click(cx.listener(|_, _: &ClickEvent, window, _cx| {
                                        window.minimize_window();
                                    }))
                                    .child(
                                        svg()
                                            .path(ICON_MINIMIZE)
                                            .size(px(14.))
                                            .text_color(rgb(palette().text)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("borderless-exit")
                                    .size(px(30.))
                                    .rounded(px(4.))
                                    .bg(control_bg)
                                    .hover(|style| style.bg(control_hover))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .occlude()
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        if this.settings.borderless_mode {
                                            close_window(window);
                                        } else {
                                            this.exit_borderless_by_user(window, cx);
                                        }
                                    }))
                                    .child(
                                        svg()
                                            .path(ICON_CLOSE)
                                            .size(px(14.))
                                            .text_color(rgb(palette().text)),
                                    ),
                            ),
                    );
                }
                if self.displayed.is_some() && window.is_window_hovered() {
                    let has_multiple = self.entries.len() > 1;
                    let show_prev = has_multiple
                        && self.index > 0
                        && matches!(self.borderless_hover_side, Some(BorderlessSide::Prev));
                    let show_next = has_multiple
                        && self.index + 1 < self.entries.len()
                        && matches!(self.borderless_hover_side, Some(BorderlessSide::Next));
                    if show_prev {
                        root = root.child(borderless_nav_button(
                            "borderless-prev",
                            ICON_CHEVRON_LEFT,
                            -1,
                            true,
                            cx,
                        ));
                    }
                    if show_next {
                        root = root.child(borderless_nav_button(
                            "borderless-next",
                            ICON_CHEVRON_RIGHT,
                            1,
                            false,
                            cx,
                        ));
                    }
                }
            } else {
                let bottom_bar = self.render_bottom_bar(window, cx);
                root = root.child(bottom_bar);
                if self.is_menu_open() && self.editor.is_none() {
                    root = root.child(self.render_menu(cx));
                }
                if self.is_zoom_menu_open() && self.displayed.is_some() {
                    root = root.child(self.render_zoom_menu(cx));
                }
                if self.context_menu_position().is_some() {
                    root = root.child(self.render_context_menu(window, cx));
                }
                if let Some(text) = &self.zoom_osd {
                    let bottom = BOTTOM_BAR_HEIGHT
                        + 14.0
                        + if self.filmstrip_visible && self.entries.len() > 1 {
                            FILMSTRIP_HEIGHT
                        } else {
                            0.0
                        };
                    root = root.child(render_zoom_osd(text, bottom));
                }
            }
        }

        if self.rename_dialog.is_some() {
            root = root.child(dialogs::render(self, cx));
        }
        if self.save_dialog.is_some() {
            root = root.child(save_dialog::render(self, cx));
        }
        if self.update_dialog.is_some() {
            root = root.child(update::render(self, cx));
        }
        if self.editor.as_ref().is_some_and(|editor| editor.dragging()) {
            root = root.child(editor::render_drag_layer(cx));
        }

        if let Some(notice) = &self.notice {
            let bottom = if self.settings_open || self.borderless {
                24.0
            } else {
                BOTTOM_BAR_HEIGHT
                    + 16.0
                    + if self.filmstrip_visible && self.entries.len() > 1 {
                        FILMSTRIP_HEIGHT
                    } else {
                        0.0
                    }
            };
            root = root.child(render_toast(notice, bottom, cx));
        }
        root
    }
}
