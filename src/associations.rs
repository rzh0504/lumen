const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "ico", "tif", "tiff", "svg",
];

#[cfg(windows)]
const PROG_ID: &str = "lumen.image";

#[cfg(windows)]
pub fn register() -> anyhow::Result<()> {
    use anyhow::{Context, anyhow};
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let exe = std::env::current_exe().context("无法定位程序路径")?;
    let exe_str = exe.to_string_lossy().into_owned();
    let exe_name = exe
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow!("无法获取程序文件名"))?;
    let command = format!("\"{exe_str}\" \"%1\"");
    let icon = format!("\"{exe_str}\",0");

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let applications = format!("Software\\Classes\\Applications\\{exe_name}");
    let (app_key, _) = hkcu.create_subkey(&applications)?;
    app_key.set_value("FriendlyAppName", &"Lumen")?;
    let (icon_key, _) = hkcu.create_subkey(format!("{applications}\\DefaultIcon"))?;
    icon_key.set_value("", &icon)?;
    let (cmd_key, _) = hkcu.create_subkey(format!("{applications}\\shell\\open\\command"))?;
    cmd_key.set_value("", &command)?;
    let (types_key, _) = hkcu.create_subkey(format!("{applications}\\SupportedTypes"))?;
    for ext in EXTENSIONS {
        types_key.set_value(format!(".{ext}"), &"")?;
    }

    let prog_root = format!("Software\\Classes\\{PROG_ID}");
    let (prog_key, _) = hkcu.create_subkey(&prog_root)?;
    prog_key.set_value("", &"Lumen 图片")?;
    let (prog_icon, _) = hkcu.create_subkey(format!("{prog_root}\\DefaultIcon"))?;
    prog_icon.set_value("", &icon)?;
    let (prog_cmd, _) = hkcu.create_subkey(format!("{prog_root}\\shell\\open\\command"))?;
    prog_cmd.set_value("", &command)?;

    for ext in EXTENSIONS {
        let (open_with, _) =
            hkcu.create_subkey(format!("Software\\Classes\\.{ext}\\OpenWithProgids"))?;
        open_with.set_value(PROG_ID, &"")?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn unregister() -> anyhow::Result<()> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};

    let exe = std::env::current_exe()?;
    let exe_name = exe
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "lumen.exe".into());
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(format!("Software\\Classes\\Applications\\{exe_name}"));
    let _ = hkcu.delete_subkey_all(format!("Software\\Classes\\{PROG_ID}"));
    for ext in EXTENSIONS {
        if let Ok(key) = hkcu.open_subkey_with_flags(
            format!("Software\\Classes\\.{ext}\\OpenWithProgids"),
            KEY_SET_VALUE,
        ) {
            let _ = key.delete_value(PROG_ID);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn register() -> anyhow::Result<()> {
    anyhow::bail!("文件关联仅支持 Windows")
}

#[cfg(not(windows))]
pub fn unregister() -> anyhow::Result<()> {
    anyhow::bail!("文件关联仅支持 Windows")
}
