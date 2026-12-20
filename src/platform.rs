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

    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        SHFILEOPSTRUCTW, SHFileOperationW,
    };
    use windows::core::PCWSTR;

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
}

#[cfg(not(windows))]
pub fn recycle_path(_path: &Path) -> Result<()> {
    anyhow::bail!("仅支持 Windows")
}
