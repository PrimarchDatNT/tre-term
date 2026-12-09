#!/bin/sh
# macOS: dựng bản release và cài cho người dùng này thành "Tre Term.app" (ở /Applications, hay
# ~/Applications nếu không ghi được), để Spotlight, Launchpad và Dock có nó, cùng ~/.local/bin/tre-term trỏ
# vào file chạy trong app (dòng lệnh và app dùng một bản). Icon lấy từ packaging/icons/tre-term-1024.png.
#
#   packaging/macos/install.sh            # dựng và cài
#   packaging/macos/install.sh --default  # rồi đặt làm terminal mặc định: file .command / .tool và file
#                                         # chạy được mở bằng Tre Term (thay Terminal.app, Ghostty…)
set -e
DEFAULT=
[ "${1:-}" = --default ] && DEFAULT=1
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
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Terminal scripts</string>
      <key>CFBundleTypeRole</key><string>Shell</string>
      <key>CFBundleTypeExtensions</key>
      <array><string>command</string><string>tool</string><string>sh</string><string>zsh</string><string>csh</string><string>pl</string></array>
      <key>LSItemContentTypes</key>
      <array><string>com.apple.terminal.shell-script</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Unix executables</string>
      <key>CFBundleTypeRole</key><string>Shell</string>
      <key>LSItemContentTypes</key><array><string>public.unix-executable</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Folders</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.directory</string></array>
    </dict>
  </array>
</dict>
</plist>
EOF
codesign --force --sign - "$APP" >/dev/null 2>&1 || true
touch "$APP"
# cho Launch Services biết tên và icon mới (Spotlight, Launchpad)
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" >/dev/null 2>&1 || true

mkdir -p "$HOME/.local/bin"
ln -sf "$APP/Contents/MacOS/tre-term" "$HOME/.local/bin/tre-term"

if [ -n "$DEFAULT" ]; then
  # app mặc định cho script terminal và file chạy được (Launch Services, như "Open With → Change All")
  SW="$(mktemp -d)/default.swift"
  cat >"$SW" <<'SWIFT'
import CoreServices
import Foundation
for type in ["com.apple.terminal.shell-script", "public.unix-executable"] {
    let status = LSSetDefaultRoleHandlerForContentType(type as NSString as CFString, .all, "local.tre-term" as NSString as CFString)
    print(status == 0 ? "mặc định: \(type) → Tre Term" : "không đặt được \(type): \(status)")
}
SWIFT
  swift "$SW"
  rm -rf "$(dirname "$SW")"
fi
echo "đã cài: $APP, ~/.local/bin/tre-term → file chạy trong app; mở: open -a 'Tre Term'"
