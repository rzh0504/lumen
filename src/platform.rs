use std::path::Path;

use anyhow::{Context as _, Result};
use gpui::{Bounds, Pixels, Window};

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
        SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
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
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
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
pub fn render_text_patch(text: &str, font_px: u32, color: [u8; 3]) -> Result<(u32, u32, Vec<u8>)> {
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
    let width = (measure.right - measure.left)
        .saturating_add(pad * 2)
        .max(1);
    let height = (measure.bottom - measure.top)
        .saturating_add(pad * 2)
        .max(1);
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
    let bitmap = unsafe { CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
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
        let bytes = unsafe {
            std::slice::from_raw_parts(bits as *const u8, width as usize * height as usize * 4)
        };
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

pub fn set_sticker_topmost(window: &Window, pinned: bool) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        };
        let Some(hwnd) = window_hwnd(window) else {
            return;
        };
        let insert_after = if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, pinned);
    }
}

pub fn enter_sticker_chrome(window: &Window) -> Option<(isize, isize)> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Dwm::{
            DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND, DwmSetWindowAttribute,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, IsZoomed, SW_RESTORE, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
            ShowWindow, WS_CAPTION, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
            WS_SYSMENU, WS_THICKFRAME,
        };
        let hwnd = window_hwnd(window)?;
        unsafe {
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let old_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let old_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let remove = (WS_THICKFRAME.0
                | WS_MAXIMIZEBOX.0
                | WS_MINIMIZEBOX.0
                | WS_SYSMENU.0
                | WS_CAPTION.0) as isize;
            let style = (old_style & !remove) | WS_POPUP.0 as isize;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                old_ex_style | WS_EX_TOOLWINDOW.0 as isize,
            );
            let corner = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as _,
                std::mem::size_of_val(&corner) as u32,
            );
            let nonclient = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                &nonclient as *const _ as _,
                std::mem::size_of_val(&nonclient) as u32,
            );
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
            Some((old_style, old_ex_style))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

pub fn leave_sticker_chrome(window: &Window, saved: Option<(isize, isize)>) {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Dwm::{
            DWMNCRP_ENABLED, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DEFAULT, DwmSetWindowAttribute,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos,
        };
        let Some(hwnd) = window_hwnd(window) else {
            return;
        };
        unsafe {
            let corner = DWMWCP_DEFAULT;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as _,
                std::mem::size_of_val(&corner) as u32,
            );
            let nonclient = DWMNCRP_ENABLED;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                &nonclient as *const _ as _,
                std::mem::size_of_val(&nonclient) as u32,
            );
            if let Some((style, ex_style)) = saved {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style);
            }
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, saved);
    }
}

#[cfg(windows)]
fn window_hwnd(window: &Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(windows::Win32::Foundation::HWND(
            handle.hwnd.get() as *mut core::ffi::c_void
        )),
        _ => None,
    }
}

/// Resizes and moves the window so its client area matches `bounds` (logical
/// pixels), keeping non-client offsets and DPI in sync.
pub fn set_window_client_bounds(window: &mut Window, bounds: Bounds<Pixels>) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowInfo, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
            ShowWindow, WINDOWINFO,
        };
        let Some(hwnd) = window_hwnd(window) else {
            window.resize(bounds.size);
            return false;
        };
        let scale = window.scale_factor();
        if scale <= 0.0 {
            return false;
        }
        unsafe {
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let mut info = WINDOWINFO {
                cbSize: std::mem::size_of::<WINDOWINFO>() as u32,
                ..Default::default()
            };
            if GetWindowInfo(hwnd, &mut info).is_err() {
                return false;
            }
            let frame_left = info.rcClient.left - info.rcWindow.left;
            let frame_top = info.rcClient.top - info.rcWindow.top;
            let frame_right = info.rcWindow.right - info.rcClient.right;
            let frame_bottom = info.rcWindow.bottom - info.rcClient.bottom;
            let left = (f32::from(bounds.origin.x) * scale).round() as i32;
            let top = (f32::from(bounds.origin.y) * scale).round() as i32;
            let width = (f32::from(bounds.size.width) * scale).round() as i32;
            let height = (f32::from(bounds.size.height) * scale).round() as i32;
            let outer_x = left - frame_left;
            let outer_y = top - frame_top;
            let outer_w = (width + frame_left + frame_right).max(1);
            let outer_h = (height + frame_top + frame_bottom).max(1);
            // WM_SIZE/WM_MOVE callbacks cannot re-enter GPUI while the window is
            // borrowed, so callers refresh the viewport via `Window::bounds_changed`.
            SetWindowPos(
                hwnd,
                None,
                outer_x,
                outer_y,
                outer_w,
                outer_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .is_ok()
        }
    }
    #[cfg(not(windows))]
    {
        window.resize(bounds.size);
        false
    }
}

pub fn begin_window_move(window: &Window) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
        use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, PostMessageW, WM_NCLBUTTONDOWN};
        let Some(hwnd) = window_hwnd(window) else {
            return;
        };
        unsafe {
            let _ = ReleaseCapture();
            let _ = PostMessageW(
                Some(hwnd),
                WM_NCLBUTTONDOWN,
                WPARAM(HTCAPTION as usize),
                LPARAM(0),
            );
        }
    }
    #[cfg(not(windows))]
    {
        window.start_window_move();
    }
}

pub fn close_window(window: &mut Window) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        if let Some(hwnd) = window_hwnd(window) {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
    }
    window.remove_window();
}

#[derive(Debug)]
pub struct HttpStatusError(pub u32);

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP 请求失败（状态码 {}）", self.0)
    }
}

impl std::error::Error for HttpStatusError {}

#[cfg(windows)]
struct WinInetHandle(*mut core::ffi::c_void);

#[cfg(windows)]
impl Drop for WinInetHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Networking::WinInet::InternetCloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn wininet_session() -> anyhow::Result<WinInetHandle> {
    use windows::Win32::Networking::WinInet::{
        INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
        INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT, InternetOpenW,
        InternetSetOptionW,
    };
    use windows::core::PCWSTR;

    let agent: Vec<u16> = format!("lumen/{}", env!("CARGO_PKG_VERSION"))
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let handle = unsafe {
        InternetOpenW(
            PCWSTR(agent.as_ptr()),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            PCWSTR(std::ptr::null()),
            PCWSTR(std::ptr::null()),
            0,
        )
    };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error()).context("初始化网络会话失败");
    }
    let session = WinInetHandle(handle);
    for (option, ms) in [
        (INTERNET_OPTION_CONNECT_TIMEOUT, 10_000_u32),
        (INTERNET_OPTION_SEND_TIMEOUT, 15_000_u32),
        (INTERNET_OPTION_RECEIVE_TIMEOUT, 30_000_u32),
    ] {
        let value = ms;
        unsafe {
            let _ = InternetSetOptionW(
                Some(session.0 as *const core::ffi::c_void),
                option,
                Some(&value as *const u32 as *const core::ffi::c_void),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
    Ok(session)
}

#[cfg(windows)]
fn wininet_open_url(
    session: &WinInetHandle,
    url: &str,
    extra_headers: &str,
    extra_flags: u32,
) -> anyhow::Result<WinInetHandle> {
    use windows::Win32::Networking::WinInet::{
        INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_NO_COOKIES, INTERNET_FLAG_NO_UI,
        INTERNET_FLAG_RELOAD, InternetOpenUrlW,
    };
    use windows::core::PCWSTR;

    let url_wide: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    let header_wide: Vec<u16> = extra_headers.encode_utf16().collect();
    let headers = if header_wide.is_empty() {
        None
    } else {
        Some(header_wide.as_slice())
    };
    let flags = INTERNET_FLAG_RELOAD
        | INTERNET_FLAG_NO_CACHE_WRITE
        | INTERNET_FLAG_NO_COOKIES
        | INTERNET_FLAG_NO_UI
        | extra_flags;
    let handle =
        unsafe { InternetOpenUrlW(session.0, PCWSTR(url_wide.as_ptr()), headers, flags, None) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error()).context("连接服务器失败");
    }
    Ok(WinInetHandle(handle))
}

#[cfg(windows)]
fn wininet_status(request: &WinInetHandle) -> anyhow::Result<u32> {
    use windows::Win32::Networking::WinInet::{
        HTTP_QUERY_FLAG_NUMBER, HTTP_QUERY_STATUS_CODE, HttpQueryInfoW,
    };

    let mut status = 0_u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    unsafe {
        HttpQueryInfoW(
            request.0,
            HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER,
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut len,
            None,
        )
    }
    .context("读取响应状态码失败")?;
    Ok(status)
}

#[cfg(windows)]
fn wininet_header_string(
    request: &WinInetHandle,
    info_level: u32,
) -> anyhow::Result<Option<String>> {
    use windows::Win32::Networking::WinInet::HttpQueryInfoW;

    let mut buf = vec![0_u16; 4096];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        HttpQueryInfoW(
            request.0,
            info_level,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut len,
            None,
        )
    }
    .is_ok();
    if !ok {
        return Ok(None);
    }
    let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
    Ok(Some(String::from_utf16_lossy(&buf[..end])))
}

#[cfg(windows)]
pub fn fetch_latest_release_location(
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> anyhow::Result<String> {
    use std::sync::atomic::Ordering;
    use windows::Win32::Networking::WinInet::{
        HTTP_QUERY_LOCATION, INTERNET_FLAG_NO_AUTO_REDIRECT,
    };

    let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
    let session = wininet_session()?;
    if cancelled() {
        anyhow::bail!("已取消检查");
    }
    let request = wininet_open_url(
        &session,
        lumen::core::update::LATEST_PAGE_URL,
        "Accept: text/html\r\n",
        INTERNET_FLAG_NO_AUTO_REDIRECT,
    )?;
    let status = wininet_status(&request)?;
    if !(300..400).contains(&status) {
        return Err(HttpStatusError(status).into());
    }
    let location = wininet_header_string(&request, HTTP_QUERY_LOCATION)?;
    match location {
        Some(url) if !url.trim().is_empty() => Ok(url.trim().to_string()),
        _ => anyhow::bail!("响应缺少最新版本地址"),
    }
}

#[cfg(windows)]
pub fn download_bytes(
    url: &str,
    max_bytes: u64,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> anyhow::Result<Vec<u8>> {
    use std::sync::atomic::Ordering;
    use windows::Win32::Networking::WinInet::{
        HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER, HttpQueryInfoW, InternetReadFile,
    };

    let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
    let session = wininet_session()?;
    if cancelled() {
        anyhow::bail!("下载已取消");
    }
    let request = wininet_open_url(&session, url, "Accept: */*\r\n", 0)?;
    let status = wininet_status(&request)?;
    if status != 200 {
        return Err(HttpStatusError(status).into());
    }

    let mut content_length = 0_u32;
    let mut length_size = std::mem::size_of::<u32>() as u32;
    let total_bytes = if unsafe {
        HttpQueryInfoW(
            request.0,
            HTTP_QUERY_CONTENT_LENGTH | HTTP_QUERY_FLAG_NUMBER,
            Some(&mut content_length as *mut u32 as *mut core::ffi::c_void),
            &mut length_size,
            None,
        )
    }
    .is_ok()
        && content_length > 0
    {
        Some(content_length as u64)
    } else {
        None
    };

    let mut out = Vec::new();
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        if cancelled() {
            anyhow::bail!("下载已取消");
        }
        let mut read = 0_u32;
        unsafe {
            InternetReadFile(
                request.0,
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                chunk.len() as u32,
                &mut read,
            )
        }
        .context("读取网络数据失败")?;
        if read == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..read as usize]);
        if out.len() as u64 > max_bytes {
            anyhow::bail!("下载内容超出大小限制");
        }
        on_progress(out.len() as u64, total_bytes);
    }
    Ok(out)
}

#[cfg(not(windows))]
pub fn fetch_latest_release_location(
    _cancel: Option<&std::sync::atomic::AtomicBool>,
) -> anyhow::Result<String> {
    anyhow::bail!("应用内更新仅支持 Windows")
}

#[cfg(not(windows))]
pub fn download_bytes(
    _url: &str,
    _max_bytes: u64,
    _cancel: Option<&std::sync::atomic::AtomicBool>,
    _on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> anyhow::Result<Vec<u8>> {
    anyhow::bail!("应用内更新仅支持 Windows")
}
