<p align="center">
  <img src="native/assets/icon.png" width="96" alt="Sniply icon" />
</p>

# Sniply

[![ci](https://github.com/mimimaster/sniply/actions/workflows/ci.yml/badge.svg)](https://github.com/mimimaster/sniply/actions/workflows/ci.yml)

基于Rust和CPUI开发的轻量、极速的 QQ 风格桌面截图与标注工具

功能少，极致简单，涵盖平时常用的几个功能，截图、标注、pin等

适合不需要常驻QQ、企业微信等IM软件的用户，极轻，几乎无负担；

纯本地运行、系统托盘常驻：无主窗口、无账号体系、无任何联网请求。

---

## 核心特性

- **原生高性能**：Rust + CPUI 直接渲染，极低内存占用，支持 Retina / 高 DPI 显示器。
- **即拿即用标注**：矩形、椭圆、箭头、画笔、马赛克、文字输入、撤销/重做（`⌘Z` / `Ctrl+Z`）。
- **屏幕贴图（Pin）**：可将截取并标注后的图片以悬浮置顶窗口留在屏幕上，方便对照查看。
- **系统剪贴板导出**：直接输出高清 PNG / 位图（macOS 使用 `NSPasteboard`，Windows 写入 `CF_DIB` + `"PNG"` 格式）。

---

## 安装与下载

前往 [GitHub Releases](https://github.com/mimimaster/sniply/releases) 下载对应平台包：

### macOS（Apple Silicon）
1. 下载 `Sniply_<版本>_arm64.dmg`。
2. 双击挂载后，将 **Sniply.app** 拖入 **Applications（应用程序）**。
3. 首次启动截图时，根据系统弹窗引导，前往 **系统设置 → 隐私与安全性 → 屏幕录制** 开启 **Sniply** 权限，然后重新触发截图即可。

### Windows（x64 绿色免安装版）
1. 下载 `Sniply_<版本>_windows_x64.zip`。
2. 右键解压到任意目录（例如 `D:\Tools\Sniply\`）。
3. 双击 `Sniply.exe` 运行（程序会在右下角系统托盘常驻，无主窗口）。

> 💡 Windows 版为绿色便携压缩包，无需安装器，不用时直接退出托盘并删除目录即可。

---

## 使用方法

| 操作 | macOS | Windows / Linux |
|---|---|---|
| **全局截图快捷键** | `⇧⌘A` | `Ctrl+Shift+A` |
| **撤销标注** | `⌘Z` | `Ctrl+Z` |
| **重做标注** | `⇧⌘Z` | `Ctrl+Shift+Z` / `Ctrl+Y` |
| **完成并复制到剪贴板** | `Enter` / 双击选区 / 点击「复制到剪贴板 ↵」 | `Enter` / 双击选区 / 点击「复制到剪贴板 ↵」 |
| **取消 / 退出截图** | `Esc` 或右键点击 | `Esc` 或右键点击 |

### 托盘交互
- **左键单击托盘图标**：立即开始截图。
- **右键单击托盘图标**：打开菜单，可选择 **截图**、**屏幕录制设置…**（仅 macOS）或 **退出**。

### 截图与贴图技巧
1. **框选区域**：按住左键拖动即可框选；如果只想截整个屏幕，直接**左键单击**一下画面即可全选当前显示器。
2. **返回重选**：已框选或正在标注时点击**鼠标右键**，会按「取消文字输入 → 退回重选 → 退出截图」逐步回退。
3. **贴到屏幕**：在工具栏点击 **贴到屏幕**，当前截图会变为独立无边框置顶窗口，可随时拖拽摆放位置，按 `Esc` 关闭贴图。
4. **界面语言**：默认简体中文，可通过环境变量 `SNIPLY_LOCALE=en` 切换英文。

---

## 从源码构建与打包

需要 **Rust 1.90+**。

### 运行格式化与测试
```bash
cargo fmt --manifest-path native/Cargo.toml --all -- --check
cargo test --locked --manifest-path native/Cargo.toml --all-targets
cargo clippy --locked --manifest-path native/Cargo.toml --all-targets -- -D warnings
```

### 打包 macOS `.app` 与 `.dmg`
```bash
./scripts/build-native-macos.sh
# 产物位置: native/target/release/bundle/dmg/Sniply_<版本>_arm64.dmg
```

### 打包 Windows 便携 `.zip`（PowerShell）
```powershell
.\scripts\build-native-windows.ps1
# 产物位置: native\target\release\bundle\windows\Sniply_<版本>_windows_x64.zip
```

## 目录说明

```
native/
  assets/               应用图标资源 (icon.png / icon.icns / icon.ico)
  src/
    app/                会话状态机、诊断与本地化
    editor/             标注历史与几何模型
    platform/           macOS (ScreenCaptureKit) / Windows (BitBlt) / Linux 后端
    render/             位图导出与马赛克渲染
    ui/                 CPUI 选区遮罩、工具栏与贴图窗口
scripts/
  build-native-macos.sh     macOS 原生打包脚本
  build-native-windows.ps1  Windows 便携 zip 打包脚本
```
## AI手搓，暂未宣传，有缘自行提BUG

## 友情链接
https://linux.do/latest
使用了十分适合本场景的渲染框架：https://github.com/DEEIX-AI/cpui
## License

MITNC-1.0 (MIT + NO CLAUDE License). See [LICENSE](LICENSE).
