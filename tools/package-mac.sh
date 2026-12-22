#!/bin/sh
# Build a universal (Apple Silicon + Intel) BMC Studio.app and package it as
# dist/BMC-Studio-<version>-macOS.dmg and .zip, ad-hoc signed.
set -eu
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
DIST=dist
APP="$DIST/BMC Studio.app"
NAME="BMC-Studio-$VERSION-macOS"

cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

rm -rf "$DIST"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create \
  target/aarch64-apple-darwin/release/bmc-studio \
  target/x86_64-apple-darwin/release/bmc-studio \
  -output "$APP/Contents/MacOS/BMC Studio"
lipo -create \
  target/aarch64-apple-darwin/release/bmcstudio \
  target/x86_64-apple-darwin/release/bmcstudio \
  -output "$APP/Contents/MacOS/bmcstudio"
cp assets/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp LICENSE "$APP/Contents/Resources/"

cat > "$APP/Contents/Info.plist" <<PLIST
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
PLIST

codesign --force --deep --sign - "$APP"

# DMG with the usual drag-to-Applications layout.
STAGE="$DIST/dmg"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "BMC Studio $VERSION" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DIST/$NAME.dmg" >/dev/null
rm -rf "$STAGE"

( cd "$DIST" && ditto -c -k --keepParent "BMC Studio.app" "$NAME.zip" )
( cd "$DIST" && shasum -a 256 "$NAME.dmg" "$NAME.zip" > "$NAME-SHA256SUMS.txt" )

echo "Built $DIST/$NAME.dmg and $DIST/$NAME.zip"
lipo -archs "$APP/Contents/MacOS/BMC Studio"
