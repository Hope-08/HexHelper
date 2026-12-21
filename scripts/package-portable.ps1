[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$exePath = Join-Path $root "target\release\hex-overlay.exe"
$exampleConfig = Join-Path $root "config.example.json"
$ocrDir = Join-Path $root "data\models\ocr"
$bundlePath = Join-Path $root "data\cache\knowledge_bundle.json"

if (-not (Test-Path $exePath)) {
    if ($SkipBuild) {
        throw "未找到 Release 可执行文件: $exePath（请先运行 cargo build --release -p hex-overlay）"
    }
    Write-Host "未找到 Release 可执行文件，正在构建 hex-overlay..."
    Push-Location $root
    try {
        cargo build --release -p hex-overlay
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release -p hex-overlay 失败（退出码 $LASTEXITCODE）"
        }
    }
    finally {
        Pop-Location
    }
}

if (-not (Test-Path $exePath)) {
    throw "构建后仍未找到可执行文件: $exePath"
}
if (-not (Test-Path $exampleConfig)) {
    throw "未找到配置模板: $exampleConfig"
}

$outDir = Join-Path $root "dist\HexHelper-Portable"
if (Test-Path $outDir) {
    Remove-Item -Recurse -Force $outDir
}
New-Item -ItemType Directory -Path $outDir -Force | Out-Null

Copy-Item -Path $exePath -Destination (Join-Path $outDir "hex-overlay.exe") -Force
Copy-Item -Path $exampleConfig -Destination (Join-Path $outDir "config.example.json") -Force

# 内置全套本地识图模型（rec + det + dict），拷贝到新电脑开箱即用
$ocrFiles = @(
    "ch_PP-OCRv4_rec_infer.onnx",
    "ch_PP-OCRv4_det_infer.onnx",
    "ppocr_keys_v1.txt"
)
$outOcrDir = Join-Path $outDir "data\models\ocr"
New-Item -ItemType Directory -Path $outOcrDir -Force | Out-Null
foreach ($file in $ocrFiles) {
    $src = Join-Path $ocrDir $file
    if (-not (Test-Path $src)) {
        throw "缺少本地识图模型: $src（请先运行 cargo run -p hex-cli -- download-ocr）"
    }
    Copy-Item -Path $src -Destination (Join-Path $outOcrDir $file) -Force
}

# 内置一份初始胜率库种子（启动及每 6 小时会自动静默热更新到最新补丁）
if (Test-Path $bundlePath) {
    $outCacheDir = Join-Path $outDir "data\cache"
    New-Item -ItemType Directory -Path $outCacheDir -Force | Out-Null
    Copy-Item -Path $bundlePath -Destination (Join-Path $outCacheDir "knowledge_bundle.json") -Force
}

# 若本地已生成腾讯国服海克斯/装备缓存，一并作为离线种子打包；首次启动仍会自动检查更新
$tencentCachePath = Join-Path $root "data\cache\tencent_hex_cache.json"
if (Test-Path $tencentCachePath) {
    $outCacheDir = Join-Path $outDir "data\cache"
    New-Item -ItemType Directory -Path $outCacheDir -Force | Out-Null
    Copy-Item -Path $tencentCachePath -Destination (Join-Path $outCacheDir "tencent_hex_cache.json") -Force
}

$readme = @"
HexHelper 0.1.3 绿色便携版 使用说明
==================================

1. 开箱即用（零下载、零校准、不填密钥也能用）
   将整个 HexHelper-Portable 目录拷贝到任意电脑，双击 hex-overlay.exe 即可运行。
   内置全套本地识图模型、初始胜率库（以及存在时的腾讯国服海克斯/装备缓存种子）；
   启动后及每 6 小时自动静默检查两源数据更新。

2. 游戏画面设置
   请将《英雄联盟》显示模式设为「无边框」或「窗口化」（独占全屏会遮住悬浮窗）。

3. 全自动局内体验
   - 点主控窗右上角 × 会缩进系统托盘后台守望；托盘菜单仅保留「打开 HexHelper」与「彻底退出」。
   - 进入海克斯大乱斗后自动守望；普通排位/云顶等非海克斯模式自动 0 负载休眠。
   - 弹出海克斯选卡卡片（三选一或四选一）时，局内海克斯 HUD 自动对齐到候选卡正上方；选完自动隐藏。
   - 海克斯 HUD 永久鼠标穿透、永不抢焦点，不挡点卡；切出游戏瞬间自动隐藏。
   - 打开游戏商店时，屏幕右侧自动显示装备专属 HUD；关闭商店自动隐藏，不显示金币/价格，也不会自动购买。
   - 装备 HUD、海克斯 HUD 与选人 HUD 均支持独立切换两个数据源：
     aramhex-data（前 5% 高分段）与腾讯国服（全分段）。
   - 装备 HUD 支持完整版（400×560，最多 5 套核心）与紧凑版（380×440，最多 3 套核心），
     永久鼠标穿透、不抢焦点；可在主控台开启「始终显示装备 HUD」或点击「预览装备 HUD」。
   - 选人 HUD 在 ARAM 海克斯大乱斗选人阶段自动贴靠客户端左侧外缘显示当前英雄评级、Top 3 海克斯预告
     与 Top 5 备选席，永久穿透不抢焦点；可点击主控台「预览选人 HUD」查看。
   - 海克斯 HUD 腾讯源基于腾讯国服全分段榜单，副指标展示官方 S/A/B/C 评级与提升幅度，底栏标注数据源与日期。
   - 主控台保留三套源计划背景原画，按 780×700 双栏工作台分区，已取消全部全局快捷键；托盘不再提供预览入口：
     顶部「启用」开关（识别海克斯选卡与商店）；左栏「海克斯 HUD」管理开关、独立数据源与预览海克斯 HUD，并内嵌「AI 建议」状态卡和配置入口；
     右栏「装备 HUD」管理开关、始终显示、数据源、尺寸、双源对照与预览装备 HUD；下方「选人 HUD」横条管理开关、数据源与预览；
     底部「大数据更新」并排显示两源状态，最下方「外观主题」横条切换三套主题。常用控制无需滚动即可见。
   - 主控台「大数据更新」可手动点击「检查更新」强制刷新腾讯源。同步失败时保留旧缓存；
     本地腾讯缓存 1 小时内且覆盖全部英雄时，启动/后台检查会跳过重复全量抓取；腾讯同步致命失败 1 小时后重试。
   - 装备图标与英雄头像自动从 Riot Data Dragon 动态获取并缓存到用户目录 %APPDATA%\HexHelper\，
     首次联网后即可离线秒开；断网或映射缺失时自动回退为单字占位。

4. 选配 AI 建议
   - 不配置或关闭 AI 时，自动显示本地胜率推荐，不会报错。
   - 在界面填写接口地址、API 密钥和模型后（支持 OpenAI 兼容 / OpenAI 新版 / Claude / Gemini / Ollama），
     异步叠加海克斯联动与敌方针对性建议；出装信息统一由装备专属 HUD 展示。
   - 配置保存在用户目录 %APPDATA%\HexHelper\config.json（若存在 config.local.json 则优先），
     重新打包或升级便携目录不会丢失，也无需随便携目录拷贝。

5. 安全与隐私
   - 仅使用官方只读局内接口 (127.0.0.1:2999)、只读 LCU GET、外部窗口截屏，以及 Riot Data Dragon /
     CommunityDragon 与腾讯公开静态数据只读 GET；零内存读写、零注入，不修改客户端文件。
   - 装备图标版权归 Riot Games 所有，仅用于非商业个人展示；本工具为非官方个人工具，与 Riot Games 无关。
   - 配置文件保存在用户目录，便携目录本身不包含密钥。
"@
$readmePath = Join-Path $outDir "使用说明.txt"
[System.IO.File]::WriteAllText($readmePath, $readme, [System.Text.UTF8Encoding]::new($true))

foreach ($configName in @("config.local.json", "config.json")) {
    if (Test-Path (Join-Path $outDir $configName)) {
        throw "检测到不应打包的 $configName，已中止"
    }
}

Write-Host "便携目录已生成: $outDir"
Get-ChildItem -Path $outDir -Recurse -File | Sort-Object FullName | ForEach-Object {
    $rel = $_.FullName.Substring($outDir.Length + 1)
    Write-Host ("  - {0} ({1:N1} MB)" -f $rel, ($_.Length / 1MB))
}
Write-Host "请将整个目录拷贝到目标电脑运行；用户配置保存在 %APPDATA%\HexHelper，不随目录分发。"
