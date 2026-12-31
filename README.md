# Lumen

基于 [GPUI](https://github.com/zed-industries/gpui) 的 Windows 看图工具，支持动图播放、无边框贴图和简单编辑。

支持 JPEG、PNG、APNG、WebP、GIF、BMP、ICO、CUR、TIFF、Netpbm、HDR、SVG 和 WebM（需 Windows Media Foundation）。

## 使用

拖入图片或文件夹即可浏览。鼠标移到画面底部可查看缩略图。滚动缩略图栏不会切换当前图片。

- **缩放**：滚轮以光标为中心缩放，双击切换适应窗口和原始大小。
- **贴图**：按 `F10` 进入无边框模式，拖动图片可移动窗口。鼠标移到顶部，点击图钉可切换置顶。
- **编辑**：按 `Ctrl+E` 进入编辑模式，右键选择裁剪、旋转、马赛克或标注。编辑结果另存为新文件，保留原图。暂不支持编辑动图和多帧图片。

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
