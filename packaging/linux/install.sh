#!/bin/sh
# Installs BMC Studio for this user: ~/.local/bin, the app menu entry and its icon.
set -eu
cd "$(dirname "$0")"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/256x256/apps"
install -m 755 bmc-studio "$HOME/.local/bin/bmc-studio"
install -m 755 bmcstudio "$HOME/.local/bin/bmcstudio"
install -m 644 bmc-studio.png "$HOME/.local/share/icons/hicolor/256x256/apps/bmc-studio.png"
sed "s|^Exec=.*|Exec=$HOME/.local/bin/bmc-studio|" bmc-studio.desktop > "$HOME/.local/share/applications/bmc-studio.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$HOME/.local/share/applications" || true
# The window needs these at run time; say so now rather than at first start.
for lib in libxkbcommon-x11.so.0 libGL.so.1; do
  if command -v ldconfig >/dev/null 2>&1 && ! ldconfig -p 2>/dev/null | grep -q "$lib"; then
    echo "Note: $lib is missing. Install it first:"
    echo "  Debian/Ubuntu: sudo apt install libxkbcommon-x11-0 libgl1"
    echo "  Fedora/RHEL:   sudo dnf install libxkbcommon-x11 libglvnd-glx"
    break
  fi
done
echo "BMC Studio installed. Start it from your app menu, or run: ~/.local/bin/bmc-studio"
echo "Command-line tool: ~/.local/bin/bmcstudio (try: bmcstudio --help)"
