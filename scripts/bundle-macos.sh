#!/usr/bin/env bash
# Build Flow.app: the app, the `flow` CLI and the built-in connectors in one
# bundle (Contents/MacOS), with an icon and Info.plist. Ad-hoc signed.
#
#   scripts/bundle-macos.sh [--install]    --install copies it to /Applications
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
OUT="$REPO/target/Flow.app"

echo "building release binaries…"
cargo build --release --quiet -p flow-app -p flow-cli -p flow-github -p flow-todoist

rm -rf "$OUT"
mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
for b in flow-app flow flow-github flow-todoist; do
  cp "target/release/$b" "$OUT/Contents/MacOS/"
done

# Icon: rendered by the app itself, scaled with sips, packed with iconutil.
ICONSET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET"
target/release/flow-app --export-icon "$ICONSET/icon_512x512@2x.png" 1024
for s in 16 32 128 256 512; do
  sips -z $s $s "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$OUT/Contents/Resources/AppIcon.icns"

cat > "$OUT/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Flow</string>
  <key>CFBundleDisplayName</key><string>Flow</string>
  <key>CFBundleIdentifier</key><string>dev.flow.app</string>
  <key>CFBundleExecutable</key><string>flow-app</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
plutil -lint "$OUT/Contents/Info.plist" >/dev/null
codesign --force --deep --sign - "$OUT" 2>/dev/null
echo "built $OUT ($(du -sh "$OUT" | cut -f1))"

if [[ "${1:-}" == "--install" ]]; then
  DEST=/Applications/Flow.app
  rm -rf "$DEST"
  cp -R "$OUT" "$DEST"
  echo "installed $DEST — open it from Launchpad or Spotlight"
fi
