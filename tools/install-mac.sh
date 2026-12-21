#!/bin/sh
# Build the release binary and install it as /Applications/BMC Studio.app (ad-hoc signed).
set -eu
cd "$(dirname "$0")/.."

cargo build --release

APP="/Applications/BMC Studio.app"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/bmc-studio "$APP/Contents/MacOS/BMC Studio"
# The command-line tool travels inside the app.
cp target/release/bmcstudio "$APP/Contents/MacOS/bmcstudio"
# The app icon (redraw with: swift tools/make-icon.swift assets/icon-1024.png,
# then rebuild assets/AppIcon.icns with iconutil).
cp assets/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp LICENSE "$APP/Contents/Resources/"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDisplayName</key><string>BMC Studio</string>
	<key>CFBundleExecutable</key><string>BMC Studio</string>
	<key>CFBundleIconFile</key><string>AppIcon</string>
	<key>CFBundleIdentifier</key><string>gr.thecreators.bmc-studio</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleName</key><string>BMC Studio</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>$VERSION</string>
	<key>CFBundleVersion</key><string>$VERSION</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
	<key>LSMinimumSystemVersion</key><string>12.0</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSHumanReadableCopyright</key><string>© 2026 Nikolaos Bikas. MIT License.</string>
	<key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
EOF

codesign --force --deep --sign - "$APP"
touch "$APP"
echo "Installed $APP ($VERSION)"

# Put `bmcstudio` on the PATH when that needs no password.
for BIN in /opt/homebrew/bin /usr/local/bin; do
  if [ -d "$BIN" ] && [ -w "$BIN" ]; then
    ln -sf "$APP/Contents/MacOS/bmcstudio" "$BIN/bmcstudio"
    echo "Command-line tool: $BIN/bmcstudio"
    break
  fi
done

