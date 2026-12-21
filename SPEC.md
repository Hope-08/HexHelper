# HexHelper — 海克斯大乱斗自用桌面助手技术规格书 (SPEC)

> 本文档为 ZCode 执行开发与验收的唯一架构基准。所有实现必须严格遵循本文档的边界、安全红线与里程碑验收标准。

---

## 1. 项目目标与硬性边界

### 1.1 核心目标
构建一款面向 **《英雄联盟》海克斯大乱斗（ARAM: Mayhem）** 的轻量、跨电脑/多分辨率、零手工维护配置表的自用桌面辅助工具：
- **零手工维护**：彻底不维护手写 `combo_sheets.json`，数据全部来自开源聚合库与官方静态库自动同步。
- **双层决策**：**极速层（~50ms）**用 Wilson 95% 置信下界给出稳健保底胜率；**聪明层（~1.5–2.5s 异步刷新）**通过多协议 LLM 结合精确原文、单卡胜率锚点、已选海克斯与敌方 5 人阵容，输出组合协同与重随建议（出装由装备专属 HUD 独立负责）。
- **跨电脑与多分辨率自适应**：开发机与游戏机分离；打包为绿色便携目录，自适应 1080p / 2K / 4K / 16:10 / 21:9 及不同 Windows DPI 缩放。

### 1.2 安全红线（绝对禁止，验收一票否决）
- 严禁读取或写入游戏进程内存（`ReadProcessMemory` / `WriteProcessMemory`）。
- 严禁向游戏进程注入 DLL / Hook DirectX / 修改任何客户端文件。
- 严禁自动接受对局、自动选英雄、自动点击或模拟游戏输入。
- 允许的交互仅限：
  1. 只读本机 LCU API（读取 `lockfile` 鉴权，仅 GET 请求）；
  2. 只读 Riot 官方局内接口 `https://127.0.0.1:2999/liveclientdata/allgamedata`；
  3. 外部窗口截屏（GDI BitBlt 标题带/整帧及商店搜索栏小区域模板探测，失败时回退 Windows Graphics Capture）与独立透明置顶鼠标穿透悬浮窗（海克斯 HUD 与装备 HUD 均不拦截鼠标、不抢焦点）；
  4. Riot Data Dragon / CommunityDragon 公共静态资源只读 GET（`versions.json` / `zh_CN/item.json` / 装备图标 PNG / 海克斯与物品字典等；图标仅缓存到用户目录 `%APPDATA%\HexHelper\item-icons\`，不修改客户端文件）；
  5. 腾讯公开静态数据接口只读 GET（`https://mlol.qt.qq.com/go/battle_info/odp_proxy/hex_station_*` 系列，请求头携带 `Referer: https://101.qq.com/`；仅缓存到便携目录 `data/cache/tencent_hex_cache.json`，不修改客户端文件）。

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
│   └── overlay/                # Tauri v2 四窗口应用：主控台（980×600 全息对局舞台 + 系统托盘 + 单实例，首帧渲染后显示）+ 选人 HUD（340×520，按显示器分辨率缩放并贴靠最左侧）+ 局内永久穿透海克斯 HUD（窗口 1080×148，面板 114–147 向上扩展）+ 装备专属 HUD（固定完整 400×560，统一双源与 Data Dragon 原生图标本地缓存）
├── scripts/
│   ├── generate-icons.mjs      # 生成 Tauri 应用图标资源
│   └── package-portable.ps1    # 组装绿色便携目录 dist/HexHelper-Portable/（内置 det+rec OCR、初始胜率库与存在的腾讯缓存种子，严禁包含 config.local.json / config.json）
├── fixtures/                   # 开发机离线回放样本（多分辨率截图 + allgamedata.json）
└── data/                       # 运行时便携数据目录（与 exe 同级）
```

---

## 3. 核心模块设计规范

### 3.1 数据自动同步（`crates/core/src/data/`）
1. **aramhex-data 主数据源（默认装备源 + 海克斯选卡数据）**：拉取开源仓库 `czgreat/aramhex-data`（通过根目录 `latest.json` 获取当前版本指针）：
   - `heroes.json`（全英雄基础胜率、出场率、排名）
   - `hero_augments.json`（全分段 `英雄ID × 海克斯ID → games, wins, win_rate, low_sample`）
   - `bands/top/hero_augments.json` 或 `bands/high/hero_augments.json`（前 5% 高分段胜率）
   - `core_builds.json`（英雄核心路线）：清理空 items → 按无序装备集合去重（保留有效胜率高者，同胜率保留 games 高者）→ 按有效胜率降序、games 降序、集合 key 升序 → 每英雄最多 3 套；写入 bundle 的 `core_builds`
   - `hero_items.json`（英雄 × 单件装备 `games / wins / win_rate / low_sample`）：过滤 `games == 0` 与缺失名称；基于完整 20+ 单件样本，主池过滤 `games < 3000`（或源 `low_sample`）后按原始胜率降序、games 降序、item_id 升序取 Top 10；不足 10 件时用低样本按 Wilson 95% 置信下界降序、games 降序、item_id 升序补位并保留 `low_sample=true`；写入 bundle 的 `hero_top_items`，`ITEM_LOW_SAMPLE_GAMES = 3000`
   - `augments.json`（海克斯 ID、名称、稀有度）
2. **海克斯中文原文、数值与装备字典源**：
   - 从 CommunityDragon 拉取 `zh_cn/v1/cherry-augments.json`、`game/zh_cn/data/menu/en_us/lol.stringtable.json`、`game/maps/modespecificdata/kiwi.bin.json`（及 `cdragon/arena/zh_cn.json` 回退），按官方 `augment_id` 对齐中文效果原文并解析 `DataValues` / 常量计算公式替换 `@Key@` 动态数值，清洗 HTML 与占位符标签；
   - 拉取 `zh_cn/v1/items.json` 保存 `items`（装备 ID → 中文名）与 `item_icons`（装备 ID → CDragon 图标相对路径），并为 `augments` 记录 `icon_path`（优先 `augmentLargeIconPath`），供悬浮窗按需缓存在本地 `data/cache/assets/`；`items` 同时作为腾讯源装备名解析的第一优先级字典；
   - 合并后原子写入本地缓存 `data/cache/knowledge_bundle.json`，并在 `meta.item_ranking_version` 写入榜单口径版本（当前 `ITEM_RANKING_VERSION = 1`）。
3. **aramhex-data 自动静默更新与容错**：应用启动后及每 6 小时后台静默请求轻量 `latest.json`（~200B），仅当远端版本变化时才增量拉取完整胜率库并原子替换；若本地缓存缺少 `hero_top_items` 或 `meta.item_ranking_version < ITEM_RANKING_VERSION`（旧缓存/旧排序口径），即使 patch/seq 未变化也会触发一次重建同步；网络失败时保留旧缓存不覆盖，且便携包自带初始 `knowledge_bundle.json` 种子确保开箱即用。
4. **腾讯国服数据源（旧版 `crates/core/src/data/tencent.rs` 保留兼容解析；现行装备/海克斯/选人统一使用 `crates/core/src/data/tencent_hex.rs` 的 `hex_station_*` 接口与 `data/cache/tencent_hex_cache.json`，见 M5）**：
   - 接口：`https://mlol.qt.qq.com/go/battle_info/odp_proxy/fuwen_hero_rank?championid=<英雄ID>`，请求头 `Referer: https://101.qq.com/`；响应顶层 `{code:0, data:{_fieldValues:{R15318:"<JSON字符串>"}}}`；解析 `R15318` 得到 `dtstatdate`（8 位日期数字转为 `YYYY-MM-DD`）、`itemcore_json`（键 `"1".."10"`，值 `{itemcore:"id&id&id", winrate, showrate}` 万分比）与 `itemone_json`（键 `"1".."20"`，值 `{itemone:"id", winrate, showrate}` 万分比）；兼容嵌入对象/字符串两种形式；`code != 0`、字段缺失、空数据或日期非法视为抓取失败，不覆盖旧缓存。
   - 归一化（核心路线）：按 `showrate` 降序（同值按 `winrate` 降序、原始序号升序）后按无序装备集合去重，保留 `showrate` 最高变体的原始购买顺序；硬过滤 `showrate >= 100bp`（1.00%）；再按 `winrate` 降序、`showrate` 降序、集合 key 升序取最多 5 条（`TENCENT_CORE_TOP_N`）；`showrate < 200bp`（2.00%）标 `low_share`。胜率/占比由万分比转换为 0–1 小数。
   - 归一化（单件装备）：20 件按 `showrate` 降序去重（保留最高 `showrate` 变体）→ 过滤 `showrate >= 100bp` → 按 `winrate` 降序、`showrate` 降序、`item_id` 升序取 Top 10（`TENCENT_ITEM_TOP_N`）；`showrate < 200bp` 标 `low_share`。
   - 抓取与缓存：并发 5（`TENCENT_FETCH_CONCURRENCY`）、单请求超时 20s；全量同步抓取全部 bundle 英雄，成功英雄合并写入 `data/cache/tencent_items.json`（`schema_version=1`，`data_date` 取成功英雄最新日期，`fetched_at` 为 UTC RFC3339），失败英雄保留旧条目；自动同步（启动/6 小时/失败重试）时若缓存文件仍在 1 小时新鲜窗口内且覆盖全部 bundle 英雄则跳过网络抓取并清除错误态；主控台手动「检查更新」使用 force 强制刷新腾讯源（aramhex 仍只做轻量 `latest.json` 检查）。全部英雄抓取失败（无论本地是否已有旧缓存）视为致命失败：保留旧缓存不覆盖并返回错误，不伪装成“已更新”；仅部分英雄失败只记录消息与日志，不写入全局错误态（避免触发全量重试风暴）；bundle 缺失、全部英雄抓取失败、保存缓存失败写入 `tencent_error` 并 1 小时后重试（避免旧缓存场景下 5 分钟一次的全量抓取持续触发腾讯 WAF），正常每 6 小时刷新；aramhex 自身失败仍 5 分钟后重试。运行时当前英雄缓存缺失触发单英雄按需补抓（同一英雄防重、全量同步中跳过），写入时持锁合并最新缓存，避免并发单抓互相覆盖；单英雄失败写入 `tencent_error` 供 HUD 显示「暂不可用」，按 60 秒冷却重试，成功后清除。
   - 名称解析：优先 `bundle.items`，其次静态兜底表 `2530 歌之权冠 / 3097 岚切 / 3121 末日寒冬`，未知 ID 返回 `#<id>` 不丢弃。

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
- **顶层 HUD 配置字段（缺省使用默认值）**：`item_source`（`aramhex` / `tencent`，默认 `aramhex`）、`item_hud_mode`（`full` / `compact`，默认 `full`）、`item_hud_enabled`（默认 `true`）、`item_hud_always_show`（默认 `false`）、`card_hud_enabled`（默认 `true`）、`auto_detect`（默认 `true`）。旧配置中的 `hotkeys` 字段忽略（全局快捷键已全部移除）。
- **支持的 `protocol` 枚举（必须全部实现并单测路由/请求组装）**：
  1. `openai_chat`（OpenAI Chat Completions 及所有兼容服务：DeepSeek、火山方舟/豆包、DashScope/通义、智谱、Kimi、硅基流动、OpenRouter、OneAPI/NewAPI 中转站）
  2. `openai_responses`（OpenAI Responses API `/v1/responses`）
  3. `anthropic`（Anthropic Messages API `/v1/messages`，支持自定义 `base_url`）
  4. `gemini`（Google Gemini 原生协议，支持自定义 `base_url`）
  5. `ollama`（本地/局域网无鉴权 Ollama；当 `api_key` 非空时自动附加 `Authorization: Bearer`，原生兼容 Ollama Cloud）
- **实现策略**：优先通过 `genai` crate + `ServiceTargetResolver` 统一调度 `openai_chat` / `anthropic` / `gemini` / `ollama`（并为 `ollama` 非空 `api_key` 显式注入 Bearer 请求头）；对于 `openai_responses` 提供轻量 `reqwest` 适配器，对外统一暴露 `LlmAdvisor` trait。每个 profile 支持可选 `max_tokens`（默认 `2048`，避免思考模型耗尽输出预算）与 `reasoning_effort`（`none` / `low` / `medium` / `high` / `xhigh` / `max`，缺省不传）。桌面端同时提供 5 协议 `/models` 远端模型列表拉取（`models_api.rs`）与可搜索下拉框。
- **零密钥 / 超时静默降级**：未填写 API Key、关闭 AI 建议或模型超时时，前端无缝展示本地胜率推荐（`build_local_summary`），不弹报错打断选卡。

#### 防幻觉输入与极简 JSON 输出
- 输入只传结构化上下文（控制 <= 900 tokens）：当前英雄基础信息、已选海克斯精确原文、3/4 张候选卡精确原文 + Wilson 胜率/场次/警告标记、敌方 5 英雄列表（若有）；不传核心三件套，不要求模型输出出装建议。
- 强制要求模型返回纯 JSON（支持容错剥离 ```json 围栏，兼容忽略旧版多余字段），`synergy` / `counter_note` 中文字段合计 <= 120 字：
```json
{
  "pick": "推荐海克斯名称",
  "should_reroll": false,
  "synergy": "与已选海克斯的联动点，无明确机制联动写无明显质变",
  "counter_note": "针对敌方阵容的考量",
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
- **商店视觉门禁与装备 HUD（`crates/capture/src/shop.rs`、`watcher.rs`、`service.rs`）**：官方接口不提供商店开关，使用外部窗口 GDI 截取商店搜索栏小窗口（按客户区高度缩放、以屏幕中心定位，2560×1440 下约 1036×166），归一化为 256×41 灰度图后对商店独有的「搜索框左缘 + 放大镜 + 占位文字」内嵌模板做多尺度（0.75–1.30）与带偏移归一化互相关匹配，另设「放大镜」兜底模板兼容用户输入搜索词；主模板阈值 0.78、兜底模板阈值 0.86，连续 3 次命中且相邻帧尺度/位置落在同一搜索框几何内（尺度差 ≤ 0.026、位置差 ≤ 3px）才确认打开，连续 2 次未命中确认关闭，避免战斗画面高亮 UI 在不同位置累计误判，替代易受暗色地形/阵亡灰屏/选卡界面影响的亮度启发式；商店打开、首次命中确认及 OCR 退避期间按 120ms 间隔轻量轮询商店区域，保证显隐响应且不被选卡 OCR 退避阻塞；不触发选卡 `AnalysisGate`、不干扰海克斯 HUD。当商店打开时，按当前 `LiveMatchContext.hero` 与当前数据源生成并发布装备 HUD payload；关闭商店、切屏、暂停自动识别、离开对局或新对局时隐藏/清空。常显开关与紧凑尺寸已从界面移除，启动配置归一化为完整版、非常显。已移除全部全局快捷键，所有控制集中在主控台总览三张门户卡片、底部 Dock 与数据对比页（三套 HUD 开关、AI 建议弹窗入口、数据源切换、数据对比、更新数据、外观主题与各 HUD 预览），托盘仅保留「打开 HexHelper / 彻底退出」。
  - **双源展示契约**：装备 HUD 一次只展示一个数据源、指标不混用；`aramhex-data` 显示前 5% 高分段核心路线（最多 3 套，games 场次，`games < 3000` 低样本）与单件 Top 10（场次，低样本标记），底栏 `aramhex-data · 前5% · 快照日期`；`腾讯国服` 显示全分段核心路线（最多 5 套，无场次，副指标为出场率 = show_rate，`showrate < 2%` 低占比）与单件 Top 10（出场率、低占比），底栏 `腾讯国服 · 全分段 · 数据日期`；腾讯缓存缺当前英雄时返回「同步中」payload 并后台单抓补全；单抓失败后按 60 秒冷却重试并写入错误态，payload 标记 `unavailable`，HUD 显示「暂不可用」并提示稍后自动重试或切回 aramhex-data，避免永久卡在同步中。主控台数据对比页读取最近对局英雄（离开对局保留），并排展示两源 payload（支持加载/错误/无英雄状态）。
  - **尺寸与交互**：界面固定使用完整版基准 `400×560`（`compact` 仅保留为历史配置兼容，启动时归一化为 `full`），首推 + 最多 4 条备选（总最多 5 套，数据不足时自然减少）+ 单件 Top 10，仅 3 套时显示切换腾讯源的提示行。按 `clientH / 1080` 缩放并贴齐客户区右侧（顶部 18%，夹紧客户区；超窄屏按宽度收窄），透明安全边距 8px；支持标准/稀疏/低样本/同步中/暂不可用状态与三套主题。主控台预览按钮展示当前源示例数据 3.8 秒，预览期间 watcher 不得因游戏非前台而隐藏；预览结束/被真实数据或隐藏命令取消后，若场景需要则自动恢复真实 payload。只读展示，不解析或控制金币、价格、已购状态，不自动购买。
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
  1. 支持无边框透明、置顶、鼠标穿透切换与可配置全局热键，完成首批 Tauri v2 悬浮窗、5 协议设置页与绿色便携打包闭环（历史实现；当前已改为永久鼠标穿透并全部移除全局快捷键，所有控制集中在主控台，见 M4）。
  2. `cargo test --workspace`、前端 `pnpm build`、Release 构建与 `scripts/package-portable.ps1` 绿色便携打包全部通过。

### M4（HexHelper 0.1.2–0.1.3）：三窗口架构 + 双源装备 HUD + 零校准自动守望 + 源计划机甲主控台
- **0.1.2–0.1.3 变更**：移除属性碎片识别；3/4 选一布局推导与四卡 HUD 动态宽度/居中；双极性门禁与正反色 OCR 候选择优；任意升级/阵亡/选后快速窗口覆盖连续与额外选卡；移除常驻 CSS 动画降低空闲 GPU 占用；新增装备专属 HUD 并接入 Data Dragon 原版装备图标与本地离线缓存；随后升级为双源装备数据（aramhex-data 默认主源 + 腾讯国服第二源）、完整/紧凑双尺寸、主控台「悬浮窗控制」与「双源对照」，并移除全部全局快捷键（`Ctrl+F5` / `F10` / `F9`）。
- **三窗口 + 系统托盘 + 单实例**：拆分为独立的 `main` 桌面主控台（1080p 基准 `780×622`，启动时按显示器逻辑高度 / 1080 等比缩放并居中，缩放系数夹紧在 `1.0–2.0`（1080p 及以下保持 `780×622` 原尺寸，2K/4K 等比放大）；跨显示器移动或 DPI 变化时在拖动停止 180ms 后按新显示器重新缩放并夹紧在屏幕内，固定尺寸不可拖拽；无边框自定义标题栏，点 × 缩进系统托盘，Named Mutex 防双开；顶部为品牌/状态与「启用」总开关，左栏「海克斯 HUD」卡片集中管理海克斯 HUD 开关、预览海克斯 HUD 并内嵌「AI 建议」状态卡与配置入口，右栏「装备 HUD」卡片管理装备 HUD 开关、始终显示、数据源、尺寸、预览与双源对照，底部「大数据更新」并排显示两源状态与手动检查更新，最下方「外观主题」横条切换三套主题）、`hud` 局内选卡悬浮条（永久 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED`，永不抢焦点，无快捷键）与 `item-hud` 装备专属 HUD（独立窗口，永久鼠标穿透、不抢焦点；主控台提供预览与全部控制）。系统托盘仅保留「打开 HexHelper」与「彻底退出」，不注册任何全局热键插件。
- **窗口 C（装备专属 HUD，完整 `400×560` / 紧凑 `380×440`）**：贴齐游戏客户区右边缘（按 `clientH / 1080` 缩放，顶部 18% 并夹紧客户区；画板自带 8px 透明安全边距；预览或非游戏前台时贴齐当前显示器右边缘）。完整版：首推焦段 118px + 最多 4 条备选路线（总最多 5 套）+ 可选提示行（仅 3 套时提示切换腾讯源查看 5 套）+ Top 10 矩阵（2 列 × 5 行，按列竖排：左列 1–5、右列 6–10，每格 34px）+ 底栏；紧凑版：首推焦段 108px + 2 条备选路线（总最多 3 套）+ Top 10 矩阵（同上按列竖排，每格 28px）+ 底栏，不显示提示行。首推行显示首推胶囊、核心三件套、胜率与副指标（aramhex 场次 / 腾讯出场率）、3 枚 40×40 原生图标及名称、胜率进度条与低样本/低占比标签；备选行显示 20×20 图标、名称、标签与胜率/副指标。底栏显示 `source_label · band_label · data_date` 与当前主题名称。支持标准满数据、稀疏路线、低样本/低占比与数据同步中状态；三套主题 `eclipse / pyre / frost` 映射为净化紫 / 林橙红 / 联合冰青；无循环动画、窗口隐藏时不渲染。
- **原生装备图标（`apps/overlay/src-tauri/src/item_icons.rs`）**：动态请求 Riot Data Dragon `api/versions.json` 取最新版本，再拉取 `cdn/{ver}/data/zh_CN/item.json` 构建「装备中文名 → `image.full`」映射；对简称/旧名（死亡之帽、兰德里、卢登的回声、黑火/黑炎/黯炎火炬、界弓、破败王者等）提供别名兜底与包含匹配，同名模式复制条目优先规范最小数字 ID；腾讯兜底名称（歌之权冠、岚切、末日寒冬）同样参与图标解析。图标下载缓存到 `%APPDATA%\HexHelper\item-icons\{ver}\`，映射清单保存在 `%APPDATA%\HexHelper\item-icons\manifest.json`；启动后台预热映射，知识库与腾讯缓存就绪后分批后台预热全部核心/单件装备图标，英雄确认、数据源切换或腾讯缓存更新后仍会预热当前英雄所需图标；前端通过 `resolve_item_icons` 命令获取内嵌 Data URL 并缓存，失败时自动补拉两轮，断网复用本地缓存，缺失时回退单字占位。仅只读 GET 公共静态资源，不访问游戏客户端文件。
- **窗口 A（窗口 `1080×148` / 面板 `114–147` 局内海克斯 HUD · 精工重构）**：1080p 基准窗口定位 `(420, 36)`、底边保持 `184px` 避开游戏 3/4 张海克斯卡顶边与顶部倒计时；面板贴底渲染，单行底栏时面板顶边为 `70px`（原 `1080×114` 视觉不变），AI 底栏换成 2–3 行时面板向上扩展、卡片区随之上移，底边始终不动。按 `s = clientH / 1080` 等比缩放适配 1080p / 2K / 21:9 / 4K 与 Windows DPI；四选一按卡片节距横向展开为窗口 `1544×148`。外层 1px 渐变描边框架 + 四角 8px 45° 斜切与内侧装饰折线，深蓝黑磨砂底板（`backdrop-filter`）叠极淡微网格；上半区 76px 为 3/4 列等宽卡片，列间细线分隔，每张卡显示大号等级字母（衬线字体）、海克斯名、首推胶囊（建议刷新时切换为暖色提示）、大号 Wilson 胜率、高分段胜率与场次、底部带细刻线的胜率进度条；首推卡带主色顶部高光与渐变底色，末位非首推卡降权显示。底栏最小 36px 为两列连续 AI 选卡建议：仅保留 `阵容 / 联动` 两项并排、各占一列，按文本自动换行最多 3 行（超出省略），面板高度随实际行数按 36 / 52 / 69px 增长；`阵容` 标签用主题强调色、`联动` 用次级钢色；不再展示装备标签或 AI 出装建议，出装信息统一交给装备专属 HUD。三套主题 `eclipse / pyre / frost` 映射为净化紫 / 林橙红 / 联合冰青；AI 分析中在首推卡副信息行显示静态脉冲点，无循环动画，不叠加背景图以免干扰游戏画面。
- **窗口 B（1080p 基准 `780×622` 源计划机甲主控台）**：按当前显示器逻辑高度等比缩放（前端 `780×622` 画板 `transform: scale`，跨屏/DPI 变化后自动重算），2K/4K 等比放大、1080p 及以下保持缩放 `1` 以原生清晰渲染；移除红框校准页、离线回放页、已选海克斯编辑器、OCR 下载按钮与 AI 高级滑块/多方案标签；内嵌三套官方源计划原画（**源计划：净化** 薇恩霓虹紫 / **源计划：林** 易橙红 / **源计划：联合** 艾希冰青蓝），主控台底层保留三套源计划原画（半透明暗色面板 + 暗角遮罩保证可读性），支持原生协议选项与 `reasoning_effort` 参数值，以及按「协议 + 推理强度 / 地址 / 密钥 / 模型」流程排列的 5 协议 `/models` 拉取与过滤；布局为精确 `780×622` 零滚动的双栏工作台：顶部品牌/状态与「启用」总开关及即时反馈槽，左栏「海克斯 HUD」面板（开关、预览海克斯 HUD，内嵌「AI 建议」状态卡与配置入口），右栏「装备 HUD」面板（开关、始终显示、数据源与尺寸分段、动态口径说明、双源对照 / 预览装备 HUD），底部「大数据更新」并排展示两源状态、错误详情与手动「检查更新」，最下方「外观主题」横条切换三套主题；暂停或隐藏 HUD 时不压暗可交互控件，避免「看起来禁用但仍可点击」的歧义。AI 配置弹窗包含启用开关、协议、推理强度、地址、掩码密钥（显示/隐藏仅作用于本次输入、支持清除已保存密钥）、模型拉取/过滤下拉（向上展开避免裁剪）与测试连接；AI 配置与双源对照均为模态弹窗（支持遮罩/Esc 关闭、焦点循环与背景 inert），不再包含任何快捷键设置或录制控件。
- **验收标准**：`pnpm --dir apps/overlay build`、`cargo test --workspace` 全部通过、Release 构建与 `scripts/package-portable.ps1`（预置 `det+rec+dict`、初始 `knowledge_bundle.json` 与存在的 `tencent_items.json` 种子，不含 `config.local.json` / `config.json`）全部通过；核心/后端单测覆盖 aramhex 核心去重排序、单件 Top 10 过滤与低样本 Wilson 补位、腾讯响应解析/阈值边界/去重/排序/名称兜底/缓存回退与合并、双源 payload 与双源对照、完整/紧凑几何夹紧、设置默认值与旧 `hotkeys` 忽略、预览与显隐状态、商店视觉门禁真实商店/搜索词变化/真实对局/UI 缩放位移/空白噪声拒判/连续命中同位置几何一致性与去抖；确认桌面端不注册任何全局快捷键，托盘仅保留打开/退出。

### M5（进行中）：四窗口统一双源 + 选人 HUD + 全息对局舞台主控台
- **腾讯国服 `hex_station_*` 统一双源（`crates/core/src/data/tencent_hex.rs`）**：接入 `hex_station_hero_rank`、`hex_hero_augment_performance`、`hex_station_hero_shoes_core`、`hex_station_hero_equip_perf`（免登录只读 GET，原子写缓存且失败保留旧缓存），过滤 `augment_id == "0"` 与非成装散件；三套 HUD 均支持统一在 `aramhex-data` / `腾讯国服` 间切换（配置项新增 `card_source`、`champ_select_hud_enabled`、`champ_select_source`）。
- **选人 HUD（`champ_select_hud.ts`、`crates/core/src/champ_select.rs`、`hero_icons.rs`）**：仅海克斯大乱斗（`queueId == 2400` / `KIWI`）生效，永久穿透，按显示器逻辑高度 / 1080 等比缩放（1080p 1.0，1440p 约 1.33）并贴靠显示器最左缘、纵向居中；展示当前英雄胜率/排名、Top 3 海克斯预告与备选席 Top 5 胜率差（不含重随）；文案统一为「海克斯大乱斗 · 选人 / 英雄推荐」等，全应用字体统一为 `--font-ui` / `--font-num`。DDragon 英雄头像按中文 `title` 匹配并缓存至 `%APPDATA%\HexHelper\hero-icons\`，缺失时回退单字占位。
- **LCU 三级只读凭据发现（`crates/lol-api/src/lcu.rs`）**：严格保持 GET-only，按 `LeagueClientUx.exe` 启动参数 → `LeagueClientUx.log` → `lockfile` 顺序发现端口与令牌。
- **主控台全息对局舞台（`980×600`，`control.ts`、`styles.css`、`tauri.conf.json`、`service.rs`）**：三套源计划原画全幅背景 + 三张切角门户卡片（英雄推荐 / 海克斯推荐 / 出装推荐，各带 HUD 开关与预览，卡片高亮随自身开关状态变化）；已删除三个详情页与卡片描述（备选池 Top 5、装备常显/尺寸选择等）。底部胶囊 Dock 依次为 `aramhex-data / 腾讯国服`、`数据对比`、`更新数据`、`AI 建议`、主题圆环；数据对比页收纳双源卡片、对比表、缓存目录与检查更新。标题栏提示文案靠右显示，窗口启动时先隐藏、前端首帧渲染后由 `show_main_window` 命令一次性显示（含前端异常兜底）。AI 建议弹窗集中放置「启用 AI 建议」开关与协议、推理强度、接口地址、密钥、模型、测试/保存，卡片内不再单独提供 AI 建议开关；移除配置档案与长说明，并修复 AI 弹窗内拨动「启用 AI 建议」开关时抢跑保存的问题。
