use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context as _;
use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, Window, div, prelude::*, px, rgb,
};
use lumen::core::fileops;
use lumen::core::update::{self as core_update, ReleaseInfo};

use super::LumenApp;
use super::dialogs::dialog_button;
use crate::theme::*;

const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
const INNO_UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F2B3A1C-8D4E-4E7A-9B2C-5A1D3E8F7C90}_is1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UpdateStage {
    Available,
    Downloading,
    Ready,
}

pub(super) struct UpdateDialog {
    pub stage: UpdateStage,
    pub release: ReleaseInfo,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
    pub cancel: Option<Arc<AtomicBool>>,
}

enum DownloadEvent {
    Progress(u64, Option<u64>),
    Finished(anyhow::Result<PathBuf>),
}

fn fetch_latest_release() -> anyhow::Result<Option<ReleaseInfo>> {
    let location = crate::platform::fetch_latest_release_location(None)?;
    core_update::release_info_from_location(&location, env!("CARGO_PKG_VERSION"))
}

fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn installed_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(key) = hkcu.open_subkey(INNO_UNINSTALL_SUBKEY)
            && let Ok(location) = key.get_value::<String, _>("InstallLocation")
            && !location.trim().is_empty()
        {
            return Some(PathBuf::from(location.trim()));
        }
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("Programs").join("Lumen"))
}

fn launch_installer(installer: &Path, current_exe: &Path) -> anyhow::Result<()> {
    let in_install_dir = current_exe.parent().is_some_and(|parent| {
        installed_dir().is_some_and(|dir| fileops::same_path_ignore_case(parent, &dir))
    });
    if in_install_dir {
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let powershell = PathBuf::from(system_root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let script = concat!(
            "$p = Start-Process -FilePath $env:LUMEN_INSTALLER -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/CLOSEAPPLICATIONS' -PassThru -Wait; ",
            "if (Test-Path -LiteralPath $env:LUMEN_TARGET) { Start-Process -FilePath $env:LUMEN_TARGET }; ",
            "Remove-Item -LiteralPath $env:LUMEN_INSTALLER -Force -ErrorAction SilentlyContinue"
        );
        Command::new(powershell)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                script,
            ])
            .env("LUMEN_INSTALLER", installer)
            .env("LUMEN_TARGET", current_exe)
            .spawn()
            .context("启动后台安装程序失败")?;
    } else {
        Command::new(installer)
            .spawn()
            .context("启动安装向导失败")?;
    }
    Ok(())
}

impl LumenApp {
    pub(super) fn schedule_startup_update_check(&self, cx: &mut Context<Self>) {
        if !self.settings.auto_check_update {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                if this.settings.auto_check_update && !this.update_checking {
                    this.run_update_check(false, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn check_updates_manually(&mut self, cx: &mut Context<Self>) {
        if self.update_checking {
            return;
        }
        if let Some(release) = self.latest_release.clone() {
            self.open_update_dialog_for(release, cx);
            return;
        }
        self.run_update_check(true, cx);
    }

    fn open_update_dialog_for(&mut self, release: ReleaseInfo, cx: &mut Context<Self>) {
        let ready = self.downloaded_update.is_some();
        self.update_dialog = Some(UpdateDialog {
            stage: if ready {
                UpdateStage::Ready
            } else {
                UpdateStage::Available
            },
            release,
            downloaded: 0,
            total: None,
            error: None,
            cancel: None,
        });
        self.close_all_popovers(cx);
        cx.notify();
    }

    fn run_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_generation += 1;
        let generation = self.update_generation;
        self.update_status = Some("正在检查更新…".into());
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { fetch_latest_release() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.update_generation != generation {
                    return;
                }
                this.update_checking = false;
                match result {
                    Ok(Some(release)) => {
                        this.update_status = Some(format!("发现新版本 {}", release.tag_name));
                        this.latest_release = Some(release.clone());
                        if manual || (!this.modal_open() && !this.borderless) {
                            this.open_update_dialog_for(release, cx);
                        }
                    }
                    Ok(None) => {
                        this.latest_release = None;
                        this.downloaded_update = None;
                        this.update_status = Some(format!(
                            "当前版本 {}（已是最新）",
                            env!("CARGO_PKG_VERSION")
                        ));
                        if manual {
                            this.set_info_notice("当前已是最新版本".into(), cx);
                        }
                    }
                    Err(err) => {
                        this.update_status = Some(format!("检查失败：{err:#}"));
                        if manual {
                            this.set_error_notice(format!("检查更新失败：{err:#}"), cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn start_update_download(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self
            .update_dialog
            .as_ref()
            .map(|dialog| dialog.release.clone())
            .or_else(|| self.latest_release.clone())
        else {
            return;
        };
        self.update_generation += 1;
        let generation = self.update_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.update_dialog = Some(UpdateDialog {
            stage: UpdateStage::Downloading,
            release: release.clone(),
            downloaded: 0,
            total: None,
            error: None,
            cancel: Some(cancel.clone()),
        });
        cx.notify();

        let dir =
            std::env::temp_dir().join(format!("lumen-update-{}-{generation}", std::process::id()));
        let installer_path = dir.join(format!("Lumen-Setup-{}.exe", release.version));
        let (tx, rx) = async_channel::unbounded::<DownloadEvent>();
        let release_for_task = release.clone();
        cx.background_executor()
            .spawn(async move {
                let tx_progress = tx.clone();
                let outcome = (|| -> anyhow::Result<PathBuf> {
                    std::fs::create_dir_all(&dir).context("创建下载目录失败")?;
                    let bytes = crate::platform::download_bytes(
                        &release_for_task.download_url,
                        MAX_INSTALLER_BYTES,
                        Some(&cancel),
                        &mut move |downloaded, total| {
                            let _ =
                                tx_progress.try_send(DownloadEvent::Progress(downloaded, total));
                        },
                    )?;
                    if cancel.load(Ordering::Relaxed) {
                        anyhow::bail!("下载已取消");
                    }
                    match crate::platform::download_bytes(
                        &release_for_task.checksum_url,
                        64 * 1024,
                        Some(&cancel),
                        &mut |_, _| {},
                    ) {
                        Ok(checksum_bytes) => {
                            let checksum_text =
                                String::from_utf8(checksum_bytes).context("校验文件编码无效")?;
                            core_update::verify_sha256(&bytes, &checksum_text)?;
                        }
                        Err(err)
                            if err
                                .downcast_ref::<crate::platform::HttpStatusError>()
                                .is_some_and(|status| status.0 == 404) => {}
                        Err(err) => return Err(err).context("下载校验文件失败"),
                    }
                    if cancel.load(Ordering::Relaxed) {
                        anyhow::bail!("下载已取消");
                    }
                    std::fs::write(&installer_path, &bytes).context("保存安装包失败")?;
                    Ok(installer_path.clone())
                })();
                let _ = tx.try_send(DownloadEvent::Finished(outcome));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let keep_running = this.update(cx, |this, cx| match event {
                    DownloadEvent::Progress(downloaded, total_bytes) => {
                        if this.update_generation != generation {
                            return false;
                        }
                        if let Some(dialog) = &mut this.update_dialog
                            && dialog.stage == UpdateStage::Downloading
                        {
                            dialog.downloaded = downloaded;
                            dialog.total = total_bytes;
                            cx.notify();
                        }
                        true
                    }
                    DownloadEvent::Finished(result) => {
                        if this.update_generation == generation {
                            match result {
                                Ok(path) => {
                                    this.downloaded_update = Some(path);
                                    if let Some(dialog) = &mut this.update_dialog {
                                        dialog.stage = UpdateStage::Ready;
                                        dialog.error = None;
                                        dialog.cancel = None;
                                    }
                                }
                                Err(err) => {
                                    if let Some(dialog) = &mut this.update_dialog {
                                        dialog.stage = UpdateStage::Available;
                                        dialog.error = Some(format!("下载失败：{err:#}"));
                                        dialog.cancel = None;
                                    }
                                }
                            }
                            cx.notify();
                        }
                        false
                    }
                });
                match keep_running {
                    Ok(true) => continue,
                    Ok(false) | Err(_) => break,
                }
            }
        })
        .detach();
    }

    pub(super) fn close_update_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.update_dialog.take()
            && let Some(cancel) = dialog.cancel
        {
            cancel.store(true, Ordering::Relaxed);
            self.update_generation += 1;
        }
        cx.notify();
    }

    pub(super) fn apply_downloaded_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(|editor| editor.is_dirty()) {
            if let Some(dialog) = &mut self.update_dialog {
                dialog.error =
                    Some("当前有未保存的图片编辑，请先保存或放弃编辑后再重启更新".into());
            }
            cx.notify();
            return;
        }
        let Some(installer) = self.downloaded_update.clone().filter(|path| path.is_file()) else {
            self.downloaded_update = None;
            if let Some(dialog) = &mut self.update_dialog {
                dialog.stage = UpdateStage::Available;
                dialog.error = Some("安装包已不存在，请重新下载".into());
            }
            cx.notify();
            return;
        };
        let launched = std::env::current_exe()
            .context("无法获取当前程序路径")
            .and_then(|exe| launch_installer(&installer, &exe));
        match launched {
            Ok(()) => {
                self.update_dialog = None;
                crate::platform::close_window(window);
            }
            Err(err) => {
                if let Some(dialog) = &mut self.update_dialog {
                    dialog.error = Some(format!("启动安装失败：{err:#}"));
                }
                cx.notify();
            }
        }
    }
}

pub(super) fn render(app: &LumenApp, cx: &mut Context<LumenApp>) -> AnyElement {
    let Some(dialog) = app.update_dialog.as_ref() else {
        return div().into_any_element();
    };
    let stage = dialog.stage;
    let tag = dialog.release.tag_name.clone();
    let page_url = dialog.release.page_url.clone();
    let downloaded = dialog.downloaded;
    let total = dialog.total;
    let error = dialog.error.clone();

    let scrim = div()
        .id("update-scrim")
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .occlude()
        .bg(rgb(0x000000).opacity(0.45))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                this.close_update_dialog(cx);
            }),
        );

    let mut body = div().flex().flex_col().gap(px(12.));
    match stage {
        UpdateStage::Available => {
            body = body
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .child(format!("发现新版本 {tag}")),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette().text_muted))
                        .child(format!("当前版本 {}", env!("CARGO_PKG_VERSION"))),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(palette().text_secondary))
                        .child("下载安装包后将重启 Lumen 并自动完成安装，个人设置会保留。"),
                );
        }
        UpdateStage::Downloading => {
            let status_text = match total.filter(|value| *value > 0) {
                Some(total_bytes) => {
                    let ratio = (downloaded as f32 / total_bytes as f32).clamp(0.0, 1.0);
                    let percent = (ratio * 100.0).round() as u32;
                    body = body.child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(palette().control_bg))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(ratio))
                                    .bg(rgb(palette().accent)),
                            ),
                    );
                    format!(
                        "{percent}% · {} / {}",
                        format_mb(downloaded),
                        format_mb(total_bytes)
                    )
                }
                None => format!("已下载 {}", format_mb(downloaded)),
            };
            body = body
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .child(format!("正在下载 {tag}")),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette().text_secondary))
                        .child(status_text),
                );
        }
        UpdateStage::Ready => {
            body = body
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette().text))
                        .child(format!("更新已就绪（{tag}）")),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(palette().text_secondary))
                        .child("点击「重启并安装」后将退出当前窗口并在后台完成安装，随后自动启动新版本。"),
                );
        }
    }

    if let Some(error) = error {
        body = body.child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().danger))
                .child(error),
        );
    }

    let buttons = match stage {
        UpdateStage::Available => div()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(4.))
            .child(dialog_button(
                "update-changelog",
                "更新日志",
                false,
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    cx.open_url(&page_url);
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(dialog_button(
                        "update-cancel",
                        "取消",
                        false,
                        cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                            this.close_update_dialog(cx);
                        }),
                    ))
                    .child(dialog_button(
                        "update-download",
                        "立即更新",
                        true,
                        cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                            this.start_update_download(cx);
                        }),
                    )),
            ),
        UpdateStage::Downloading => div().flex().justify_end().pt(px(4.)).child(dialog_button(
            "update-cancel-download",
            "取消",
            false,
            cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                this.close_update_dialog(cx);
            }),
        )),
        UpdateStage::Ready => div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .pt(px(4.))
            .child(dialog_button(
                "update-ready-cancel",
                "稍后",
                false,
                cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                    this.close_update_dialog(cx);
                }),
            ))
            .child(dialog_button(
                "update-restart",
                "重启并安装",
                true,
                cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                    this.apply_downloaded_update(window, cx);
                }),
            )),
    };
    body = body.child(buttons);

    div()
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .child(scrim)
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("update-dialog")
                        .w(px(440.))
                        .occlude()
                        .rounded(px(6.))
                        .bg(rgb(palette().surface_elevated))
                        .border_1()
                        .border_color(rgb(palette().border_strong))
                        .shadow_lg()
                        .p(px(18.))
                        .child(body),
                ),
        )
        .into_any_element()
}
