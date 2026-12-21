use anyhow::{Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Converts a drag in image coordinates into a clamped, non-empty pixel rect.
pub fn normalize_rect(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    width: u32,
    height: u32,
) -> Option<EditRect> {
    if width == 0 || height == 0 || ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let left = x0.min(x1).clamp(0.0, width as f32).floor() as u32;
    let top = y0.min(y1).clamp(0.0, height as f32).floor() as u32;
    let right = x0.max(x1).clamp(0.0, width as f32).ceil() as u32;
    let bottom = y0.max(y1).clamp(0.0, height as f32).ceil() as u32;
    let right = right.min(width);
    let bottom = bottom.min(height);
    if right <= left || bottom <= top {
        return None;
    }
    Some(EditRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

fn check(width: u32, height: u32, bgra: &[u8]) -> Result<()> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || bgra.len() != expected {
        bail!("像素缓冲区尺寸不符");
    }
    Ok(())
}

pub fn rotate_90_cw(width: u32, height: u32, bgra: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    check(width, height, bgra)?;
    let new_width = height;
    let new_height = width;
    let mut out = vec![0u8; bgra.len()];
    for y in 0..height {
        for x in 0..width {
            let src = ((y * width + x) * 4) as usize;
            let dst_x = height - 1 - y;
            let dst_y = x;
            let dst = ((dst_y * new_width + dst_x) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&bgra[src..src + 4]);
        }
    }
    Ok((new_width, new_height, out))
}

pub fn rotate_90_ccw(width: u32, height: u32, bgra: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    check(width, height, bgra)?;
    let new_width = height;
    let new_height = width;
    let mut out = vec![0u8; bgra.len()];
    for y in 0..height {
        for x in 0..width {
            let src = ((y * width + x) * 4) as usize;
            let dst_x = y;
            let dst_y = width - 1 - x;
            let dst = ((dst_y * new_width + dst_x) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&bgra[src..src + 4]);
        }
    }
    Ok((new_width, new_height, out))
}

pub fn rotate_180(width: u32, height: u32, bgra: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    check(width, height, bgra)?;
    let mut out = vec![0u8; bgra.len()];
    let count = (width * height) as usize;
    for index in 0..count {
        let src = index * 4;
        let dst = (count - 1 - index) * 4;
        out[dst..dst + 4].copy_from_slice(&bgra[src..src + 4]);
    }
    Ok((width, height, out))
}

pub fn flip_horizontal(width: u32, height: u32, bgra: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    check(width, height, bgra)?;
    let mut out = vec![0u8; bgra.len()];
    for y in 0..height {
        for x in 0..width {
            let src = ((y * width + x) * 4) as usize;
            let dst = ((y * width + (width - 1 - x)) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&bgra[src..src + 4]);
        }
    }
    Ok((width, height, out))
}

pub fn flip_vertical(width: u32, height: u32, bgra: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    check(width, height, bgra)?;
    let row = width as usize * 4;
    let mut out = vec![0u8; bgra.len()];
    for y in 0..height as usize {
        let src = y * row;
        let dst = (height as usize - 1 - y) * row;
        out[dst..dst + row].copy_from_slice(&bgra[src..src + row]);
    }
    Ok((width, height, out))
}

pub fn crop(width: u32, height: u32, bgra: &[u8], rect: EditRect) -> Result<(u32, u32, Vec<u8>)> {
    check(width, height, bgra)?;
    if rect.width == 0
        || rect.height == 0
        || rect.x.saturating_add(rect.width) > width
        || rect.y.saturating_add(rect.height) > height
    {
        bail!("裁剪区域超出图片范围");
    }
    let mut out = Vec::with_capacity(rect.width as usize * rect.height as usize * 4);
    let row_bytes = rect.width as usize * 4;
    for y in rect.y..rect.y + rect.height {
        let start = ((y * width + rect.x) * 4) as usize;
        out.extend_from_slice(&bgra[start..start + row_bytes]);
    }
    Ok((rect.width, rect.height, out))
}

pub fn mosaic(buf: &mut [u8], width: u32, height: u32, rect: EditRect, block: u32) {
    if width == 0 || height == 0 || rect.width == 0 || rect.height == 0 {
        return;
    }
    let block = block.max(1);
    let x0 = rect.x.min(width);
    let y0 = rect.y.min(height);
    let x1 = rect.x.saturating_add(rect.width).min(width);
    let y1 = rect.y.saturating_add(rect.height).min(height);
    let mut by = y0;
    while by < y1 {
        let by_end = (by + block).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let bx_end = (bx + block).min(x1);
            let count = (bx_end - bx) * (by_end - by);
            let (mut sb, mut sg, mut sr, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for y in by..by_end {
                for x in bx..bx_end {
                    let index = ((y * width + x) * 4) as usize;
                    sb += buf[index] as u32;
                    sg += buf[index + 1] as u32;
                    sr += buf[index + 2] as u32;
                    sa += buf[index + 3] as u32;
                }
            }
            let half = count / 2;
            let b = ((sb + half) / count) as u8;
            let g = ((sg + half) / count) as u8;
            let r = ((sr + half) / count) as u8;
            let a = ((sa + half) / count) as u8;
            for y in by..by_end {
                for x in bx..bx_end {
                    let index = ((y * width + x) * 4) as usize;
                    buf[index..index + 4].copy_from_slice(&[b, g, r, a]);
                }
            }
            bx = bx_end;
        }
        by = by_end;
    }
}

fn set_pixel(buf: &mut [u8], width: u32, height: u32, x: i32, y: i32, color: [u8; 3]) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    let index = ((y as u32 * width + x as u32) * 4) as usize;
    buf[index] = color[2];
    buf[index + 1] = color[1];
    buf[index + 2] = color[0];
    buf[index + 3] = 255;
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    buf: &mut [u8],
    width: u32,
    height: u32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: [u8; 3],
) {
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    let x1 = x1.min(width as i32);
    let y1 = y1.min(height as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            set_pixel(buf, width, height, x, y, color);
        }
    }
}

fn set_span(buf: &mut [u8], width: u32, height: u32, y: i32, x0: i32, x1: i32, color: [u8; 3]) {
    if y < 0 || y >= height as i32 || x1 < x0 {
        return;
    }
    let x0 = x0.max(0);
    let x1 = x1.min(width as i32 - 1);
    if x1 < x0 {
        return;
    }
    let start = ((y as u32 * width + x0 as u32) * 4) as usize;
    let count = (x1 - x0 + 1) as usize;
    let pixel = [color[2], color[1], color[0], 255];
    for chunk in buf[start..start + count * 4].as_chunks_mut::<4>().0 {
        chunk.copy_from_slice(&pixel);
    }
}

fn stamp_circle(
    buf: &mut [u8],
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    color: [u8; 3],
) {
    if radius <= 0.5 {
        set_pixel(
            buf,
            width,
            height,
            cx.round() as i32,
            cy.round() as i32,
            color,
        );
        return;
    }
    let y0 = (cy - radius).floor() as i32;
    let y1 = (cy + radius).ceil() as i32;
    let limit = radius * radius;
    let inside = |x: i32, y: i32| {
        let dx = x as f32 - cx;
        let dy = y as f32 - cy;
        dx * dx + dy * dy <= limit
    };
    for y in y0..=y1 {
        let dy = y as f32 - cy;
        if dy * dy > limit {
            continue;
        }
        let half = (limit - dy * dy).max(0.0).sqrt();
        let mut left = (cx - half).floor() as i32;
        let mut right = (cx + half).ceil() as i32;
        while left <= right && !inside(left, y) {
            left += 1;
        }
        while right >= left && !inside(right, y) {
            right -= 1;
        }
        if left <= right {
            set_span(buf, width, height, y, left, right, color);
        }
    }
}

pub fn draw_thick_line(
    buf: &mut [u8],
    width: u32,
    height: u32,
    from: (f32, f32),
    to: (f32, f32),
    thickness: u32,
    color: [u8; 3],
) {
    if width == 0 || height == 0 {
        return;
    }
    let thickness = thickness.max(1) as f32;
    let radius = thickness / 2.0;
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let length = dx.hypot(dy);
    let steps = length.ceil().max(1.0) as usize;
    if radius <= 0.5 {
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            set_pixel(
                buf,
                width,
                height,
                (from.0 + dx * t).round() as i32,
                (from.1 + dy * t).round() as i32,
                color,
            );
        }
        return;
    }
    let length_sq = dx * dx + dy * dy;
    if length_sq <= f32::EPSILON {
        stamp_circle(buf, width, height, from.0, from.1, radius, color);
        return;
    }
    let x0 = ((from.0.min(to.0) - radius).floor() as i32).max(0);
    let x1 = ((from.0.max(to.0) + radius).ceil() as i32).min(width as i32 - 1);
    let y0 = ((from.1.min(to.1) - radius).floor() as i32).max(0);
    let y1 = ((from.1.max(to.1) + radius).ceil() as i32).min(height as i32 - 1);
    if x1 < x0 || y1 < y0 {
        return;
    }
    let limit = radius * radius;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let rel_x = x as f32 - from.0;
            let rel_y = y as f32 - from.1;
            let t = ((rel_x * dx + rel_y * dy) / length_sq).clamp(0.0, 1.0);
            let base = (t * steps as f32).round() as isize;
            let start = (base - 1).max(0) as usize;
            let end = (base + 1).min(steps as isize) as usize;
            let mut hit = false;
            for step in start..=end {
                let sample_t = step as f32 / steps as f32;
                let sx = x as f32 - (from.0 + dx * sample_t);
                let sy = y as f32 - (from.1 + dy * sample_t);
                if sx * sx + sy * sy <= limit {
                    hit = true;
                    break;
                }
            }
            if hit {
                let index = ((y as u32 * width + x as u32) * 4) as usize;
                buf[index] = color[2];
                buf[index + 1] = color[1];
                buf[index + 2] = color[0];
                buf[index + 3] = 255;
            }
        }
    }
}

pub fn draw_rect_outline(
    buf: &mut [u8],
    width: u32,
    height: u32,
    rect: EditRect,
    thickness: u32,
    color: [u8; 3],
) {
    let t = thickness.max(1) as i32;
    let x0 = rect.x as i32;
    let y0 = rect.y as i32;
    let x1 = rect.x.saturating_add(rect.width) as i32;
    let y1 = rect.y.saturating_add(rect.height) as i32;
    fill_rect(buf, width, height, x0, y0, x1, y0 + t, color);
    fill_rect(buf, width, height, x0, y1 - t, x1, y1, color);
    fill_rect(buf, width, height, x0, y0 + t, x0 + t, y1 - t, color);
    fill_rect(buf, width, height, x1 - t, y0 + t, x1, y1 - t, color);
}

pub fn draw_ellipse_outline(
    buf: &mut [u8],
    width: u32,
    height: u32,
    rect: EditRect,
    thickness: u32,
    color: [u8; 3],
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let radius = thickness.max(1) as f32 / 2.0;
    let cx = rect.x as f32 + (rect.width as f32 - 1.0) / 2.0;
    let cy = rect.y as f32 + (rect.height as f32 - 1.0) / 2.0;
    let rx = (rect.width as f32 - 1.0) / 2.0;
    let ry = (rect.height as f32 - 1.0) / 2.0;
    let steps = ((rx.max(ry) * 8.0).ceil() as usize).clamp(64, 8192);
    for step in 0..steps {
        let angle = std::f32::consts::TAU * step as f32 / steps as f32;
        stamp_circle(
            buf,
            width,
            height,
            cx + rx * angle.cos(),
            cy + ry * angle.sin(),
            radius,
            color,
        );
    }
}

pub fn draw_arrow(
    buf: &mut [u8],
    width: u32,
    height: u32,
    from: (f32, f32),
    to: (f32, f32),
    thickness: u32,
    color: [u8; 3],
) {
    draw_thick_line(buf, width, height, from, to, thickness, color);
    let thickness = thickness.max(1);
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let length = dx.hypot(dy);
    if length < 1.0 {
        return;
    }
    let ux = dx / length;
    let uy = dy / length;
    let head = (thickness as f32 * 4.0).max(14.0).min(length * 0.6);
    let spread = 0.5f32;
    for sign in [-1.0f32, 1.0f32] {
        let sin = (spread * sign).sin();
        let cos = spread.cos();
        let rx = -(ux * cos - uy * sin);
        let ry = -(ux * sin + uy * cos);
        let end = (to.0 + rx * head, to.1 + ry * head);
        draw_thick_line(buf, width, height, to, end, thickness, color);
    }
}

/// Alpha-blends a straight-alpha RGBA patch into the BGRA destination at (x, y).
#[allow(clippy::too_many_arguments)]
pub fn composite_rgba(
    buf: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    patch_width: u32,
    patch_height: u32,
    patch: &[u8],
) -> Result<()> {
    let expected = patch_width as usize * patch_height as usize * 4;
    if patch.len() != expected {
        bail!("文字像素缓冲区尺寸不符");
    }
    for py in 0..patch_height as i32 {
        for px in 0..patch_width as i32 {
            let tx = x + px;
            let ty = y + py;
            if tx < 0 || ty < 0 || tx >= width as i32 || ty >= height as i32 {
                continue;
            }
            let src = ((py as u32 * patch_width + px as u32) * 4) as usize;
            let alpha = patch[src + 3] as u32;
            if alpha == 0 {
                continue;
            }
            let dst = ((ty as u32 * width + tx as u32) * 4) as usize;
            if alpha == 255 {
                buf[dst] = patch[src + 2];
                buf[dst + 1] = patch[src + 1];
                buf[dst + 2] = patch[src];
                buf[dst + 3] = 255;
                continue;
            }
            let inverse = 255 - alpha;
            let dst_alpha = buf[dst + 3] as u32;
            let dst_weight = (dst_alpha * inverse + 127) / 255;
            let out_alpha = (alpha + dst_weight).min(255);
            if out_alpha == 0 {
                buf[dst..dst + 4].fill(0);
                continue;
            }
            for (channel, source) in [
                (0usize, patch[src + 2]),
                (1, patch[src + 1]),
                (2, patch[src]),
            ] {
                let blended = (source as u32 * alpha
                    + buf[dst + channel] as u32 * dst_weight
                    + out_alpha / 2)
                    / out_alpha;
                buf[dst + channel] = blended.min(255) as u8;
            }
            buf[dst + 3] = out_alpha as u8;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * width + x) * 4) as usize;
        [buf[index], buf[index + 1], buf[index + 2], buf[index + 3]]
    }

    fn sample_3x2() -> Vec<u8> {
        // BGRA pixels laid out row-major: (1,2) (3,4) (5,6) / (7,8) (9,10) (11,12)
        let mut buf = Vec::new();
        for value in 0..6u8 {
            buf.extend_from_slice(&[value * 2 + 1, value * 2 + 2, 200, 255]);
        }
        buf
    }

    #[test]
    fn rotations_move_pixels_consistently() {
        let buf = sample_3x2();
        let (w, h, cw) = rotate_90_cw(3, 2, &buf).unwrap();
        assert_eq!((w, h), (2, 3));
        // Source top-left goes to top-right after clockwise rotation.
        assert_eq!(pixel(&cw, w, 1, 0), pixel(&buf, 3, 0, 0));
        assert_eq!(pixel(&cw, w, 0, 0), pixel(&buf, 3, 0, 1));
        let (w2, h2, ccw) = rotate_90_ccw(3, 2, &buf).unwrap();
        assert_eq!((w2, h2), (2, 3));
        // Source top-left goes to bottom-left after counter-clockwise rotation.
        assert_eq!(pixel(&ccw, w2, 0, 2), pixel(&buf, 3, 0, 0));
        assert_eq!(pixel(&ccw, w2, 0, 0), pixel(&buf, 3, 2, 0));
        let (w3, h3, r180) = rotate_180(3, 2, &buf).unwrap();
        assert_eq!((w3, h3), (3, 2));
        assert_eq!(pixel(&r180, w3, 2, 1), pixel(&buf, 3, 0, 0));
        let (_, _, ccw_cw) = rotate_90_ccw(w, h, &cw).unwrap();
        assert_eq!(ccw_cw, buf);
    }

    #[test]
    fn flips_mirror_rows_and_columns() {
        let buf = sample_3x2();
        let (_, _, h) = flip_horizontal(3, 2, &buf).unwrap();
        assert_eq!(pixel(&h, 3, 2, 0), pixel(&buf, 3, 0, 0));
        assert_eq!(pixel(&h, 3, 0, 1), pixel(&buf, 3, 2, 1));
        let (_, _, v) = flip_vertical(3, 2, &buf).unwrap();
        assert_eq!(pixel(&v, 3, 0, 1), pixel(&buf, 3, 0, 0));
        assert_eq!(pixel(&v, 3, 2, 0), pixel(&buf, 3, 2, 1));
    }

    #[test]
    fn crop_extracts_requested_region_and_validates_bounds() {
        let buf = sample_3x2();
        let (w, h, out) = crop(
            3,
            2,
            &buf,
            EditRect {
                x: 1,
                y: 0,
                width: 2,
                height: 1,
            },
        )
        .unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(pixel(&out, w, 0, 0), pixel(&buf, 3, 1, 0));
        assert_eq!(pixel(&out, w, 1, 0), pixel(&buf, 3, 2, 0));
        assert!(
            crop(
                3,
                2,
                &buf,
                EditRect {
                    x: 2,
                    y: 0,
                    width: 2,
                    height: 1
                }
            )
            .is_err()
        );
    }

    #[test]
    fn normalize_rect_clamps_and_rejects_empty() {
        let rect = normalize_rect(-5.0, -5.0, 2.4, 3.6, 10, 10).unwrap();
        assert_eq!(
            rect,
            EditRect {
                x: 0,
                y: 0,
                width: 3,
                height: 4
            }
        );
        assert!(normalize_rect(5.0, 5.0, 5.0, 5.0, 10, 10).is_none());
        assert!(normalize_rect(0.0, 0.0, 100.0, 0.5, 0, 10).is_none());
    }

    #[test]
    fn mosaic_averages_blocks() {
        // 2x2 block with two dark and two bright pixels.
        let mut buf = vec![0u8; 2 * 2 * 4];
        for y in 0..2 {
            for x in 0..2 {
                let value = if x == 0 { 0u8 } else { 200u8 };
                let index = ((y * 2 + x) * 4) as usize;
                buf[index..index + 4].copy_from_slice(&[value, value, value, 255]);
            }
        }
        mosaic(
            &mut buf,
            2,
            2,
            EditRect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            8,
        );
        assert_eq!(pixel(&buf, 2, 0, 0), [100, 100, 100, 255]);
        assert_eq!(pixel(&buf, 2, 1, 1), [100, 100, 100, 255]);
    }

    #[test]
    fn rect_outline_draws_only_border() {
        let mut buf = vec![0u8; 6 * 6 * 4];
        draw_rect_outline(
            &mut buf,
            6,
            6,
            EditRect {
                x: 1,
                y: 1,
                width: 4,
                height: 4,
            },
            1,
            [255, 0, 0],
        );
        assert_eq!(pixel(&buf, 6, 1, 1), [0, 0, 255, 255]);
        assert_eq!(pixel(&buf, 6, 4, 4), [0, 0, 255, 255]);
        assert_eq!(pixel(&buf, 6, 2, 2), [0, 0, 0, 0]);
        assert_eq!(pixel(&buf, 6, 0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn arrow_and_ellipse_draw_visible_pixels() {
        let mut buf = vec![0u8; 20 * 20 * 4];
        draw_arrow(&mut buf, 20, 20, (2.0, 10.0), (17.0, 10.0), 2, [0, 255, 0]);
        assert_eq!(pixel(&buf, 20, 10, 10), [0, 255, 0, 255]);
        assert!(buf.chunks(4).any(|p| p == [0, 255, 0, 255]));
        let mut ellipse_buf = vec![0u8; 20 * 20 * 4];
        draw_ellipse_outline(
            &mut ellipse_buf,
            20,
            20,
            EditRect {
                x: 2,
                y: 2,
                width: 16,
                height: 16,
            },
            2,
            [0, 0, 255],
        );
        assert_eq!(pixel(&ellipse_buf, 20, 10, 10), [0, 0, 0, 0]);
        assert!(ellipse_buf.chunks(4).any(|p| p == [255, 0, 0, 255]));
    }

    fn reference_stamp_circle(
        buf: &mut [u8],
        width: u32,
        height: u32,
        cx: f32,
        cy: f32,
        radius: f32,
        color: [u8; 3],
    ) {
        if radius <= 0.5 {
            set_pixel(
                buf,
                width,
                height,
                cx.round() as i32,
                cy.round() as i32,
                color,
            );
            return;
        }
        let x0 = (cx - radius).floor() as i32;
        let x1 = (cx + radius).ceil() as i32;
        let y0 = (cy - radius).floor() as i32;
        let y1 = (cy + radius).ceil() as i32;
        let limit = radius * radius;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                if dx * dx + dy * dy <= limit {
                    set_pixel(buf, width, height, x, y, color);
                }
            }
        }
    }

    fn reference_draw_thick_line(
        buf: &mut [u8],
        width: u32,
        height: u32,
        from: (f32, f32),
        to: (f32, f32),
        thickness: u32,
        color: [u8; 3],
    ) {
        let thickness = thickness.max(1) as f32;
        let radius = thickness / 2.0;
        let dx = to.0 - from.0;
        let dy = to.1 - from.1;
        let steps = dx.hypot(dy).ceil().max(1.0) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            reference_stamp_circle(
                buf,
                width,
                height,
                from.0 + dx * t,
                from.1 + dy * t,
                radius,
                color,
            );
        }
    }

    #[test]
    fn circle_and_thick_line_match_pixel_reference() {
        let color = [10, 20, 30];
        for (cx, cy, radius) in [
            (10.3, 9.7, 1.0),
            (5.5, 5.5, 4.0),
            (15.9, 12.1, 0.5),
            (8.2, 8.8, 2.5),
        ] {
            let mut actual = vec![0u8; 20 * 20 * 4];
            let mut expected = vec![0u8; 20 * 20 * 4];
            stamp_circle(&mut actual, 20, 20, cx, cy, radius, color);
            reference_stamp_circle(&mut expected, 20, 20, cx, cy, radius, color);
            assert_eq!(actual, expected, "circle ({cx},{cy}) r={radius}");
        }
        for (from, to, thickness) in [
            ((2.0, 3.0), (17.0, 11.0), 8),
            ((1.5, 1.2), (1.5, 18.7), 4),
            ((3.2, 3.2), (18.8, 3.2), 2),
            ((4.0, 4.0), (4.0, 4.0), 8),
            ((0.0, 2.0), (19.0, 2.5), 1),
            ((19.5, 18.5), (2.0, 15.0), 3),
        ] {
            let mut actual = vec![0u8; 20 * 20 * 4];
            let mut expected = vec![0u8; 20 * 20 * 4];
            draw_thick_line(&mut actual, 20, 20, from, to, thickness, color);
            reference_draw_thick_line(&mut expected, 20, 20, from, to, thickness, color);
            assert_eq!(
                actual, expected,
                "line {from:?}->{to:?} thickness={thickness}"
            );
        }
    }

    #[test]
    fn composite_blends_text_patch_alpha() {
        let mut buf = vec![0u8, 0, 0, 255, 0, 0, 0, 255];
        let patch = [255u8, 255, 255, 128];
        composite_rgba(&mut buf, 2, 1, 0, 0, 1, 1, &patch).unwrap();
        assert_eq!(pixel(&buf, 2, 0, 0), [128, 128, 128, 255]);
        assert_eq!(pixel(&buf, 2, 1, 0), [0, 0, 0, 255]);

        // Transparent destination should keep the source color without dark fringing.
        let mut transparent = vec![0u8; 4];
        let red_half = [255u8, 0, 0, 128];
        composite_rgba(&mut transparent, 1, 1, 0, 0, 1, 1, &red_half).unwrap();
        assert_eq!(pixel(&transparent, 1, 0, 0), [0, 0, 255, 128]);
    }
}
