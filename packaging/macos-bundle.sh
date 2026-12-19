#!/usr/bin/env bash
# 把 release 二进制打成 每日推荐.app，并生成 dmg。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${1:-$ROOT/target/release/daily-feed}"
OUT="${2:-$ROOT/dist}"
APP="$OUT/每日推荐.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/daily-feed"
chmod +x "$APP/Contents/MacOS/daily-feed"
cat > "$APP/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>每日推荐</string>
  <key>CFBundleDisplayName</key><string>每日推荐</string>
  <key>CFBundleIdentifier</key><string>app.kfeed.dailyfeed</string>
  <key>CFBundleVersion</key><string>0.1.0</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleExecutable</key><string>daily-feed</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
codesign --force --deep --sign - "$APP" || true
mkdir -p "$OUT"
DMG="$OUT/每日推荐.dmg"
rm -f "$DMG"
hdiutil create -volname "每日推荐" -srcfolder "$APP" -ov -format UDZO "$DMG"
echo "$APP"
echo "$DMG"
