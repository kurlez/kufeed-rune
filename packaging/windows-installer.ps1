# 生成 Windows 安装包。若本机有 Inno Setup（ISCC），产出 每日推荐-setup.exe；否则产出 zip。
param(
  [string]$Bin = "target\x86_64-pc-windows-msvc\release\daily-feed.exe",
  [string]$Out = "dist"
)
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
Copy-Item $Bin (Join-Path $Out "daily-feed.exe") -Force
$iss = Join-Path $PSScriptRoot "daily-feed.iss"
$iscc = Get-Command iscc -ErrorAction SilentlyContinue
if (-not $iscc) {
  $guess = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
  if (Test-Path $guess) { $iscc = $guess }
}
if ($iscc) {
  & $iscc $iss
} else {
  Compress-Archive -Path (Join-Path $Out "daily-feed.exe") -DestinationPath (Join-Path $Out "daily-feed-windows.zip") -Force
  Write-Host "Inno Setup 不可用，已写出 zip。"
}
