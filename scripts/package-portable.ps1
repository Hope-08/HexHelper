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
   - 点击顶栏齿轮图标打开「设置与源计划配色」：可一键切换 源计划·暗蚀 / 炙焰 / 寒锋 主题，
     并点击「更新最新胜率与图标」和「检查 / 下载识图组件」。
   - AI 选卡顾问：支持 5 种接口协议（OpenAI 兼容 / OpenAI 新版接口 / Claude / Gemini / Ollama），
     可填写接口地址、API 密钥、模型名称、思考模式与回答字数上限，保存后可点击「测一下能不能连上」。
   - 配置优先级：config.local.json > config.json > config.example.json。
     界面保存默认写入便携目录下已存在的 config.local.json，否则写入 config.json；
     绝不修改 config.example.json。

3. 快捷键（默认，可在设置抽屉修改）
   - F8  识别海克斯（收起态时自动展开横向三列战卡，先出大数据排名，再补齐 AI 建议）
   - F9  切换鼠标点穿透 / 可点击模式
   - F10 收起为屏幕顶部光刃胶囊 / 重新展开横向战卡

4. 使用模式
   - 游戏实机：依次读取 127.0.0.1:2999 局内只读接口 -> 只读 LCU -> 外部窗口截屏。
     未开局时会给出温和提示，绝不进行任何内存读写、注入或模拟输入。
   - 模拟体验：在待机空态或「框选对齐」抽屉中可直接体验 1080p / 21:9 示例画面（便携目录含 fixtures 时可用），
     并支持在卡片上标记「已拿」以及在顶栏一键清空开新局。

5. 框选对齐
   点击顶栏准星图标打开「框选对齐」，拖动 3 个红框套住三张卡标题，
   点击「测一下能不能认准」验证后，点「记住这个位置」写入 data/layout_{W}x{H}.json。

6. 数据与隐私
   - 运行时自动生成 data/cache/knowledge_bundle.json、data/cache/assets/（英雄/装备/海克斯图标缓存）、
     data/models/ocr/、data/layout_*.json。
   - config.local.json / config.json 可能包含 API 密钥，请勿分享或再次打包。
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
