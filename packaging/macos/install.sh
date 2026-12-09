#!/bin/sh
# macOS: dựng bản release và cài cho người dùng này thành "Tre Term.app" (ở /Applications, hay
# ~/Applications nếu không ghi được), để Spotlight, Launchpad và Dock có nó, cùng ~/.local/bin/tre-term trỏ
# vào file chạy trong app (dòng lệnh và app dùng một bản). Icon lấy từ packaging/icons/tre-term-1024.png.
set -e
cd "$(dirname "$0")/../.."
cargo build --release

APPS=/Applications
[ -w "$APPS" ] || APPS="$HOME/Applications"
APP="$APPS/Tre Term.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
# file mới chứ không ghi đè: cửa sổ đang mở giữ bản cũ (macOS giết tiến trình có mã đã ký bị đổi dưới chân)
rm -f "$APP/Contents/MacOS/tre-term"
cp target/release/tre-term "$APP/Contents/MacOS/tre-term"

SET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$SET"
for s in 16 32 128 256 512; do
  sips -z $s $s packaging/icons/tre-term-1024.png --out "$SET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) packaging/icons/tre-term-1024.png --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$SET")"

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat >"$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Tre Term</string>
  <key>CFBundleDisplayName</key><string>Tre Term</string>
  <key>CFBundleIdentifier</key><string>local.tre-term</string>
  <key>CFBundleExecutable</key><string>tre-term</string>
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
codesign --force --sign - "$APP" >/dev/null 2>&1 || true
touch "$APP"
# cho Launch Services biết tên và icon mới (Spotlight, Launchpad)
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" >/dev/null 2>&1 || true

mkdir -p "$HOME/.local/bin"
ln -sf "$APP/Contents/MacOS/tre-term" "$HOME/.local/bin/tre-term"
echo "đã cài: $APP, ~/.local/bin/tre-term → file chạy trong app; mở: open -a 'Tre Term'"
