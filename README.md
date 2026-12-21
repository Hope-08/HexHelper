# HexHelper

《英雄联盟》海克斯大乱斗（ARAM: Mayhem）的桌面辅助工具，覆盖选英雄、选海克斯与商店出装三个阶段。全部局内悬浮窗均为置顶、鼠标穿透、不抢焦点的纯展示窗口。

Windows 10/11 自用工具，绿色便携运行。只通过本机接口和外部窗口截屏获取信息，不读写游戏内存，不注入客户端，也不代替你操作。

## 界面预览

| 主控台 | 装备 HUD | 海克斯 HUD |
| :---: | :---: | :---: |
| ![主控台](docs/images/console.png) | ![装备 HUD](docs/images/equipment-hud.png) | ![海克斯 HUD](docs/images/hex-hud.png) |

## 功能

- **本地胜率排序**：按 Wilson 95% 置信下界计算候选海克斯的稳健胜率，并标出高分段、低样本和陷阱预警。计算全部在本地完成，毫秒级返回。
- **AI 建议**（可选）：配置任意一种 LLM 协议后，会异步返回已选海克斯的联动建议和针对敌方阵容的提示。不配置、关闭 AI 或请求超时时，只显示本地胜率推荐，不会弹出错误打断选卡；出装信息由装备 HUD 独立展示。
- **自动识别**：只在海克斯大乱斗中运行。截取游戏窗口，用内置 ONNX 模型（PP-OCRv4 det + rec）识别 3/4 张海克斯卡标题，再模糊匹配胜率库。正反色候选按卡库匹配度择优，支持两字卡名单字误识别且候选唯一时的兜底、原始标点区分和长名称前缀截断匹配；会自动记录当前分辨率的布局，无需手工画框校准。同时检测商店是否打开，自动显隐装备 HUD。
- **局内自动守望**：只在海克斯大乱斗模式生效。切出游戏时自动隐藏悬浮窗；标题的双极性对比度门禁兼容银色、金色和棱彩卡片，并过滤战斗画面与计分板。出现升级、阵亡或选卡结束时，会进入短时高频监听，覆盖 21 级、K/DA 集卡、Pentakill 等额外选卡和连续排队选卡；平时保留低成本心跳与兜底 OCR，其他模式不占用资源。
- **四窗口**：
  - **主控台**（`980×600` 全息对局舞台，按显示器分辨率等比缩放并居中）：启动时先隐藏，等前端完成首帧渲染和缩放后再一次性显示，避免白屏闪烁；顶栏为品牌、状态提示与窗口按钮，主区域展示英雄推荐 / 海克斯推荐 / 出装推荐三张门户卡片（每张卡片随自身 HUD 开关高亮，可预览），底部 Dock 收纳数据源切换、数据对比、更新数据、AI 建议与三套外观主题。`数据对比` 页展示双源卡片、对比表、缓存目录与检查更新。已移除三张卡片的详情页。
  - **选人 HUD**（`champ_select_hud`，基准 `340×520`）：仅在海克斯大乱斗（`queueId == 2400` / `KIWI`）选英雄阶段显示，按显示器逻辑高度 / 1080 等比缩放（1080p 为 1.0，1440p 约 1.33），贴靠显示器最左侧并在屏幕内纵向居中，展示当前英雄胜率/排名、Top 3 强化符文预告与备选席 Top 5 相对胜率差（不含重随）。
  - **海克斯 HUD**（窗口 `1080×148`，单行底栏时面板 `1080×114`）：AI 建议最多三行时面板向上扩展，按游戏客户区高度缩放，固定置顶且鼠标穿透。
  - **装备 HUD**（基准 `400×560`）：独立置顶、鼠标穿透、不抢焦点。
- **装备专属 HUD**：通过商店搜索栏固定 UI 的高阈值多尺度模板匹配（完整搜索框 0.78 / 放大镜兜底 0.86）与连续帧同位置确认判断商店是否打开，兼容不同分辨率和 UI 缩放，不依赖场景亮度，也避免战斗画面瞬时 UI 误触发。打开商店时自动显示，关闭时隐藏，也提供预览按钮；界面已移除「常显」和「完整/紧凑」切换，固定使用完整版默认最多 5 套（数据不足时自然显示更少）。完整版展示首推核心路线、最多 4 条备选路线（合计最多 5 套）和单件装备 Top 10（2 列 × 5 行，左列 1–5、右列 6–10 竖排）；只有 3 套数据时，会提示可切换数据源。窗口按游戏客户区高度缩放并贴齐右侧，永久鼠标穿透且不抢焦点。只显示核心路线和单件榜单，不显示金币、价格、已购状态，也不提供自动购买或 NEXT BUY。知识库或腾讯缓存就绪后，会在后台预热装备图标，打开商店时直接读取本地缓存。
- **双源装备数据（HUD 单源展示，主控台数据对比页并排对照）**：
  - **aramhex-data（默认主源 · 前 5% 高分段）**：核心路线先按无序装备集合去重、过滤空路线，再按原始胜率降序取最多 3 套。单件榜读取 `hero_items.json`，过滤场次 `< 3000` 的低样本后按原始胜率降序取 Top 10；不足 10 件时用低样本按 Wilson 95 下界补位并标记。场次 `< 3000` 标「低样本」，底栏显示 `aramhex-data · 前5% · 快照日期`。
  - **腾讯国服（第二源 · 全分段）**：读取官方 `hex_station_*` 公开接口（`hex_station_hero_rank`、`hex_hero_augment_performance`、`hex_station_hero_shoes_core`、`hex_station_hero_equip_perf`），核心路线按胜率降序最多取 5 套，单件榜按成装过滤并取最多 10 件；无场次数据，副指标显示出场率，低占比条目只标注不改变排序。底栏显示 `腾讯国服 · 全分段 · 数据日期`。接口不可用或抓取失败时，缓存保留旧数据，HUD 显示「暂不可用」而非永久停留在同步中；前台按需抓取失败后 60 秒冷却重试，全量同步失败 1 小时后重试。
  - **展示规则**：三套 HUD 均支持统一在 `aramhex-data`（前 5% 高分段）与 **腾讯国服**（全分段）之间切换，一次只显示一个数据源、不混用两源指标；切换由主控台底部 Dock 的数据源段完成，提示文案为 `已切换数据源：<源名>`。两源均按显示胜率降序，低样本/低占比只作标注，不改变顺序。
  - **AI 建议**：底部 Dock 的「AI 建议」弹窗集中配置启用开关、协议、推理强度、接口地址、API 密钥、模型（可拉取）、测试连接与保存，不再提供配置档案与长说明；卡片内不再单独放置 AI 建议开关。
- **原版装备图标**：动态读取 Riot Data Dragon 最新版本号与简体中文 `item.json`，按装备中文名（含简称/旧名别名兜底）映射图标。Rust 端下载并缓存到 `%APPDATA%\HexHelper\item-icons\{版本}\`，前端以内嵌资源加载，离线时复用本地缓存，失败时自动回退为单字占位。图标版权归 Riot Games 所有，仅用于非商业个人展示。
- **大数据更新**：启动后以及每 6 小时在后台检查更新。aramhex-data 先轻量检查 `latest.json`，版本变化或旧缓存缺少装备榜单/排序口径过期时才拉取完整数据并原子替换；腾讯国服同步到 `data/cache/tencent_hex_cache.json`，本地缓存仍在 1 小时有效期内且覆盖全部英雄时，自动检查会跳过重复全量抓取，避免触发接口频控。同步失败保留旧缓存，不完整或解析失败的数据不会覆盖现有缓存；aramhex 致命失败 5 分钟后重试，腾讯致命失败 1 小时后重试，避免反复全量抓取触发接口 WAF。主控台数据对比页同时展示两源状态，「更新数据」会强制刷新腾讯源数据。

## 运行

### 绿色便携版

将打包好的 `HexHelper-Portable` 目录复制到任意电脑，双击 `hex-overlay.exe` 即可。目录里已经包含 OCR 模型、初始胜率库与（若已生成）腾讯缓存种子，启动后会静默检查更新。

游戏显示模式请设为「无边框」或「窗口化」，独占全屏会盖住悬浮窗。

主控台采用 `980×600` 全息对局舞台布局，所有控制都在主控台内，不再使用全局快捷键：

- 标题栏：左侧 HEXHELPER 品牌，右侧显示「建议无边框模式 · 关闭后最小化到托盘」与最小化/最大化/关闭按钮
- 总览顶部：品牌、补丁版本、对局状态与「启用」总开关
- 三张门户卡片：英雄推荐 / 海克斯推荐 / 出装推荐，各自右上角开关控制对应 HUD 显隐；卡片高亮随自身开关状态变化
- 底部 Dock：`aramhex-data / 腾讯国服` 数据源切换、`数据对比` 页入口、`更新数据`、`AI 建议` 弹窗与三套主题圆点；数据对比页提供双源卡片、对比表、缓存目录与检查更新
- `AI 建议` 弹窗：`启用 AI 建议`、`protocol`、`reasoning_effort`、接口地址、密钥、`/models` 模型下拉、测试连接与保存

主控台右上角的 × 会缩进系统托盘继续后台守望；托盘菜单仅保留「打开 HexHelper」与「彻底退出」。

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

桌面端启动后会自动同步腾讯国服装备数据；`hex-cli sync` 仅同步 aramhex-data 并重建 `knowledge_bundle.json`。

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

悬浮窗相关配置位于顶层（均可省略，使用默认值）：

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `item_source` | `"aramhex"` | 装备数据源：`aramhex` 或 `tencent` |
| `card_source` | `"aramhex"` | 海克斯数据源：`aramhex` 或 `tencent` |
| `champ_select_source` | `"aramhex"` | 选人数据源：`aramhex` 或 `tencent` |
| `item_hud_mode` | `"full"` | 装备 HUD 尺寸；界面仅保留完整版，启动时自动归一化为 `full` |
| `item_hud_enabled` | `true` | 装备 HUD 开关 |
| `item_hud_always_show` | `false` | 历史兼容字段；常显开关已移除，启动时归一化为 `false`，随商店显隐 |
| `card_hud_enabled` | `true` | 海克斯 HUD 开关 |
| `champ_select_hud_enabled` | `true` | 选人 HUD 开关 |
| `auto_detect` | `true` | 启用总开关（关闭时同时暂停全部 HUD） |

旧版本配置里的 `hotkeys` 字段会被忽略，全局快捷键已全部移除。

`protocol` 支持五种：

| 协议 | 说明 |
| --- | --- |
| `openai_chat` | OpenAI Chat Completions 及兼容服务（DeepSeek、火山方舟、DashScope、智谱、Kimi、OpenRouter、各类中转站） |
| `openai_responses` | OpenAI Responses API（`/v1/responses`） |
| `anthropic` | Anthropic Messages API（`/v1/messages`） |
| `gemini` | Google Gemini 原生协议 |
| `ollama` | 本地或局域网 Ollama；`api_key` 非空时自动附带 `Authorization: Bearer`，兼容 Ollama Cloud |

每个 profile 还可以设置 `max_tokens`（默认 2048）和 `reasoning_effort`（`none` / `low` / `medium` / `high` / `xhigh` / `max`）。AI 配置弹窗中的模型下拉框会通过对应协议的 `/models` 接口拉取可用模型。

配置文件可能包含 API 密钥，不要提交到仓库或分享给别人。

各分辨率的选卡布局保存在 `%APPDATA%\HexHelper\layout\layout_{W}x{H}.json`，首次启动会自动迁移便携目录旧的 `data/layout_*.json`。Data Dragon 装备映射与图标缓存保存在 `%APPDATA%\HexHelper\item-icons\`（`manifest.json` 与 `{版本}\*.png`），断网时仍可离线使用。知识库与腾讯国服缓存位于便携目录 `data/cache/knowledge_bundle.json` 与 `data/cache/tencent_hex_cache.json`。

## 命令行（hex-cli）

不启动游戏也能在开发机上跑通识卡、匹配和排序：

```bash
# 同步海克斯中文原文、胜率数据、核心三件套和单件装备统计（aramhex-data）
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

打包脚本会复制 Release 可执行文件、`config.example.json`、`data/models/ocr/` 下的三个 OCR 模型文件、一份 `data/cache/knowledge_bundle.json` 种子以及存在的 `data/cache/tencent_hex_cache.json` 种子，并检查输出目录中不含 `config.local.json` / `config.json`；用户配置保存在 `%APPDATA%\HexHelper\`，不随便携目录分发。

## 目录结构

```text
HexHelper/
├── crates/
│   ├── core/        # 数据同步（aramhex + 腾讯国服）、Wilson 排序、阵容摘要、多协议 LLM
│   ├── lol-api/     # 只读 LCU、127.0.0.1:2999、离线 Fixture 回放
│   └── capture/     # DPI 感知截屏、归一化裁剪、ONNX OCR、模糊匹配、商店视觉探测
├── apps/
│   ├── cli/         # hex-cli 命令行工具
│   └── overlay/     # Tauri v2 四窗口桌面应用（主控台 + 选人 HUD + 海克斯 HUD + 装备 HUD）
├── scripts/         # 图标生成与便携打包
├── docs/images/     # README 界面截图
├── fixtures/        # 离线回放样本
├── config.example.json
└── SPEC.md          # 技术规格书
```

## 安全边界

HexHelper 只使用以下只读能力：

- 本机 LCU API（三级只读凭据发现：`LeagueClientUx.exe` 启动参数 → `LeagueClientUx.log` → `lockfile`，仅 GET 请求）
- Riot 官方局内接口 `https://127.0.0.1:2999/liveclientdata/allgamedata`
- 外部窗口截屏（GDI BitBlt 标题带/整帧及商店搜索栏小区域模板探测，失败时回退 Windows Graphics Capture）与置顶透明悬浮窗
- Riot Data Dragon / CommunityDragon 公共静态资源（只读 GET：装备、英雄头像与海克斯字典；图标仅缓存到用户目录 `%APPDATA%\HexHelper\`）
- 腾讯公开静态数据接口（`hex_station_*` 系列，只读 GET、免登录，仅缓存到便携目录 `data/cache/tencent_hex_cache.json`）

不读写游戏进程内存，不注入 DLL 或 Hook DirectX，不修改任何客户端文件，也不自动接受对局、自动选英雄、自动购买装备或模拟游戏输入。

装备图标与静态资源来自 Riot Games 的 Data Dragon，版权归 Riot Games 所有，本项目仅作非商业个人展示用途。本项目为非官方个人工具，与 Riot Games 无关。
