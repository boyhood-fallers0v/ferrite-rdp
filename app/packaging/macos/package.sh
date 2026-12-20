#!/usr/bin/env bash
set -euo pipefail

# Sources and settings live in app/; build output goes to build/ at the repository root.
APP_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_ROOT="$(cd "$APP_ROOT/.." && pwd)"
BUILD_DIR="$REPO_ROOT/build"

APP_NAME="Ferrite RDP"
APP="$BUILD_DIR/dist/$APP_NAME.app"
BUNDLE_ID="io.ferrite.FerriteRDP"
INSTALL=0
SKIP_BUILD=0

for arg in "$@"; do
    case "$arg" in
        --install) INSTALL=1 ;;
        --no-build) SKIP_BUILD=1 ;;
        *)
            echo "Unknown argument: $arg" >&2
            echo "Usage: $0 [--install] [--no-build]" >&2
            exit 2
            ;;
    esac
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
    ( cd "$APP_ROOT" && cargo build --release --locked )
fi

if [[ ! -f "$APP_ROOT/assets/AppIcon.icns" ]]; then
    python3 "$APP_ROOT/packaging/macos/generate_icon.py"
    iconutil -c icns "$APP_ROOT/assets/AppIcon.iconset" -o "$APP_ROOT/assets/AppIcon.icns"
fi

mkdir -p "$BUILD_DIR/dist"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m 755 "$BUILD_DIR/target/release/ferrite-rdp" "$APP/Contents/MacOS/Ferrite RDP"
install -m 644 "$APP_ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"
install -m 644 "$APP_ROOT/assets/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"

plutil -lint "$APP/Contents/Info.plist"
codesign --force --sign - --identifier "$BUNDLE_ID" --timestamp=none "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"
xattr -cr "$APP" 2>/dev/null || true

echo "Done: $APP"

if [[ "$INSTALL" -eq 1 ]]; then
    target="/Applications/$APP_NAME.app"
    tmp="/Applications/.$APP_NAME.app.tmp.$$"
    rm -rf "$tmp"
    ditto --rsrc --extattr "$APP" "$tmp"
    rm -rf "$target"
    mv "$tmp" "$target"
    xattr -cr "$target" 2>/dev/null || true
    echo "Installed: $target"
fi
