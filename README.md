<p align="center">
  <img src="assets/icon.png" alt="LeagueAutoAccept Icon" width="96" height="96" />
</p>

<h1 align="center">LeagueAutoAccept</h1>

<p align="center">
  适用于 64 位 Windows 系统的《英雄联盟》客户端自动接受对局工具
</p>

<p align="center">
  <a href="https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v2.0.1"><img src="https://img.shields.io/badge/Release-v2.0.1-0D9668?style=flat-square" alt="Release v2.0.1" /></a>
  <a href="https://github.com/s1oopX/LeagueAutoAccept/actions/workflows/ci.yml"><img src="https://github.com/s1oopX/LeagueAutoAccept/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/License-MIT-0D9668?style=flat-square" alt="License MIT" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-1E293B?style=flat-square" alt="Platform Windows x64" />
  <img src="https://img.shields.io/badge/Language-Rust%202021-334155?style=flat-square" alt="Language Rust" />
</p>

---

## 概述

**LeagueAutoAccept** 是一款运行于 64 位 Windows 环境的桌面辅助工具。程序通过《英雄联盟》本地客户端接口（LCU API）监听匹配就绪确认（Ready Check）状态，在功能启用期间自动向本机客户端提交接受对局请求，并提供桌面悬浮窗口用于状态控制与运行指示。

<p align="center">
  <img src="assets/screenshot.png" alt="LeagueAutoAccept 悬浮窗口" width="420" />
</p>

## 版本体系说明

本仓库默认分支（`main`）维护 **v2.x** 原生重构版本，采用 **Rust + Win32 + Direct2D** 实现；早期基于 Python 构建的 **v1.x** 版本源码及发行包作为历史归档，保留在同一仓库的 Git 标签与 Releases 记录中。

| 维度 | v2.x 系列（`main` 分支） | v1.x 系列（[`v1.0.0`](https://github.com/s1oopX/LeagueAutoAccept/tree/v1.0.0) / [`v1.1.0-beta.1`](https://github.com/s1oopX/LeagueAutoAccept/tree/v1.1.0-beta.1)） |
| --- | --- | --- |
| 技术实现 | Rust + Win32 API + Direct2D + DirectWrite + Schannel | Python 3.12 + Tkinter + Pillow（PyInstaller 封装） |
| 分发体积 | 约 407 KB（单文件原生可执行程序） | 10.42 MB ~ 14.50 MB（含内嵌解释器与依赖库） |
| 启动机制 | 原生 PE 映像直接加载，无运行时临时目录解压 | 启动时解压运行时环境至 `%TEMP%` 目录 |
| 窗口界面 | 双层结构无边框分层窗口，含状态指示灯与项目主页入口 | 单行圆角开关悬浮窗 |
| 显示缩放 | 支持 Per-Monitor V2 动态 DPI 跨屏重绘与多显示器边界约束 | 启动时读取系统主缩放比例 |
| 配置兼容 | 沿用 `%APPDATA%\lcu-auto-accept\config.json`，支持平滑升级 | `%APPDATA%\lcu-auto-accept\config.json` |

## 功能特性

- **桌面悬浮控制窗口**：提供自动接局开关与状态指示灯，支持窗口拖拽移动、屏幕工作区边缘吸附及跨显示器 DPI 自适应缩放；窗口不抢占前台焦点，点击开关不会导致正在运行的游戏失去焦点或最小化；底栏内置 `@s1oopX` 标识，点击可在默认浏览器访问项目仓库主页。
- **客户端自动发现与重连**：支持在游戏客户端未启动时先行运行，并在客户端启动、重启或通信端口变更后自动完成凭据重发现与会话恢复。
- **双通道状态监听与校验**：优先通过 WebSocket 实时订阅客户端事件，当推送通道不可用时自动回退至 HTTP 轮询；内置重复提交抑制机制，并在请求异常中断后重新核验对局确认状态以决定是否重试。
- **状态持久化与单实例控制**：退出或状态变更时保存开关状态与窗口坐标，重启后自动恢复；通过系统命名互斥体限制重复启动同一实例。

## 系统要求

- **操作系统**：Windows 10（64 位）或 Windows 11（64 位）
- **运行环境**：无需安装额外运行时组件（直接调用操作系统内置的 Direct2D、DirectWrite 与 Schannel 系统库）

## 下载与校验

从 [GitHub Releases](https://github.com/s1oopX/LeagueAutoAccept/releases) 下载单文件可执行程序 `LeagueAutoAccept.exe`，无需安装即可直接运行。

| 版本 | 状态 | 发行说明 | Windows x64 下载 | 文件大小 |
| --- | --- | --- | --- | --- |
| **v2.0.1** | 当前正式版 | [Release v2.0.1](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v2.0.1) | [LeagueAutoAccept.exe](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v2.0.1/LeagueAutoAccept.exe) | 407.0 KB |
| v2.0.0 | 上一版本 | [Release v2.0.0](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v2.0.0) | [LeagueAutoAccept.exe](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v2.0.0/LeagueAutoAccept.exe) | 406.5 KB |
| v1.1.0-beta.1 | Python 预发布归档 | [Release v1.1.0-beta.1](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v1.1.0-beta.1) | [LeagueAutoAccept.exe](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v1.1.0-beta.1/LeagueAutoAccept.exe) | 10.42 MB |
| v1.0.0 | Python 历史归档 | [Release v1.0.0](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v1.0.0) | [LeagueAutoAccept.exe](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v1.0.0/LeagueAutoAccept.exe) | 14.50 MB |

下载完成后，可在文件所在目录打开 PowerShell 执行以下命令计算文件哈希值，并与对应发行说明核对：

```powershell
Get-FileHash .\LeagueAutoAccept.exe -Algorithm SHA256
```

`v2.0.1` 正式版 `LeagueAutoAccept.exe` 的 SHA-256 校验值如下：

```text
aed4fa5175db5dbd04279f860d6ac91e30cf313a89a92617830ce6f2c716aa55
```

## 使用说明

1. 运行 `LeagueAutoAccept.exe`，桌面将显示悬浮控制窗口。
2. 启动并登录《英雄联盟》客户端，确认悬浮窗口右上角开关处于启用状态。
3. 在游戏客户端正常发起匹配队列，弹出对局就绪确认时程序将自动完成接受操作。

### 交互操作说明

| 操作方式 | 功能说明 |
| --- | --- |
| 左键单击右上角开关 | 启用或暂停自动接受对局 |
| 左键单击右下角 `@s1oopX` | 在系统默认浏览器中打开项目主页 |
| 左键按住窗口空白区域拖动 | 调整窗口屏幕位置（靠近工作区边缘时自动吸附） |
| 右键单击窗口任意位置 | 保存当前窗口坐标并退出程序 |

首次启动时自动接受功能默认处于启用状态；后续启动将自动读取上次保存的开关状态与窗口位置。

## 配置与日志

程序运行期间产生的配置文件与日志统一存储于 `%APPDATA%\lcu-auto-accept` 目录，与 v1.x 版本保持格式兼容：

| 文件名称 | 说明 |
| --- | --- |
| `config.json` | 记录自动接受开关状态（`enabled`）及悬浮窗口屏幕坐标（`x`、`y`），采用临时文件原子替换写入 |
| `app.log` | 记录连接状态变更与异常诊断信息；单文件体积达到 512 KB 时自动轮转为 `app.log.1` |

## 技术架构

1. **客户端凭据发现**：程序优先调用 `NtQueryInformationProcess` 从运行中的 `LeagueClientUx.exe` 进程环境块读取启动命令行参数，提取本地服务端口与认证令牌；当进程内存读取受限时，按序回退检索进程所在目录与注册表安装路径下的 `lockfile` 文件及最新客户端日志头部。
2. **本地加密通信**：基于系统原生 `Schannel` 组件建立针对 `127.0.0.1` 本地回环地址的 TLS 会话（针对本地自签名客户端证书在回环范围内完成握手），优先通过 WebSocket 订阅 `OnJsonApiEvent` 接收 `/lol-matchmaking/v1/ready-check` 状态事件（兼容嵌套 WAMP 消息格式），连接受阻时自动切换为 HTTP Keep-Alive 轮询。
3. **分层窗口渲染**：界面基于 Win32 `UpdateLayeredWindow` 机制配合 `Direct2D` 矢量图形接口与 `DirectWrite` 文本布局引擎进行预乘 Alpha 离屏合成；采用事件驱动按需重绘策略，仅在交互状态变化及过渡动画帧期间执行绘制。

## 源码构建

### 环境要求

- 64 位 Windows 10 / Windows 11
- Git
- Rust 工具链（`stable-x86_64-pc-windows-msvc`，Edition 2021）及 Visual Studio C++ Build Tools

### 获取源码

```bat
git clone https://github.com/s1oopX/LeagueAutoAccept.git
cd LeagueAutoAccept
```

### 静态检查与单元测试

```bat
cargo clippy --all-targets -- -D warnings
cargo test
```

单元测试覆盖命令行与日志凭据解析、HTTP 响应与分块传输解码、WebSocket 帧解析、对局确认状态机转换、单实例互斥控制及图形界面命中测试。其中端到端用例会在本机拉起一个基于系统 `Schannel` 的 TLS/WebSocket 模拟 LCU 服务端（`tests/lcu-mock.p12` 为一次性自签名测试证书），真实走通 TLS 握手、WebSocket 订阅与接受请求提交链路，无需运行游戏客户端。

### 编译发布版本

执行仓库根目录下的构建脚本：

```bat
build.bat
```

或直接使用 Cargo 编译 Release 目标：

```bat
cargo build --release
```

编译生成的单文件可执行程序位于 `target\release\LeagueAutoAccept.exe`（执行 `build.bat` 时会同步复制至仓库根目录）。

### 仓库目录结构

| 路径 | 说明 |
| --- | --- |
| [src/main.rs](src/main.rs) | 程序入口、单实例互斥检查与工作线程生命周期管理 |
| [src/ui.rs](src/ui.rs) | Win32 分层窗口管理、Direct2D / DirectWrite 矢量绘制与输入事件处理 |
| [src/lcu.rs](src/lcu.rs) | LCU 凭据发现、Schannel TLS 封装、HTTP 客户端与 WebSocket 协议实现 |
| [src/worker.rs](src/worker.rs) | 客户端连接调度、事件监听循环、HTTP 轮询回退与对局确认状态机 |
| [src/win32.rs](src/win32.rs) | 进程枚举、进程命令行读取、注册表查询与系统互斥体封装 |
| [src/common.rs](src/common.rs) | 配置文件原子读写、日志轮转输出与高分屏 DPI 感知初始化 |
| [assets/icon.png](assets/icon.png)、[icon.ico](icon.ico) | 项目文档图标与可执行文件内嵌多尺寸应用图标资源 |
| [tests/lcu-mock.p12](tests/lcu-mock.p12) | 端到端测试专用自签名证书与私钥（仅测试用途，请勿用于任何真实环境） |
| [Cargo.toml](Cargo.toml)、[build.rs](build.rs)、[build.bat](build.bat)、[rust-toolchain.toml](rust-toolchain.toml) | 包管理配置、PE 版本/图标资源编译脚本、构建脚本与工具链固定 |
| [.github/workflows](.github/workflows) | GitHub Actions：提交/PR 执行 Clippy、测试与构建校验，推送 `v*` 标签时自动发布 Release |
| [LICENSE](LICENSE) | MIT 许可证 |
| [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) | 随编译产物静态链接的第三方开源依赖声明与许可证文本 |

> 如需查阅归档的 v1.x Python 版本源码，可执行 `git checkout v1.0.0` 检出对应标签。

## 问题反馈与贡献

提交问题报告时，请提供程序版本号、Windows 系统版本、所属游戏区服及复现步骤，并视情况附上脱敏后的 `app.log` 相关日志片段，统一提交至 [GitHub Issues](https://github.com/s1oopX/LeagueAutoAccept/issues)。

提交 Pull Request 前，请确保通过 `cargo clippy --all-targets -- -D warnings` 静态检查与 `cargo test` 全部测试用例，并在说明中简述修改内容与验证方式。

项目维护者：[s1oopX](https://github.com/s1oopX)。

## 免责声明与许可证

本项目为社区独立开发与维护的第三方辅助工具，与游戏开发商及运营商无隶属或授权关系。使用与分发本软件时应遵守所在区服适用的服务条款与第三方软件规范：

- [Riot 第三方应用政策](https://support.riotgames.com/en-us/riot/events/third-party-applications)
- [腾讯游戏许可及服务协议](https://game.qq.com/contract.shtml)

本项目源代码采用 [MIT 许可证](LICENSE) 发布。二进制发行包所集成的第三方开源组件及其许可证文本详见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。
