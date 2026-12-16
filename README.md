# LeagueAutoAccept

LeagueAutoAccept 是一款适用于 64 位 Windows 的《英雄联盟》桌面辅助工具。启用后，它会在匹配成功并弹出确认窗口时自动接受对局。

## 版本说明：v2 全新版与 v1 旧版区分

当前默认分支（`main`）为 **v2 全新重构版**，在同一仓库内完成了从 Python 到 **Rust + Win32 + Direct2D** 的底层重写与悬浮界面重设计；早期基于 Python 构建的 **v1 旧版**源码与历史发行包仍完整保留在本仓库的 Git 标签与 Releases 中。

| 对比项 | v2 全新版（`main` 分支） | v1 旧版（[`v1.0.0`](https://github.com/s1oopX/LeagueAutoAccept/tree/v1.0.0) / [`v1.1.0-beta.1`](https://github.com/s1oopX/LeagueAutoAccept/tree/v1.1.0-beta.1)） |
| --- | --- | --- |
| 技术栈 | **Rust + Win32 + Direct2D + DirectWrite + Schannel** | Python 3.12 + Tkinter + Pillow（PyInstaller 打包） |
| 单文件体积 | **约 350 KB** | 10.4 MB ~ 14.5 MB |
| 启动方式 | **原生 PE 直接启动（毫秒级，零临时目录解压）** | 启动时解压运行时至 `%TEMP%` 目录 |
| 界面设计 | **全新双层瓷感悬浮卡片**，含状态呼吸灯与 `@s1oopX` 主页胶囊 | 初代单行纯白极简开关条 |
| 多屏与高分屏 | 支持 **Per-Monitor V2 动态 DPI** 跨屏实时重绘及异形多屏死区防护 | 启动时读取系统级缩放比 |
| 配置兼容性 | **完全兼容**，直接沿用 `%APPDATA%\lcu-auto-accept\config.json` | `%APPDATA%\lcu-auto-accept\config.json` |

## 主要功能

- **桌面双层悬浮卡片**：直观展示自动接局开关与实时状态灯，支持平滑缓动切换、任意位置拖拽、屏幕边缘磁吸贴合及跨显示器自适应缩放。
- **作者与项目直达**：底栏内置可点击的 `@s1oopX` 标识胶囊，单击即可在默认浏览器打开本项目主页。
- **状态记忆与单实例保护**：重新启动时自动恢复上次的开关状态与卡片坐标，内置系统互斥体防止重复运行。
- **自动重连与防误触**：客户端重启或换端口后自动重新发现并建立事件监听；对局确认状态机内置防重锁与异常快照核对。

## 下载

从以下发行版下载单文件 `LeagueAutoAccept.exe`，双击即可运行，无需安装任何额外运行时：

| 版本系列 | 发布说明 | Windows x64 单文件下载 |
| --- | --- | --- |
| **v2 全新版（推荐）** | [v2.0.0](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v2.0.0) | [LeagueAutoAccept.exe（350.5 KB）](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v2.0.0/LeagueAutoAccept.exe) |
| v1 旧版（Python 归档） | [v1.0.0](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v1.0.0) | [LeagueAutoAccept.exe（14.50 MB）](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v1.0.0/LeagueAutoAccept.exe) |

更新记录和 SHA-256 校验值见各版本的发布说明。可在下载目录打开 PowerShell，执行以下命令并与发布页中的校验值比对。[全部发布记录](https://github.com/s1oopX/LeagueAutoAccept/releases)

```powershell
Get-FileHash .\LeagueAutoAccept.exe -Algorithm SHA256
```

## 快速开始

1. 双击运行 `LeagueAutoAccept.exe`。
2. 登录《英雄联盟》客户端，确认桌面悬浮卡片右上角开关处于开启（翠绿）状态。
3. 在游戏客户端正常排队匹配即可。

| 卡片操作 | 效果 |
| --- | --- |
| 单击右上开关 | 暂停或恢复自动接受对局 |
| 单击右下 `@s1oopX` | 在默认浏览器打开项目主页 |
| 左键拖动卡片空白区域 | 移动卡片（靠近屏幕边缘自动磁吸） |
| 右键单击卡片 | 保存位置并退出工具 |

首次运行时自动接受默认启用，后续运行会恢复上次保存的开关状态与位置。

## 配置与日志

v2 全新版与 v1 旧版共用同一配置目录 `%APPDATA%\lcu-auto-accept`，升级替换 `.exe` 无需重新配置：

| 文件 | 用途 |
| --- | --- |
| `config.json` | 保存开关状态（`enabled`）与卡片坐标（`x`, `y`） |
| `app.log` | 记录运行状态与异常日志（超过 512 KB 自动轮转） |

## 工作原理

1. **零磁盘 IO 凭据发现**：优先通过 `NtQueryInformationProcess` 直接从运行中的 `LeagueClientUx.exe` 进程内存读取命令行端口与认证令牌；受限时自动回退至进程目录、注册表安装路径下的 `lockfile` 与最新客户端日志头部。
2. **原生 TLS 与双模通信**：基于 Windows 系统原生 `Schannel` 建立 `127.0.0.1` 自签名证书加密连接，优先通过 WebSocket 订阅 `OnJsonApiEvent`（支持国服 WAMP 嵌套帧展平），不可用时自动降级为 Keep-Alive HTTP 轮询。
3. **零空闲 CPU 分层渲染**：界面基于 `UpdateLayeredWindow` + `Direct2D` 矢量抗锯齿与 `DirectWrite` 原生灰阶字体渲染；仅在 160ms 开关过渡动画期间启用定时器，静止状态下无常驻重绘开销。

## 开发与构建指南

准备 64 位 Windows 环境及 Rust MSVC 工具链（`stable-x86_64-pc-windows-msvc`）：

### 获取源码

```bat
git clone https://github.com/s1oopX/LeagueAutoAccept.git
cd LeagueAutoAccept
```

### 运行测试

```bat
cargo test
```

测试涵盖凭据提取、日志与 `lockfile` 解析、HTTP 重试策略、Chunked Trailer 解析、WebSocket 半帧缓冲、对局窗口生命周期状态机、单实例互斥体及 Direct2D 离屏渲染与命中测试。

### 编译单文件可执行程序

直接双击或执行仓库根目录脚本：

```bat
build.bat
```

或手动执行 Cargo Release 编译：

```bat
cargo build --release
```

编译产物位于 `target\release\LeagueAutoAccept.exe`（`build.bat` 会同步复制一份到仓库根目录）。

### 项目结构

| 路径 | 用途 |
| --- | --- |
| [src/main.rs](src/main.rs) | 程序入口、单实例检查与线程生命周期编排 |
| [src/ui.rs](src/ui.rs) | Win32 分层窗口、Direct2D / DirectWrite 矢量渲染与鼠标交互 |
| [src/lcu.rs](src/lcu.rs) | 客户端凭据发现、Schannel TLS Keep-Alive HTTP 与 WebSocket 协议栈 |
| [src/worker.rs](src/worker.rs) | WebSocket 事件主循环、HTTP 轮询兜底与对局确认状态机 |
| [src/win32.rs](src/win32.rs) | 进程快照、内存命令行读取、注册表查询与系统互斥锁封装 |
| [src/common.rs](src/common.rs) | 原子配置读写、日志轮转与 Per-Monitor V2 DPI 初始化 |
| [Cargo.toml](Cargo.toml)、[build.rs](build.rs)、[build.bat](build.bat) | 依赖配置、PE 图标/版本资源编译与一键打包脚本 |

> 如需查阅 v1 Python 版源码，可检出标签：`git checkout v1.0.0`。

## 问题反馈与贡献

报告问题时，请注明工具版本（v2 / v1）、Windows 版本、游戏区服及复现步骤，可附脱敏后的 `app.log` 片段，提交至 [GitHub Issues](https://github.com/s1oopX/LeagueAutoAccept/issues)。

提交 Pull Request 前请确保 `cargo clippy --all-targets -- -D warnings` 与 `cargo test` 全部通过。

项目维护者为 [s1oopX](https://github.com/s1oopX)。

## 项目声明

本项目为社区独立维护的第三方工具，官方授权状态尚未核实。使用及分发应遵守对应区服的服务协议和第三方应用政策。[Riot 第三方应用政策](https://support.riotgames.com/en-us/riot/events/third-party-applications) · [腾讯游戏许可及服务协议](https://game.qq.com/contract.shtml)

## 许可证

项目许可证尚未发布。随发行包静态链接的第三方开源组件及其许可证声明见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。
