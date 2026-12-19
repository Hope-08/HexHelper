# HexHelper

《英雄联盟》海克斯大乱斗（ARAM: Mayhem）的桌面选卡助手。弹出海克斯选卡（三选一或四选一）时，在游戏画面上方显示候选卡的胜率排行和可选的 AI 建议。

Windows 10/11 自用工具，绿色便携运行。只读本机接口和外部窗口截屏，不读写游戏内存，不注入客户端，也不代替你操作。

## 功能

- **本地胜率排序**：用 Wilson 95% 置信下界计算当前候选卡的稳健胜率，附带高分段、低样本和陷阱预警标记。纯本地计算，毫秒级返回。
- **AI 建议**（可选）：填写任意一种 LLM 协议后，异步返回与已选海克斯的联动、敌方阵容针对和出装变阵建议。不配置、关闭 AI 或请求超时时只展示本地数据摘要，不弹错误打断选卡。
- **自动识卡**：截取游戏窗口，用内置 ONNX 模型（PP-OCRv4 det + rec）识别 3/4 张卡标题并模糊匹配胜率库，正反色候选按卡库匹配度择优，自动记录当前分辨率的布局，无需手工画框校准。
- **局内自动守望**：只在海克斯大乱斗模式生效。切出游戏自动隐藏悬浮条；标题带双极性对比度门禁兼容银色/金色/棱彩卡片并过滤战斗与计分板，任意升级、阵亡或选卡结束后开启短时高频监听，覆盖 21 级、K/DA 集卡、Pentakill 等额外选卡与连续排队选卡；全程保留低成本心跳与兜底 OCR，其他模式不占用资源。
- **双窗口**：主控台（1080p 基准 780×622）负责配置和英雄信息，按所在显示器分辨率等比缩放并居中，跨屏移动时自动适配；局内悬浮顶条（1080p 基准 1080×114）按游戏客户区高度缩放、固定置顶且鼠标穿透，不会抢走游戏焦点。
- **大数据更新**：启动后和每 6 小时轻量检查 aramhex-data 是否有新版本，有变化才拉取完整数据并原子替换；断网时沿用旧缓存。

## 运行

### 绿色便携版

将打包好的 `HexHelper-Portable` 目录复制到任意电脑，双击 `hex-overlay.exe` 即可。目录里已经包含 OCR 模型和初始胜率库，启动后会静默检查更新。

游戏显示模式请设为「无边框」或「窗口化」，独占全屏会盖住悬浮条。

默认热键：

- `Ctrl+F5`：手动重新识卡
- `F10`：隐藏或显示悬浮条

主控台右上角的 × 会缩进系统托盘继续后台守望，右键托盘图标可以重新打开主界面或退出。

### 从源码运行

需要 Rust 工具链、Node.js 和 pnpm。

```bash
pnpm --dir apps/overlay install
cargo build --workspace

# 开发模式启动桌面端
pnpm --dir apps/overlay tauri dev
```

首次使用可以先同步数据：

```bash
cargo run -p hex-cli -- sync
```

## 配置

配置文件保存在用户目录 `%APPDATA%\HexHelper\`：优先读取 `config.local.json`，其次 `config.json`，都没有时使用内置默认模板（与 `config.example.json` 相同）。界面里的设置写入 `config.local.json`（若已存在）或 `config.json`，不会修改模板文件。首次启动时会把便携目录中旧的 `config.json` / `config.local.json` 自动复制到该目录，重新打包或升级不会丢失配置。

`llm` 部分的结构：

```json
{
  "llm": {
    "enabled": true,
    "active_profile": "default",
    "timeout_ms": 15000,
    "profiles": {
      "default": {
        "protocol": "openai_chat",
        "base_url": "",
        "api_key": "",
        "model": "",
        "max_tokens": 2048,
        "extra_headers": {}
      }
    }
  }
}
```

内置模板的 `base_url` 和 `model` 默认留空，按自己的服务填写；`api_key` 默认留空。

`protocol` 支持五种：

| 协议 | 说明 |
| --- | --- |
| `openai_chat` | OpenAI Chat Completions 及兼容服务（DeepSeek、火山方舟、DashScope、智谱、Kimi、OpenRouter、各类中转站） |
| `openai_responses` | OpenAI Responses API（`/v1/responses`） |
| `anthropic` | Anthropic Messages API（`/v1/messages`） |
| `gemini` | Google Gemini 原生协议 |
| `ollama` | 本地或局域网 Ollama；`api_key` 非空时自动附带 `Authorization: Bearer`，兼容 Ollama Cloud |

每个 profile 还可以设置 `max_tokens`（默认 2048）和 `reasoning_effort`（`none` / `low` / `medium` / `high` / `xhigh` / `max`）。主控台的模型下拉框会通过对应协议的 `/models` 接口拉取可用模型。

配置文件可能包含 API 密钥，不要提交到仓库或分享给别人。

各分辨率的选卡布局保存在 `%APPDATA%\HexHelper\layout\layout_{W}x{H}.json`，首次启动会自动迁移便携目录旧的 `data/layout_*.json`。

## 命令行（hex-cli）

不启动游戏也能在开发机上跑通识卡、匹配和排序：

```bash
# 同步海克斯中文原文、胜率数据和核心三件套
cargo run -p hex-cli -- sync

# 只跑本地胜率排序
cargo run -p hex-cli -- advise --hero 拉克丝 --candidates 无限循环,小丑学院,秘术重拳 --no-llm

# 带上已选海克斯和敌方阵容，调用配置好的 LLM
cargo run -p hex-cli -- advise --hero 拉克丝 --candidates 无限循环,小丑学院,秘术重拳 --picked 珠光护手 --enemies 赛恩,奥恩,蒙多,大嘴,璐璐

# 下载 ONNX OCR 模型到 data/models/ocr/
cargo run -p hex-cli -- download-ocr

# 用 fixtures 里的截图和样例数据离线回放
cargo run -p hex-cli -- replay --image fixtures/sample_1080p.png --match-json fixtures/allgamedata_sample.json --no-llm

# 生成模拟的 3/4 选一截图
cargo run -p hex-cli -- gen-fixtures --out-dir fixtures
```

## 开发与验证

```bash
# Rust 测试
cargo test --workspace

# 前端类型检查与构建
pnpm --dir apps/overlay build

# Release 构建
cargo build --release -p hex-overlay

# 打包绿色便携目录 dist/HexHelper-Portable/
powershell -ExecutionPolicy Bypass -File scripts/package-portable.ps1
```

打包脚本会复制 Release 可执行文件、`config.example.json`、`data/models/ocr/` 下的三个 OCR 模型文件和一份 `data/cache/knowledge_bundle.json` 种子，并检查输出目录中不含 `config.local.json` / `config.json`；用户配置保存在 `%APPDATA%\HexHelper\`，不随便携目录分发。

## 目录结构

```text
HexHelper/
├── crates/
│   ├── core/        # 数据同步、Wilson 排序、阵容摘要、多协议 LLM
│   ├── lol-api/     # 只读 LCU、127.0.0.1:2999、离线 Fixture 回放
│   └── capture/     # DPI 感知截屏、归一化裁剪、ONNX OCR、模糊匹配
├── apps/
│   ├── cli/         # hex-cli 命令行工具
│   └── overlay/     # Tauri v2 双窗口桌面应用
├── scripts/         # 图标生成与便携打包
├── fixtures/        # 离线回放样本
├── config.example.json
└── SPEC.md          # 技术规格书
```

## 安全边界

HexHelper 只使用以下只读能力：

- 本机 LCU API（读取 `lockfile` 鉴权，仅 GET 请求）
- Riot 官方局内接口 `https://127.0.0.1:2999/liveclientdata/allgamedata`
- 外部窗口截屏（GDI BitBlt 标题带/整帧，失败时回退 Windows Graphics Capture）与置顶透明悬浮窗

不读写游戏进程内存，不注入 DLL 或 Hook DirectX，不修改任何客户端文件，也不自动接受对局、自动选英雄或模拟游戏输入。

本项目为非官方个人工具，与 Riot Games 无关。
