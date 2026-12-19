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

$readme = @"
HexHelper 0.1.2 绿色便携版 使用说明
==================================

1. 开箱即用（零下载、零校准、不填密钥也能用）
   将整个 HexHelper-Portable 目录拷贝到任意电脑，双击 hex-overlay.exe 即可运行。
   内置全套本地识图模型与初始胜率库；启动后及每 6 小时自动静默检查新补丁热更新。

2. 游戏画面设置
   请将《英雄联盟》显示模式设为「无边框」或「窗口化」（独占全屏会遮住悬浮条）。

3. 全自动局内体验
   - 点主控窗右上角 × 会缩进系统托盘后台守望（右键托盘图标可打开主界面或彻底退出）。
   - 进入海克斯大乱斗后自动守望；普通排位/云顶等非海克斯模式自动 0 负载休眠。
   - 弹出海克斯选卡卡片（三选一或四选一）时，局内全息顶条自动对齐到候选卡正上方；点刷新自动重算；选完自动隐身。
   - 局内悬浮条永久鼠标穿透、永不抢焦点，不挡点卡；切出游戏瞬间自动隐藏。

4. 选配 AI 建议
   - 不配置或关闭 AI 时，自动使用本地大数据胜率与战术摘要兜底，绝不报错。
   - 在界面填写接口地址、API 密钥和模型后（支持 OpenAI 兼容 / OpenAI 新版 / Claude / Gemini / Ollama），
     异步叠加阵容联动、敌方针对与出装变阵建议。
   - 配置保存在用户目录 %APPDATA%\HexHelper\config.json（若存在 config.local.json 则优先），
     重新打包或升级便携目录不会丢失，也无需随便携目录拷贝。

5. 兜底快捷键（可在主控窗点击输入框直接按键录制）
   - Ctrl+F5  手动强刷识卡
   - F10      紧急隐藏 / 显示悬浮条

6. 安全与隐私
   - 仅使用官方只读局内接口 (127.0.0.1:2999)、只读 LCU GET 与外部窗口截屏，零内存读写、零注入。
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
