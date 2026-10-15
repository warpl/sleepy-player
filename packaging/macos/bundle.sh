#!/bin/sh
# Builds "Sleepy Player.app" and a .dmg. Run it on a Mac, from anywhere:
#
#     packaging/macos/bundle.sh              # for this Mac's processor
#     packaging/macos/bundle.sh --universal  # Apple silicon and Intel in one app
#
# Output goes to target/macos/. The app is signed with an "ad hoc" signature, which
# lets it run on the Mac that built it; see the README for opening it on other Macs.
set -eu
cd "$(dirname "$0")/../.."

NAME="Sleepy Player"
BIN="sleepy-player"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

if [ "${1:-}" = "--universal" ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --target aarch64-apple-darwin
    cargo build --release --target x86_64-apple-darwin
    mkdir -p target/universal
    lipo -create -output "target/universal/$BIN" \
        "target/aarch64-apple-darwin/release/$BIN" "target/x86_64-apple-darwin/release/$BIN"
    EXE="target/universal/$BIN"
else
    cargo build --release
    EXE="target/release/$BIN"
fi

APP="target/macos/$NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$EXE" "$APP/Contents/MacOS/$BIN"
cp assets/icon.icns "$APP/Contents/Resources/icon.icns"
sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist.in > "$APP/Contents/Info.plist"

codesign --force --deep --sign - "$APP"

DMG="target/macos/SleepyPlayer-$VERSION.dmg"
rm -f "$DMG"
hdiutil create -volname "$NAME" -srcfolder "$APP" -ov -format UDZO "$DMG"

echo "Built: $APP"
echo "Built: $DMG"
