# 自动接受对局

一张只有开关的小卡片，一件事：检测到「等待接受」的瞬间自动点接受。

```
╭──────────────────────────────╮
│  自动接受对局        ⬤━○    │
╰──────────────────────────────╯
```

## 下载与运行

[下载 v1.1.0-beta.1 预发行版（Windows 10/11 x64，10.42 MB）](https://github.com/s1oopX/LeagueAutoAccept/releases/download/v1.1.0-beta.1/LeagueAutoAccept.exe)

下载后双击 EXE，即可看到屏幕右下角的开关卡片。运行所需依赖已打包，无需安装 Python。
登录英雄联盟客户端后，打开卡片上的开关，即可在匹配弹出确认窗口时自动接受。

各版本的更新说明和 SHA-256 校验值见 [GitHub Releases](https://github.com/s1oopX/LeagueAutoAccept/releases)。正式版下载见 [Latest](https://github.com/s1oopX/LeagueAutoAccept/releases/latest)。

| 操作 | 效果 |
| --- | --- |
| 点滑钮 | 开 / 关（滑钮变绿 = 开） |
| 点左侧 / 拖动 | 挪位置（左侧 70% 为纯拖动手柄防误触；近屏边缘 14px 自动贴边） |
| 右键卡片 | 直接关闭退出 |

开关状态和位置存在 `%APPDATA%\lcu-auto-accept\config.json`，日志在旁边的 `app.log`。

## 原理

走英雄联盟客户端自带的本地 HTTPS 接口（LCU），和 LeagueAkari 同一套机制：
不注入进程、不读内存、不截屏、不模拟点击，客户端全屏或最小化都有效。

| 用途 | 接口 |
| --- | --- |
| 查是否在等接受 | `GET /lol-matchmaking/v1/ready-check`（404 = 当前没有确认窗口） |
| 接受对局 | `POST /lol-matchmaking/v1/ready-check/accept` |
| 事件推送 | `wss://127.0.0.1:<port>/`（LCU 全量事件流） |

检测分两档，自动切换、无需配置：

- **事件驱动（主路径）**：订阅 LCU 事件流，检测到等待接受的推送时立即处理。连上后先查询当前确认窗口，之后约每 5 秒核对一次。WebSocket 每 15 秒发一次心跳。
- **轮询（兜底）**：WS 不可用时 0.3 秒一探，走 keep-alive 长连接，单次约 1.2ms。
  WS 断开后自动退回轮询，约 30 秒后再试 WS。关闭开关后，后台结束当前连接并等待再次开启。

WS 事件、定期查询和轮询共用同一套接局判据。

防护逻辑：

- **零资源待命**：客户端未运行时（系统进程快照，< 0.2ms）完全不碰磁盘和网络，
  不读历史日志，不拿旧端口盲试。
- **不抢操作**：`playerResponse` 不是空值（自己手点 / 已有人响应）跳过；
  终态（已全员就绪 / 有人拒绝 / 无效）不发请求。
- **接局去重**：接受成功或收到明确拒绝后，锁定当前确认窗口。
  窗口删除、查询返回 404、对局 ID 变化或窗口作废都能解锁。只收到无 ID 的新建事件时，先查询当前窗口。
- **失败处理**：401 触发凭据刷新。接局响应中断或返回临时错误时，先等待约 2 秒，再查询客户端当前状态。仍在等待接受时才重试。
- **凭据直取与热重连**：直接从 `LeagueClientUx` 进程命令行读端口与 Token（0 磁盘 IO），
  客户端重启换端口瞬间无缝切换。
- **换显示器**：位置限制在整个虚拟桌面内，动态适配分辨率与多屏变动，副屏在左侧也能拖过去。

国服客户端的 `lockfile` 常见 0 字节，优先从进程命令行读，权限受限时才回退至 lockfile / 日志。

## 目录

```
lcu-auto-accept/
├── LeagueAutoAccept.exe       ← 成品，双击即用
├── main.pyw                    ← 入口：单实例 → 配置 → 起线程 → 界面
├── leagueauto/
│   ├── common.py               ← 配置 / 日志 / DPI
│   ├── lcu.py                  ← 找凭据、HTTP、WebSocket 帧
│   ├── worker.py               ← 后台线程：WindowState + handle() + WS/轮询
│   ├── win32.py                ← Win32 声明、分层窗口、进程探测、单实例
│   ├── native_window.py        ← 原生窗口和消息循环
│   └── ui.py                   ← 卡片界面
├── tests/test_core.py          ← 单元测试
├── icon.ico / app.spec / build.bat / requirements.txt
└── README.md
```

## 构建

```bat
build.bat
```

产物直接生成在项目根目录，为 `LeagueAutoAccept.exe`。运行时依赖已打包到单个文件中。
调试时直接 `python main.pyw`，能看到报错。

预发行版用 Python 3.12.10、Pillow 12.2.0 和 PyInstaller 6.20.0 构建。复现发布体积时，构建终端的 PATH 只保留构建环境、Python 和 Windows 系统目录，避免收集其他应用目录里的 DLL。

## 测试

```bat
python -m unittest discover -s tests -v
```

测试覆盖 WS 帧、事件解析、凭据发现、开关和确认窗口的状态变化，也验证 GET 可以重试，接局请求响应中断后必须核对当前状态。
