<div align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="56" height="56" alt="InlayLyric" />
  <h1>InlayLyric</h1>
  <p>Windows 直播听歌识曲与任务栏歌词工具 · 看直播时自动识别 BGM 并持续展示同步歌词</p>
  <p>
    <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-2E3138?style=flat-square" alt="Windows 10/11" />
    <img src="https://img.shields.io/badge/Rust-Tauri%202-2E3138?style=flat-square" alt="Rust + Tauri 2" />
    <img src="https://img.shields.io/badge/License-AGPL--3.0-2E3138?style=flat-square" alt="AGPL-3.0" />
  </p>
</div>

<p align="center">
  <img src="assets/preview-taskbar.png" alt="任务栏歌词预览" width="100%" />
</p>

## 功能

- **直播听歌识曲**：看直播时自动识别背景音乐（BGM）并持续同步滚动歌词，换歌后自动跟切；支持网易云、Shazam、QQ 音乐（免 Key）及 ACRCloud / AudD 多源识别。
- **外部播放器联动**：直接同步网易云音乐等外部播放器的歌曲与歌词进度，无需安装播放器插件，切到此模式自动暂停识曲。
- **任务栏歌词条**：提供温润白瓷与黑色玻璃两套风格，自动避让任务栏图标，全屏时自动隐藏；右键可直接切换外观、来源与位置。
- **桌面悬浮歌词**：取自 [cloudy](https://github.com/nya-owo/cloudy)（AGPL-3.0）并优化了换行动效，支持翻译、音译、下句预告、竖排显示与鼠标穿透。
- **字体与歌词源**：内置思源黑体、霞鹜文楷及系统默认字体，支持网易云、QQ 音乐、LRCLIB 多源歌词与本地缓存。

<p align="center">
  <img src="assets/preview-settings.png" alt="设置界面预览" width="100%" />
</p>

## 使用

前往 [Releases](../../releases) 下载最新 Windows 安装包（NSIS `.exe` / MSI `.msi`），或下载免安装单文件 `InlayLyric_<版本>_x64_portable.exe`（需要系统已安装 WebView2 Runtime）。安装后驻留系统托盘：

- **左键点击胶囊**：识曲模式下立即识别；播放器模式下切换播放 / 暂停。
- **右键点击胶囊**：切换黑玻璃 / 白瓷、来源、停靠位置或打开设置。
- **全局快捷键**：默认留空不占用系统快捷键，可在设置页按需录入。

> 安装包未购买代码签名，首次运行如遇 Windows SmartScreen 提示，点击「仍要运行」即可。

## 从源码构建

需要 Rust 工具链、Windows 10/11 SDK 与 WebView2 Runtime。

```powershell
cd src-tauri
cargo test
cargo build --release
```

开发调试时启动并直接打开设置窗：

```powershell
cd src-tauri
cargo run -- --show
```

配置与缓存位于 `%LOCALAPPDATA%\InlayLyric\`（`settings.json`、`cache.db`、`recognize.log`）。

## 许可与致谢

- 许可协议：**AGPL-3.0-only**，详见 [LICENSE](LICENSE)。
- 第三方参考项目与内置字体许可见 [NOTICE.md](NOTICE.md) 和 [ui/fonts/README.md](ui/fonts/README.md)。
- 本项目为第三方开源工具，与各音乐平台无关联，不内置任何账号、Cookie 或付费 API Key。
