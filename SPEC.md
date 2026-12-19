# HexHelper — 海克斯大乱斗自用桌面助手技术规格书 (SPEC)

> 本文档为 ZCode 执行开发与验收的唯一架构基准。所有实现必须严格遵循本文档的边界、安全红线与里程碑验收标准。

---

## 1. 项目目标与硬性边界

### 1.1 核心目标
构建一款面向 **《英雄联盟》海克斯大乱斗（ARAM: Mayhem）** 的轻量、跨电脑/多分辨率、零手工维护配置表的自用桌面辅助工具：
- **零手工维护**：彻底不维护手写 `combo_sheets.json`，数据全部来自开源聚合库与官方静态库自动同步。
- **双层决策**：**极速层（~50ms）**用 Wilson 95% 置信下界给出稳健保底胜率；**聪明层（~1.5–2.5s 异步刷新）**通过多协议 LLM 结合精确原文、单卡胜率锚点、已选海克斯与敌方 5 人阵容，输出组合协同、重随建议与变阵出装。
- **跨电脑与多分辨率自适应**：开发机与游戏机分离；打包为绿色便携目录，自适应 1080p / 2K / 4K / 16:10 / 21:9 及不同 Windows DPI 缩放。

### 1.2 安全红线（绝对禁止，验收一票否决）
- 严禁读取或写入游戏进程内存（`ReadProcessMemory` / `WriteProcessMemory`）。
- 严禁向游戏进程注入 DLL / Hook DirectX / 修改任何客户端文件。
- 严禁自动接受对局、自动选英雄、自动点击或模拟游戏输入。
- 允许的交互仅限：
  1. 只读本机 LCU API（读取 `lockfile` 鉴权，仅 GET 请求）；
  2. 只读 Riot 官方局内接口 `https://127.0.0.1:2999/liveclientdata/allgamedata`；
  3. 外部窗口截屏（GDI BitBlt 标题带/整帧，失败时回退 Windows Graphics Capture）与独立透明置顶鼠标穿透悬浮窗。

---

## 2. 技术栈与目录结构

### 2.1 技术选型
- **核心引擎**：Rust (Edition 2021/2024), `tokio`, `reqwest`, `serde`, `serde_json`, `thiserror`, `tracing`
- **桌面壳**：Tauri v2（Rust 后端 + 极轻 TypeScript/HTML 前端，绿色便携运行）
- **多协议 LLM SDK**：以 **`genai`** crate 为核心统一路由（支持 OpenAI Chat、Anthropic Messages、Google Gemini、DeepSeek、Ollama 及任意自定义 `base_url` 中转站），并补齐 **OpenAI Responses API** 协议适配器，确保覆盖市面上全部主流模型协议。
- **局内识别**：`windows` crate（PerMonitorV2 DPI 感知 + Win32 客户区获取）+ GDI BitBlt 标题带截屏（失败回退 WGC）+ `ort`（ONNX Runtime 本地运行轻量 PP-OCRv4/RapidOCR 中文模型，避免依赖游戏机 Windows 系统语言包）。

### 2.2 Cargo Workspace 结构
```text
HexHelper/
├── Cargo.toml                  # Workspace 根配置
├── SPEC.md                     # 本规格书
├── config.example.json         # 配置模板（用户配置保存在 %APPDATA%\HexHelper\，首次使用时复制便携目录旧配置）
├── crates/
│   ├── core/                   # 纯业务逻辑：数据同步、Wilson排序、阵容摘要、多协议LLM、坐标计算
│   ├── lol-api/                # 只读 LCU + 127.0.0.1:2999 + 离线 Fixture 回放源
│   └── capture/                # Windows DPI感知 + GDI/WGC 窗口截屏 + 中心锚点裁剪 + ONNX OCR + 模糊匹配
├── apps/
│   ├── cli/                    # 开发机测试与数据同步 CLI（无需开 LOL 即可全链路验证）
│   └── overlay/                # Tauri v2 源计划双窗口应用：主控台（1080p 基准 780×622，按显示器逻辑高度等比缩放 + 系统托盘 + 单实例）+ 局内永久穿透 HUD（1080×114）
├── scripts/
│   ├── generate-icons.mjs      # 生成 Tauri 应用图标资源
│   └── package-portable.ps1    # 组装绿色便携目录 dist/HexHelper-Portable/（内置 det+rec OCR 与初始胜率库种子，严禁包含 config.local.json / config.json）
├── fixtures/                   # 开发机离线回放样本（多分辨率截图 + allgamedata.json）
└── data/                       # 运行时便携数据目录（与 exe 同级）
```

---

## 3. 核心模块设计规范

### 3.1 数据自动同步（`crates/core/src/data/`）
1. **胜率与三件套源**：拉取开源仓库 `czgreat/aramhex-data`（通过根目录 `latest.json` 获取当前版本指针）：
   - `heroes.json`（全英雄基础胜率、出场率、排名）
   - `hero_augments.json`（全分段 `英雄ID × 海克斯ID → games, wins, win_rate, low_sample`）
   - `bands/top/hero_augments.json` 或 `bands/high/hero_augments.json`（前 5% 高分段胜率）
   - `core_builds.json`（英雄核心三件套）
   - `augments.json`（海克斯 ID、名称、稀有度）
2. **海克斯中文原文、数值与装备字典源**：
   - 从 CommunityDragon 拉取 `zh_cn/v1/cherry-augments.json`、`game/zh_cn/data/menu/en_us/lol.stringtable.json`、`game/maps/modespecificdata/kiwi.bin.json`（及 `cdragon/arena/zh_cn.json` 回退），按官方 `augment_id` 对齐中文效果原文并解析 `DataValues` / 常量计算公式替换 `@Key@` 动态数值，清洗 HTML 与占位符标签；
   - 拉取 `zh_cn/v1/items.json` 保存 `items`（装备 ID → 中文名）与 `item_icons`（装备 ID → CDragon 图标相对路径），并为 `augments` 记录 `icon_path`（优先 `augmentLargeIconPath`），供悬浮窗按需缓存在本地 `data/cache/assets/`；
   - 合并后原子写入本地缓存 `data/cache/knowledge_bundle.json`。
3. **自动静默更新与容错**：应用启动后及每 6 小时后台静默请求轻量 `latest.json`（~200B），仅当远端版本变化时才增量拉取完整胜率库并原子替换；网络失败时保留旧缓存不覆盖，且便携包自带初始 `knowledge_bundle.json` 种子确保开箱即用。

### 3.2 极速层评分引擎（`crates/core/src/ranker.rs`）
禁止使用裸胜率排序，必须使用 **Wilson 95% 置信下界**（$z = 1.96$）：
- 对每张候选卡分别计算全分段 `all_wilson` 与高分段 `top_wilson`。
- 派生标签：
  - `high_elo_gem`: 高分段样本达标且 `top_wilson - all_wilson >= 0.025`
  - `low_sample`: `games < 30` 或源数据标记 `low_sample == true`
  - `trap_warning`: 样本充足（`games >= 50`）且 `all_wilson < hero_base_wr - 0.04`
- 耗时要求：本地内存计算 `< 5ms`。

### 3.3 多协议 LLM 聪明层（`crates/core/src/llm/`）
#### 统一配置 Schema（`config.example.json`）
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
      },
      "openai_responses_example": {
        "protocol": "openai_responses",
        "base_url": "",
        "api_key": "",
        "model": "",
        "max_tokens": 2048,
        "extra_headers": {},
        "reasoning_effort": "low"
      },
      "anthropic_example": {
        "protocol": "anthropic",
        "base_url": "",
        "api_key": "",
        "model": "",
        "max_tokens": 2048,
        "extra_headers": {}
      },
      "gemini_example": {
        "protocol": "gemini",
        "base_url": "",
        "api_key": "",
        "model": "",
        "max_tokens": 2048,
        "extra_headers": {}
      },
      "ollama_local": {
        "protocol": "ollama",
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
- **支持的 `protocol` 枚举（必须全部实现并单测路由/请求组装）**：
  1. `openai_chat`（OpenAI Chat Completions 及所有兼容服务：DeepSeek、火山方舟/豆包、DashScope/通义、智谱、Kimi、硅基流动、OpenRouter、OneAPI/NewAPI 中转站）
  2. `openai_responses`（OpenAI Responses API `/v1/responses`）
  3. `anthropic`（Anthropic Messages API `/v1/messages`，支持自定义 `base_url`）
  4. `gemini`（Google Gemini 原生协议，支持自定义 `base_url`）
  5. `ollama`（本地/局域网无鉴权 Ollama；当 `api_key` 非空时自动附加 `Authorization: Bearer`，原生兼容 Ollama Cloud）
- **实现策略**：优先通过 `genai` crate + `ServiceTargetResolver` 统一调度 `openai_chat` / `anthropic` / `gemini` / `ollama`（并为 `ollama` 非空 `api_key` 显式注入 Bearer 请求头）；对于 `openai_responses` 提供轻量 `reqwest` 适配器，对外统一暴露 `LlmAdvisor` trait。每个 profile 支持可选 `max_tokens`（默认 `2048`，避免思考模型耗尽输出预算）与 `reasoning_effort`（`none` / `low` / `medium` / `high` / `xhigh` / `max`，缺省不传）。桌面端同时提供 5 协议 `/models` 远端模型列表拉取（`models_api.rs`）与可搜索下拉框。
- **零密钥 / 超时静默降级**：未填写 API Key、关闭 AI 建议或模型超时时，前端无缝展示本地大数据统计摘要（`build_local_summary`），不弹报错打断选卡。

#### 防幻觉输入与极简 JSON 输出
- 输入只传结构化上下文（控制 <= 900 tokens）：当前英雄基础信息与三件套、已选海克斯精确原文、3/4 张候选卡精确原文 + Wilson 胜率/场次/警告标记、敌方 5 英雄列表（若有）。
- 强制要求模型返回纯 JSON（支持容错剥离 ```json 围栏），中文字段总计 <= 120 字：
```json
{
  "pick": "推荐海克斯名称",
  "should_reroll": false,
  "synergy": "与已选海克斯的联动点，无明确机制联动写无明显质变",
  "counter_note": "针对敌方阵容的考量",
  "build_shift": "出装变阵或技能绑定提醒",
  "confidence": "高"
}
```

### 3.4 跨电脑 & 多分辨率坐标模型（`crates/capture`）
- 必须使用 **中心锚点 × 高度基准归一化坐标**（绝不写死绝对像素或左上角宽比）：
  - `x = W / 2.0 + dx_norm * H`
  - `y = H / 2.0 + dy_norm * H`
  - `w = w_norm * H`, `h = h_norm * H`
- 支持按分辨率保存覆盖配置 `%APPDATA%\HexHelper\layout\layout_{W}x{H}.json`（首次启动自动迁移便携目录旧的 `data/layout_*.json`），缺失时回退默认比例。
- **外部截屏与零校准本地 `det + rec` OCR**：已学习布局时仅用 GDI BitBlt 截取覆盖 3/4 槽候选的标题带，失败或空白时回退整帧（GDI 失败再回退 WGC）+ PerMonitorV2 DPI 客户区裁剪；OCR 采用 `ort` 加载 PP-OCRv4 中文检测模型（`ch_PP-OCRv4_det_infer.onnx`）与识别模型（`ch_PP-OCRv4_rec_infer.onnx` + 字典，均随绿色便携包预置），自动定位 3/4 张海克斯卡标题并按分辨率自学习缓存布局，支持三选一与 Maestro Jhin 四选一布局按槽位中心距互相推导、失败槽位 OCR 双极性重试并按知识库匹配度在正反色候选中择优，彻底无需用户手工画红框校准。
- **局内全自动守望（`watcher.rs`）**：仅在海克斯大乱斗模式（`supports_augments()`）生效；结合前台窗口门控（切屏自动隐藏 HUD）、标题带双极性对比度门禁（以槽位中位亮度为基准兼容银/金/棱彩亮底暗字，拒绝计分板横贯边缘行，过滤普通战斗画面）、任意升级/阵亡/选卡结束后开启短时高频监听窗口 + 全程低成本心跳 + 限频强制 OCR 兜底、3/4 槽布局自动回退、二次确认与选卡界面消失/换组瞬间的只读鼠标坐标推断已选海克斯；支持 21 级、K/DA 集卡、Pentakill 等额外选卡与连续排队选卡。
- **模糊匹配**：OCR 输出字符串去除空白/标点后，通过编辑距离与包含度匹配 `knowledge_bundle.json` 中候选集合，输出置信度。
- **开发机离线回放**：`GameStateSource` 与 `FrameCapturer` 基于 Trait 抽象，支持通过 `hex-cli replay` 从 `fixtures/` 加载本地 PNG + `allgamedata_sample.json`，开发机不开 LOL 即可端到端调试与测试。

---

## 4. 分阶段里程碑与验收标准

### M1：Workspace + 核心数据同步 + Wilson 排序 + 多协议聪明层 + CLI
- **范围**：`Cargo.toml`、`crates/core`、`apps/cli`、`config.example.json`
- **验收标准**：
  1. `cargo test --workspace` 全部通过（覆盖 Wilson 95% 下界、模糊匹配、5 种 LLM 协议路由与 JSON 解析容错）。
  2. `cargo run -p hex-cli -- sync` 能成功拉取真实 `aramhex-data` + CDragon 中文海克斯原文并落盘 `data/cache/knowledge_bundle.json`。
  3. `cargo run -p hex-cli -- advise --hero 拉克丝 --candidates 无限循环,小丑学院,秘术重拳 --picked 珠光护手 --enemies 赛恩,奥恩,蒙多,大嘴,璐璐` 能瞬间打印极速层 Wilson 排名；配置 Key 后（或用 Mock Server 单测）能正确调用多协议聪明层并输出合法 JSON。

### M2：只读游戏感知 + 多分辨率截图裁剪 + ONNX OCR
- **范围**：`crates/lol-api`、`crates/capture`、`fixtures/`
- **验收标准**：
  1. 静态审查确认零内存读写、零注入、零自动模拟输入。
  2. `lol-api` 实现只读 LCU、`127.0.0.1:2999` 解析与离线 Fixture 回放，单测通过。
  3. `capture` 实现 PerMonitorV2 DPI 感知、中心锚点归一化裁剪与 ONNX OCR 识别链路，开发机通过离线合成/实拍多分辨率图片（1080p / 1440p / 21:9）验证裁剪坐标与匹配正确。

### M3：Tauri v2 绿色便携悬浮窗 + 5 秒红框校准（历史里程碑，部分能力已被 M4 取代）
- **范围**：`apps/overlay`、`scripts/`（及 `crates/core` 热键/建议请求复用、`crates/capture` OCR 下载抽取）
- **验收标准**：
  1. 支持无边框透明、置顶、鼠标穿透切换与可配置全局热键，完成首批 Tauri v2 悬浮窗、5 协议设置页与绿色便携打包闭环（历史实现；当前已改为永久鼠标穿透，仅保留 Ctrl+F5 / F10 两个兜底热键，见 M4）。
  2. `cargo test --workspace`、前端 `pnpm build`、Release 构建与 `scripts/package-portable.ps1` 绿色便携打包全部通过。

### M4（HexHelper 0.1.2）：双窗口架构 + 零校准自动守望 + 源计划机甲主控台
- **0.1.2 变更**：移除属性碎片识别；3/4 选一布局推导与四卡 HUD 动态宽度/居中；双极性门禁与正反色 OCR 候选择优；任意升级/阵亡/选后快速窗口覆盖连续与额外选卡；移除常驻 CSS 动画降低空闲 GPU 占用；F10 手动隐藏与 HUD 显隐状态修复。
- **双窗口 + 系统托盘 + 单实例**：拆分为独立的 `main` 桌面主控台（1080p 基准 `780×622`，启动时按显示器逻辑高度 / 1080 等比缩放并居中，缩放系数夹紧在 `1.0–2.0`（1080p 及以下保持 `780×622` 原尺寸，2K/4K 等比放大）；跨显示器移动或 DPI 变化时在拖动停止 180ms 后按新显示器重新缩放并夹紧在屏幕内，固定尺寸不可拖拽；无边框自定义标题栏，点 × 缩进系统托盘，Named Mutex 防双开）与 `hud` 局内悬浮条（永久 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED`，永不抢焦点、取消 `F9` 穿透热键，仅保留手动强刷识卡与紧急显隐 2 个兜底热键）。
- **窗口 A（`1080×114` 局内全息顶条）**：1080p 基准定位 `(420, 70)`，底边 `184px` 避开游戏 3/4 张海克斯卡顶边与顶部倒计时，按 `s = clientH / 1080` 等比缩放适配 1080p / 2K / 21:9 / 4K 与 Windows DPI；保留 45° 银边切角、`HERO PICK` 星爆激光束、单主角 `S · 首推` 与底栏单行 AI/大数据结论；底板为约 72% 不透明的磨砂玻璃（`backdrop-filter`）叠极淡微网格，3/4 张子卡与 `AI 首推` 胶囊统一为 45° 斜切，不叠加背景图以免干扰游戏画面。
- **窗口 B（1080p 基准 `780×622` 源计划机甲主控台）**：按当前显示器逻辑高度等比缩放（前端 `780×622` 画板 `transform: scale`，跨屏/DPI 变化后自动重算），2K/4K 等比放大、1080p 及以下保持缩放 `1` 以原生清晰渲染；移除红框校准页、离线回放页、已选海克斯编辑器、OCR 下载按钮与 AI 高级滑块/多方案标签；内嵌三套官方源计划原画（**源计划：净化** 薇恩霓虹紫 / **源计划：林** 易橙红 / **源计划：联合** 艾希冰青蓝），支持 `appearance: base-select` 暗黑原生下拉、原生协议名与纯 `reasoning_effort` 参数值，以及按「协议 → 地址 → 密钥 → 模型下拉」流程排列的 5 协议 `/models` 拉取与过滤。
- **验收标准**：`pnpm --dir apps/overlay build`、`cargo test --workspace` 全部通过、Release 构建与 `scripts/package-portable.ps1`（预置 `det+rec+dict` 与初始 `knowledge_bundle.json`，不含 `config.local.json` / `config.json`）全部通过。
