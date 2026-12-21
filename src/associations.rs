#[cfg(windows)]
use std::borrow::Cow;
#[cfg(windows)]
use std::collections::HashSet;

#[cfg(windows)]
use lumen::core::formats;

#[cfg(windows)]
const PROG_ID: &str = "lumen.image";
#[cfg(windows)]
const REGISTERED_NAME: &str = "Lumen";
#[cfg(windows)]
const CAPABILITIES_PATH: &str = "Software\\Lumen\\Capabilities";

#[cfg(windows)]
pub fn register(extensions: &[&str]) -> anyhow::Result<()> {
    use anyhow::{Context, anyhow, bail};
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

    if extensions.is_empty() {
        bail!("未选择文件格式");
    }
    let selected: HashSet<&str> = extensions.iter().copied().collect();
    let exe = std::env::current_exe().context("无法定位程序路径")?;
    let exe_str = exe.to_string_lossy().into_owned();
    let exe_name = exe
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow!("无法获取程序文件名"))?;
    let command = format!("\"{exe_str}\" \"%1\"");
    let icon = format!("\"{exe_str}\",0");

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let result = (|| -> anyhow::Result<()> {
        let applications = format!("Software\\Classes\\Applications\\{exe_name}");
        let (app_key, _) = hkcu.create_subkey(&applications)?;
        app_key.set_value("FriendlyAppName", &"Lumen")?;
        let (icon_key, _) = hkcu.create_subkey(format!("{applications}\\DefaultIcon"))?;
        icon_key.set_value("", &icon)?;
        let (cmd_key, _) = hkcu.create_subkey(format!("{applications}\\shell\\open\\command"))?;
        cmd_key.set_value("", &command)?;
        let supported_path = format!("{applications}\\SupportedTypes");
        let _ = hkcu.delete_subkey_all(&supported_path);
        let (types_key, _) = hkcu.create_subkey(&supported_path)?;
        for ext in extensions {
            types_key.set_value(format!(".{ext}"), &"")?;
        }

        let prog_root = format!("Software\\Classes\\{PROG_ID}");
        let (prog_key, _) = hkcu.create_subkey(&prog_root)?;
        prog_key.set_value("", &"Lumen 图片")?;
        let (prog_icon, _) = hkcu.create_subkey(format!("{prog_root}\\DefaultIcon"))?;
        prog_icon.set_value("", &icon)?;
        let (prog_cmd, _) = hkcu.create_subkey(format!("{prog_root}\\shell\\open\\command"))?;
        prog_cmd.set_value("", &command)?;
        let (prog_app, _) = hkcu.create_subkey(format!("{prog_root}\\Application"))?;
        prog_app.set_value("ApplicationName", &"Lumen")?;
        prog_app.set_value("ApplicationIcon", &icon)?;

        let (caps, _) = hkcu.create_subkey(CAPABILITIES_PATH)?;
        caps.set_value("ApplicationName", &"Lumen")?;
        caps.set_value("ApplicationDescription", &"Windows 优先的图片查看器")?;
        caps.set_value("ApplicationIcon", &icon)?;
        let file_assoc_path = format!("{CAPABILITIES_PATH}\\FileAssociations");
        let _ = hkcu.delete_subkey_all(&file_assoc_path);
        let (file_assoc, _) = hkcu.create_subkey(&file_assoc_path)?;
        for ext in extensions {
            file_assoc.set_value(format!(".{ext}"), &PROG_ID)?;
        }
        let (registered_apps, _) = hkcu.create_subkey("Software\\RegisteredApplications")?;
        registered_apps.set_value(REGISTERED_NAME, &CAPABILITIES_PATH)?;

        for format in formats::all_formats() {
            for &ext in format.extensions {
                let classes_open = format!("Software\\Classes\\.{ext}\\OpenWithProgids");
                let file_ext_root = format!(
                    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.{ext}"
                );
                let explorer_open = format!("{file_ext_root}\\OpenWithProgids");
                let explorer_list = format!("{file_ext_root}\\OpenWithList");
                if selected.contains(ext) {
                    set_open_with_progid(&hkcu, &classes_open, PROG_ID)?;
                    set_open_with_progid(&hkcu, &explorer_open, PROG_ID)?;
                    add_open_with_list_entry(&hkcu, &explorer_list, &exe_name)?;
                } else {
                    remove_open_with_progid(&hkcu, &classes_open, PROG_ID);
                    remove_open_with_progid(&hkcu, &explorer_open, PROG_ID);
                    remove_open_with_list_entry(&hkcu, &explorer_list, &exe_name);
                }
                if let Ok(ext_key) = hkcu.open_subkey_with_flags(
                    format!("Software\\Classes\\.{ext}"),
                    KEY_READ | KEY_SET_VALUE,
                ) && ext_key
                    .get_value::<String, _>("")
                    .is_ok_and(|value| value.eq_ignore_ascii_case(PROG_ID))
                {
                    let _ = ext_key.delete_value("");
                }
            }
        }
        Ok(())
    })();
    notify_associations_changed();
    result
}

#[cfg(windows)]
pub fn unregister() -> anyhow::Result<()> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

    let exe = std::env::current_exe()?;
    let exe_name = exe
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "lumen.exe".into());
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(format!("Software\\Classes\\Applications\\{exe_name}"));
    let _ = hkcu.delete_subkey_all(format!("Software\\Classes\\{PROG_ID}"));
    let _ = hkcu.delete_subkey_all(CAPABILITIES_PATH);
    if let Ok(registered_apps) =
        hkcu.open_subkey_with_flags("Software\\RegisteredApplications", KEY_SET_VALUE)
    {
        let _ = registered_apps.delete_value(REGISTERED_NAME);
    }
    for format in formats::all_formats() {
        for &ext in format.extensions {
            let classes_open = format!("Software\\Classes\\.{ext}\\OpenWithProgids");
            let file_ext_root =
                format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.{ext}");
            remove_open_with_progid(&hkcu, &classes_open, PROG_ID);
            remove_open_with_progid(&hkcu, &format!("{file_ext_root}\\OpenWithProgids"), PROG_ID);
            if let Ok(ext_key) = hkcu.open_subkey_with_flags(
                format!("Software\\Classes\\.{ext}"),
                KEY_READ | KEY_SET_VALUE,
            ) && ext_key
                .get_value::<String, _>("")
                .is_ok_and(|value| value.eq_ignore_ascii_case(PROG_ID))
            {
                let _ = ext_key.delete_value("");
            }
            remove_open_with_list_entry(
                &hkcu,
                &format!("{file_ext_root}\\OpenWithList"),
                &exe_name,
            );
        }
    }
    notify_associations_changed();
    Ok(())
}

#[cfg(windows)]
pub fn open_default_apps_settings() -> anyhow::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR};

    let operation = HSTRING::from("open");
    let uri = HSTRING::from("ms-settings:defaultapps?registeredAppUser=Lumen");
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(uri.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        anyhow::bail!("无法打开 Windows 默认应用设置");
    }
    Ok(())
}

#[cfg(windows)]
fn set_open_with_progid(hkcu: &winreg::RegKey, path: &str, prog_id: &str) -> anyhow::Result<()> {
    use winreg::RegValue;
    use winreg::enums::REG_NONE;

    let (key, _) = hkcu.create_subkey(path)?;
    key.set_raw_value(
        prog_id,
        &RegValue {
            bytes: Cow::Borrowed(&[]),
            vtype: REG_NONE,
        },
    )?;
    Ok(())
}

#[cfg(windows)]
fn remove_open_with_progid(hkcu: &winreg::RegKey, path: &str, prog_id: &str) {
    use winreg::enums::KEY_SET_VALUE;

    if let Ok(key) = hkcu.open_subkey_with_flags(path, KEY_SET_VALUE) {
        let _ = key.delete_value(prog_id);
    }
}

#[cfg(windows)]
fn add_open_with_list_entry(
    hkcu: &winreg::RegKey,
    path: &str,
    exe_name: &str,
) -> anyhow::Result<()> {
    let (key, _) = hkcu.create_subkey(path)?;
    let entries: Vec<(String, String)> = key
        .enum_values()
        .flatten()
        .map(|(name, value)| (name, value.to_string()))
        .collect();
    if entries
        .iter()
        .any(|(name, data)| name != "MRUList" && data.eq_ignore_ascii_case(exe_name))
    {
        return Ok(());
    }
    let mru = key.get_value::<String, _>("MRUList").unwrap_or_default();
    let mut used: Vec<char> = mru.chars().map(|c| c.to_ascii_lowercase()).collect();
    for (name, _) in &entries {
        if name.len() == 1
            && let Some(ch) = name.chars().next()
        {
            used.push(ch.to_ascii_lowercase());
        }
    }
    if let Some(slot) = ('a'..='z').find(|ch| !used.contains(ch)) {
        key.set_value(slot.to_string(), &exe_name)?;
        key.set_value("MRUList", &format!("{slot}{mru}"))?;
    }
    Ok(())
}

#[cfg(windows)]
fn remove_open_with_list_entry(hkcu: &winreg::RegKey, path: &str, exe_name: &str) {
    use winreg::enums::{KEY_READ, KEY_SET_VALUE};

    let Ok(key) = hkcu.open_subkey_with_flags(path, KEY_READ | KEY_SET_VALUE) else {
        return;
    };
    let entries: Vec<(String, String)> = key
        .enum_values()
        .flatten()
        .map(|(name, value)| (name, value.to_string()))
        .collect();
    let mut mru = entries
        .iter()
        .find(|(name, _)| name == "MRUList")
        .map(|(_, data)| data.clone())
        .unwrap_or_default();
    let slots: Vec<String> = entries
        .iter()
        .filter(|(name, data)| {
            name.len() == 1 && name != "MRUList" && data.eq_ignore_ascii_case(exe_name)
        })
        .map(|(name, _)| name.clone())
        .collect();
    if slots.is_empty() {
        return;
    }
    for slot in &slots {
        let _ = key.delete_value(slot);
        if let Some(ch) = slot.chars().next() {
            mru.retain(|current| !current.eq_ignore_ascii_case(&ch));
        }
    }
    let _ = key.set_value("MRUList", &mru);
}

#[cfg(windows)]
fn notify_associations_changed() {
    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

#[cfg(not(windows))]
pub fn register(_extensions: &[&str]) -> anyhow::Result<()> {
    anyhow::bail!("文件关联仅支持 Windows")
}

#[cfg(not(windows))]
pub fn unregister() -> anyhow::Result<()> {
    anyhow::bail!("文件关联仅支持 Windows")
}

#[cfg(not(windows))]
pub fn open_default_apps_settings() -> anyhow::Result<()> {
    anyhow::bail!("设置默认应用仅支持 Windows")
}
