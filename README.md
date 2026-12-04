# LeagueAutoAccept

LeagueAutoAccept 是一款适用于 64 位 Windows 的《英雄联盟》工具。启用后，它会在匹配成功并弹出确认窗口时自动接受对局。

## 主要功能

- 通过桌面悬浮卡片启用或暂停自动接局，卡片可拖动和贴边。
- 重新启动时恢复上次的开关状态和卡片位置。
- 客户端重启后自动重新连接。

## 下载

下载单文件 `LeagueAutoAccept.exe` 即可运行，无需安装 Python。当前仓库为私有，下载需要具有仓库访问权限的 GitHub 账号。

| 类型 | 发布说明 | Windows x64 下载 |
| --- | --- | --- |
| 正式版 | [v1.0.0](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v1.0.0) | [LeagueAutoAccept.exe（14.50 MB）](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v1.0.0/LeagueAutoAccept.exe) |
| 预发行版 | [v1.1.0-beta.1](https://github.com/s1oopX/LeagueAutoAccept/releases/tag/v1.1.0-beta.1) | [LeagueAutoAccept.exe（10.42 MB）](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v1.1.0-beta.1/LeagueAutoAccept.exe) |

两版均已在 Windows 11 x64 上验证界面操作和本机模拟接局。不同区服及客户端版本的实际对局兼容性仍待验证。

更新记录和 SHA-256 校验值见各版本的发布说明。可在下载目录打开 PowerShell 并运行 `Get-FileHash .\LeagueAutoAccept.exe -Algorithm SHA256` 进行比对。[全部发布记录](https://github.com/s1oopX/LeagueAutoAccept/releases)

## 快速开始

1. 双击运行下载的 `LeagueAutoAccept.exe`。
2. 登录《英雄联盟》客户端，确认桌面悬浮卡片上的开关已启用。
3. 在游戏客户端正常排队匹配。

| 卡片操作 | 效果 |
| --- | --- |
| 单击右侧开关 | 暂停或恢复自动接受 |
| 拖动卡片左侧 | 移动卡片 |
| 右键单击卡片 | 退出工具 |

## 配置与日志

工具将配置和日志保存在 `%APPDATA%\lcu-auto-accept`。

| 文件 | 用途 |
| --- | --- |
| `config.json` | 开关状态和卡片位置 |
| `app.log` | 运行状态和错误记录 |

## 工作原理

工具通过本机的《英雄联盟》客户端接口（LCU）获取匹配确认状态。WebSocket 推送和 HTTP 轮询使用同一套判断逻辑，仅在当前账号仍待确认时发送接受请求。若请求中断，工具会先重新查询确认状态，再决定是否重试。

## 开发指南

以下步骤以默认分支 `main` 为例。准备 Git 和包含 Tcl/Tk 组件的 64 位 Python 3.12，在 Windows 命令提示符中执行。

### 获取源码并安装依赖

```bat
git clone https://github.com/s1oopX/LeagueAutoAccept.git
cd LeagueAutoAccept
python -m venv .venv
call .venv\Scripts\activate.bat
python -m pip install -r requirements.txt
```

### 运行

```bat
python main.pyw
```

### 构建

```bat
build.bat
```

构建脚本使用 PyInstaller 在仓库根目录生成 `LeagueAutoAccept.exe`。

### 测试

```bat
python -m unittest discover -s tests -v
```

测试涵盖客户端连接、事件解析、接局状态变化和失败重试。

### 项目结构

| 路径 | 用途 |
| --- | --- |
| [main.pyw](main.pyw) | 程序入口 |
| [leagueauto/](leagueauto/) | 客户端连接、接局逻辑和桌面界面 |
| [tests/](tests/) | 单元测试 |
| [requirements.txt](requirements.txt) | Python 依赖 |
| [build.bat](build.bat)、[app.spec](app.spec) | 打包脚本及配置 |

## 问题反馈与贡献

报告问题时，请提供工具版本、Windows 版本、游戏区服和复现步骤，可附脱敏后的 `app.log` 片段。问题报告和功能建议可提交到 [GitHub Issues](https://github.com/s1oopX/LeagueAutoAccept/issues)。

提交 Pull Request 前请运行单元测试，并在说明中写明改动目的和验证结果。

项目维护者为 [s1oopX](https://github.com/s1oopX)。

## 许可证

项目许可证尚未发布。随发行包分发的第三方组件及其许可见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。
