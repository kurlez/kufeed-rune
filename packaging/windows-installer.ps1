# 生成 Windows 便携包。始终写出 daily-feed.exe 和 daily-feed-windows.zip；有 Inno Setup 时再产出 每日推荐-setup.exe。
param(
  [string]$Bin = "target\x86_64-pc-windows-msvc\release\daily-feed.exe",
  [string]$Out = "dist"
)
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
Copy-Item $Bin (Join-Path $Out "daily-feed.exe") -Force
Compress-Archive -Path (Join-Path $Out "daily-feed.exe") -DestinationPath (Join-Path $Out "daily-feed-windows.zip") -Force
$iss = Join-Path $PSScriptRoot "daily-feed.iss"
$iscc = Get-Command iscc -ErrorAction SilentlyContinue
if (-not $iscc) {
  $guess = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
  if (Test-Path $guess) { $iscc = $guess }
}
if ($iscc) {
  & $iscc $iss
} else {
  Write-Host "Inno Setup 不可用，已写出 exe 和 zip。"
}
