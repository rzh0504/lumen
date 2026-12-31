# Lumen

基于 [GPUI](https://github.com/zed-industries/gpui) 的 Windows 看图工具，支持动图播放、无边框贴图和简单编辑。

支持 JPEG、PNG、APNG、WebP、AVIF、HEIC / HEIF、GIF、BMP、ICO、CUR、TIFF、Netpbm、HDR、SVG 和 WebM（需 Windows Media Foundation）。

AVIF 和 HEIC / HEIF 内置解码，支持静态图片和动图，无需安装 Windows 图像扩展。编辑后可另存为 PNG、JPEG、WebP 或 BMP。

## 常用快捷键

| 快捷键 | 操作 |
| --- | --- |
| `Ctrl+O` / `Ctrl+Shift+O` | 打开图片 / 文件夹 |
| `←` / `→` | 上一张 / 下一张 |
| `Home` / `End` | 第一张 / 最后一张 |
| `=` / `-` | 放大 / 缩小 |
| `0` / `1` | 适应窗口 / 原始大小（100%） |
| `F11` / `F10` | 切换全屏 / 无边框贴图 |
| `Ctrl+C` | 复制图片 |
| `Ctrl+E` | 编辑图片 |
| `Ctrl+Shift+S` | 另存为或转换格式 |
| `F2` / `Delete` | 重命名 / 移至回收站 |
| `Ctrl+,` | 打开设置 |
| `Esc` | 关闭菜单、返回看图或退出贴图 |

## 从源码构建

```powershell
cargo build --release --locked
.\target\release\lumen.exe "C:\Pictures\photo.jpg"
```
