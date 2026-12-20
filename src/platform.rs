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
