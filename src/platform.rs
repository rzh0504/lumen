use std::path::Path;

use anyhow::Result;

#[cfg(windows)]
pub fn copy_image_to_clipboard(dib: &[u8], png: &[u8]) -> Result<()> {
    use std::time::Duration;

    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_DIB;
    use windows::core::w;

    struct ClipboardGuard;

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    fn set_bytes(format: u32, bytes: &[u8]) -> Result<()> {
        unsafe {
            let global = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
            let ptr = GlobalLock(global);
            if ptr.is_null() {
                let _ = GlobalFree(Some(global));
                anyhow::bail!("GlobalLock 失败");
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = GlobalUnlock(global);
            if let Err(err) = SetClipboardData(format, Some(HANDLE(global.0))) {
                let _ = GlobalFree(Some(global));
                return Err(err.into());
            }
            // SetClipboardData succeeded: the system owns the HGLOBAL now.
        }
        Ok(())
    }

    let mut opened = false;
    for attempt in 0..8 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            opened = true;
            break;
        }
        if attempt < 7 {
            std::thread::sleep(Duration::from_millis(12));
        }
    }
    if !opened {
        anyhow::bail!("剪贴板被其他程序占用");
    }
    let _guard = ClipboardGuard;
    unsafe { EmptyClipboard()? };
    set_bytes(CF_DIB.0 as u32, dib)?;
    let png_format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    if png_format != 0 {
        set_bytes(png_format, png)?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn copy_image_to_clipboard(_dib: &[u8], _png: &[u8]) -> Result<()> {
    anyhow::bail!("仅支持 Windows")
}

#[cfg(windows)]
pub fn set_wallpaper(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows::Win32::UI::WindowsAndMessaging::{
        SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER, SystemParametersInfoW,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_ptr() as *mut core::ffi::c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|err| anyhow::anyhow!("系统拒绝设置壁纸：{err}"))
}

#[cfg(not(windows))]
pub fn set_wallpaper(_path: &Path) -> Result<()> {
    anyhow::bail!("仅支持 Windows")
}

#[cfg(windows)]
pub fn recycle_path(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        SHFILEOPSTRUCTW, SHFileOperationW,
    };
    use windows::core::PCWSTR;

    let com_initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
    let result = (|| -> Result<()> {
        let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
        if from.contains(&0) {
            anyhow::bail!("路径包含非法字符");
        }
        from.push(0);
        from.push(0);
        let flags = FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0;
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            fFlags: flags as u16,
            ..Default::default()
        };
        let code = unsafe { SHFileOperationW(&mut op) };
        if code != 0 {
            anyhow::bail!("系统返回错误码 {code}");
        }
        if op.fAnyOperationsAborted.as_bool() {
            anyhow::bail!("操作已取消");
        }
        Ok(())
    })();
    if com_initialized {
        unsafe { CoUninitialize() };
    }
    result
}

#[cfg(not(windows))]
pub fn recycle_path(_path: &Path) -> Result<()> {
    anyhow::bail!("仅支持 Windows")
}

/// Rasterizes a single line of text into a straight-alpha RGBA patch using GDI.
/// The glyph coverage becomes alpha and the RGB channels are `color`.
#[cfg(windows)]
pub fn render_text_patch(
    text: &str,
    font_px: u32,
    color: [u8; 3],
) -> Result<(u32, u32, Vec<u8>)> {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC,
        CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT,
        DT_NOCLIP, DT_SINGLELINE, DT_TOP, DeleteDC, DeleteObject, DrawTextW, FONT_CHARSET,
        FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, GdiFlush, HDC, HFONT, HGDIOBJ,
        OPAQUE, SelectObject, SetBkColor, SetBkMode, SetTextColor,
    };
    use windows::core::w;

    struct DcGuard(HDC);

    impl Drop for DcGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }

    struct SelectedObject {
        dc: HDC,
        object: HGDIOBJ,
        previous: HGDIOBJ,
    }

    impl SelectedObject {
        unsafe fn select(dc: HDC, object: HGDIOBJ) -> Self {
            let previous = unsafe { SelectObject(dc, object) };
            Self {
                dc,
                object,
                previous,
            }
        }
    }

    impl Drop for SelectedObject {
        fn drop(&mut self) {
            unsafe {
                if !self.previous.0.is_null() {
                    SelectObject(self.dc, self.previous);
                }
                let _ = DeleteObject(self.object);
            }
        }
    }

    if text.is_empty() {
        anyhow::bail!("文字为空");
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let dc: HDC = unsafe { CreateCompatibleDC(None) };
    if dc.0.is_null() {
        anyhow::bail!("创建文本绘制上下文失败");
    }
    let _dc_guard = DcGuard(dc);
    let font: HFONT = unsafe {
        CreateFontW(
            -(font_px.max(6) as i32),
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            FONT_CHARSET(DEFAULT_CHARSET.0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(ANTIALIASED_QUALITY.0),
            0,
            w!("Microsoft YaHei UI"),
        )
    };
    if font.0.is_null() {
        anyhow::bail!("创建字体失败");
    }
    let _font_guard = unsafe { SelectedObject::select(dc, HGDIOBJ(font.0)) };
    unsafe {
        let _ = SetBkMode(dc, OPAQUE);
        let _ = SetBkColor(dc, COLORREF(0));
        let _ = SetTextColor(dc, COLORREF(0x00FF_FFFF));
    }

    let mut measure = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let measured = unsafe {
        DrawTextW(
            dc,
            &mut wide,
            &mut measure,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_CALCRECT,
        )
    };
    if measured <= 0 {
        anyhow::bail!("测量文字尺寸失败");
    }
    let pad = 2i32;
    let width = (measure.right - measure.left).saturating_add(pad * 2).max(1);
    let height = (measure.bottom - measure.top).saturating_add(pad * 2).max(1);
    if width > 8192 || height > 4096 {
        anyhow::bail!("文字过长");
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bitmap = unsafe {
        CreateDIBSection(
            Some(dc),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
    }
    .map_err(|err| anyhow::anyhow!("创建文本位图失败：{err}"))?;
    let _bitmap_guard = unsafe { SelectedObject::select(dc, HGDIOBJ(bitmap.0)) };
    let mut draw_rect = RECT {
        left: pad,
        top: pad,
        right: width - pad,
        bottom: height - pad,
    };
    unsafe {
        DrawTextW(
            dc,
            &mut wide,
            &mut draw_rect,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOCLIP,
        );
        let _ = GdiFlush();
    }

    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    if !bits.is_null() {
        let bytes =
            unsafe { std::slice::from_raw_parts(bits as *const u8, width as usize * height as usize * 4) };
        for (index, pixel) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let coverage = pixel[1];
            if coverage > 0 {
                let offset = index * 4;
                rgba[offset] = color[0];
                rgba[offset + 1] = color[1];
                rgba[offset + 2] = color[2];
                rgba[offset + 3] = coverage;
            }
        }
    }

    Ok((width as u32, height as u32, rgba))
}

#[cfg(not(windows))]
pub fn render_text_patch(
    _text: &str,
    _font_px: u32,
    _color: [u8; 3],
) -> Result<(u32, u32, Vec<u8>)> {
    anyhow::bail!("仅支持 Windows")
}
