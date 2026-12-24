$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$Manifest = Join-Path $Root "native\Cargo.toml"
$VersionLine = Select-String -Path $Manifest -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $VersionLine) {
    throw "Failed to parse version from $Manifest"
}
$Version = $VersionLine.Matches[0].Groups[1].Value

cargo build --release --locked --manifest-path $Manifest

$Bin = Join-Path $Root "native\target\release\sniply.exe"
if (-not (Test-Path $Bin)) {
    throw "Missing release binary at $Bin"
}

$OutDir = Join-Path $Root "native\target\release\bundle\windows"
$StageDir = Join-Path $OutDir "Sniply"
$ZipPath = Join-Path $OutDir "Sniply_${Version}_windows_x64.zip"

if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item $Bin (Join-Path $StageDir "Sniply.exe")

@"
Sniply v$Version (Windows x64 Portable)
=====================================

1. 双击 Sniply.exe 启动（会在系统托盘常驻，无主窗口）。
2. 默认截图快捷键：Ctrl + Shift + A（也可左键点击系统托盘图标）。
3. 拖拽框选区域（单击可全选当前屏幕），在工具栏使用矩形/椭圆/箭头/画笔/马赛克/文字标注。
4. 按 Enter / 双击 / 点击"复制到剪贴板"导出截图；点击"贴到屏幕"生成置顶悬浮贴图。
5. 右键托盘图标可点击"退出"关闭程序；按 Esc 退出当前截图或关闭贴图。
"@ | Set-Content -Encoding UTF8 (Join-Path $StageDir "README.txt")

Compress-Archive -Path $StageDir -DestinationPath $ZipPath -CompressionLevel Optimal
Write-Host "ZIP=$ZipPath"
Get-FileHash $ZipPath -Algorithm SHA256 | Format-List
