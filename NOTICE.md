# 第三方参考与许可声明

InlayLyric 整体以 **AGPL-3.0-only** 发布（见 `LICENSE`）。下列项目为本项目的实现提供了代码、算法或设计参考：

## cloudy（AGPL-3.0）

- 仓库：https://github.com/nya-owo/cloudy
- 用途：桌面歌词的布局、样式与配色方案取自该项目（`ui/desk.{html,css,js}`），并在此基础上修改优化了并集尺寸换行动效与窗口预分配逻辑。

## NeteaseCloudMusic-Audio-Recognize-Reverse（GPL-3.0）

- 用途：网易云听歌识曲 afp 指纹算法来源（Python 版逐行移植，Rust 版继续移植）。

## SongRec（GPL-3.0+）

- 仓库：https://github.com/marin-m/SongRec
- 用途：Shazam 听歌识曲的指纹算法、签名编码与请求协议来源；移植到 `src-tauri/src/recognize/shazam.rs`，原文件为 `songrec/src/core/fingerprinting/{algorithm,signature_format,communication}.rs`。

## Librezam（AGPL-3.0）

- 仓库：https://github.com/FoxRefire/Librezam
- 用途：QQ 音乐听歌识曲的非官方接口路径、8 kHz PCM 传输格式与响应字段编码参考；Rust 实现在 `src-tauri/src/recognize/qq.rs`，原文件为 `backendModules/tencentGuess.js`。

## Octans（GPL-3.0）

- 仓库：https://github.com/s0ng1v/Octans
- 用途：任务栏歌词条的任务栏窗口定位与 UI 自动化占位区测量思路参考（Rust 重写实现）。

## DeskLyric

- 仓库：https://github.com/GenuisHa/DeskLyric
- 用途：网易云音乐本地日志 `cloudmusic.elog` 的解析思路与事件格式参考。该仓库未提供 LICENSE 文件，本项目未复制其代码，仅根据公开日志格式独立实现 Rust 读取模块。

## 说明

- 本项目为第三方非官方工具，与网易云音乐、QQ 音乐、Shazam、ACRCloud、AudD 等平台无关联。
- 各平台接口为社区逆向或非官方接口，账号、Cookie、API Key 均由使用者自行提供，不随本项目分发。