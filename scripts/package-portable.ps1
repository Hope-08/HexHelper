[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$exePath = Join-Path $root "target\release\hex-overlay.exe"
$exampleConfig = Join-Path $root "config.example.json"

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

$readme = @"
HexHelper 绿色便携版 使用说明
================================

1. 启动
   将整个 HexHelper-Portable 目录拷贝到任意电脑/任意位置，双击 hex-overlay.exe 运行。
   支持 Windows 10/11 x64（Win11 自带 WebView2 运行时）。

2. 首次配置
   - 打开「设置与维护」：点击「一键同步最新数据」和「检查/下载 OCR 模型」。
   - 模型设置：可视化填写 5 种协议（openai_chat / openai_responses / anthropic / gemini / ollama）的
     base_url、api_key、model、max_tokens、reasoning_effort、timeout_ms，并可保存与测试连接。
   - 配置优先级：config.local.json > config.json > config.example.json。
     界面保存默认写入便携目录下已存在的 config.local.json，否则写入 config.json；
     绝不修改 config.example.json。

3. 全局热键（默认，可在设置页修改）
   - F8  触发识卡分析（先出极速层，异步刷新聪明层）
   - F9  切换鼠标穿透 / 交互模式
   - F10 显示 / 隐藏悬浮窗

4. 使用模式
   - 实机模式：依次尝试 127.0.0.1:2999 局内只读接口 -> 只读 LCU -> 外部窗口截屏。
     未开局时会给出友好提示，不会进行任何内存读写、注入或模拟输入。
   - 离线回放模式：内置 1080p / 3440x1440 样本（便携目录含 fixtures 时可用），
     也支持输入自定义截图路径与 allgamedata 样本路径，完整走 ONNX OCR -> Wilson -> 可选 LLM 链路。
   - 候选卡支持「标记已选」加入本局 picked_augments，并可「新对局清空已选」。

5. 红框校准
   打开「红框校准」载入最近帧或样本图，拖拽 3 个红框移动与调整宽高，
   实时换算中心锚点 × 高度基准 NormRect；支持即时试跑 OCR、恢复默认，
   保存到便携目录 data/layout_{W}x{H}.json。

6. 数据与隐私
   - 运行时自动生成 data/cache/knowledge_bundle.json、data/models/ocr/、data/layout_*.json。
   - config.local.json / config.json 可能包含 API Key，请勿分享或再次打包。
   - 本工具仅使用官方只读局内接口、只读 LCU GET 与外部截屏，符合安全红线。
"@
$readmePath = Join-Path $outDir "使用说明.txt"
[System.IO.File]::WriteAllText($readmePath, $readme, [System.Text.UTF8Encoding]::new($true))

$forbidden = Join-Path $outDir "config.local.json"
if (Test-Path $forbidden) {
    Remove-Item -Force $forbidden
    throw "检测到不应打包的 config.local.json，已中止"
}

Write-Host "便携目录已生成: $outDir"
Get-ChildItem -Path $outDir | Sort-Object Name | ForEach-Object {
    Write-Host ("  - {0} ({1} bytes)" -f $_.Name, $_.Length)
}
Write-Host "请将整个目录拷贝到目标电脑运行；不要附带 config.local.json。"
