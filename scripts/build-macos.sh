#!/bin/sh
# Build a Finder-launchable app using only Rust and the macOS command-line tools.
set -eu
cd "$(dirname "$0")/.."

profile=${1:-release}
case "$profile" in
    # Use Apple's strip below; some Rust toolchains ship a rust-objcopy that
    # cannot locate its LLVM dynamic library on macOS.
    release) cargo build --release --locked --config 'profile.release.strip="none"' ;;
    debug) cargo build --locked ;;
    *) echo "Usage: $0 [release|debug]" >&2; exit 2 ;;
esac

app="target/$profile/Token Watch.app"
mkdir -p "$app/Contents/MacOS"
cp "target/$profile/tokenwatch" "$app/Contents/MacOS/tokenwatch"
if [ "$profile" = release ]; then
    xcrun strip -S "$app/Contents/MacOS/tokenwatch"
fi
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>tokenwatch</string>
    <key>CFBundleIdentifier</key><string>io.github.tokenwatch</string>
    <key>CFBundleName</key><string>Token Watch</string>
    <key>CFBundleDisplayName</key><string>Token Watch</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
printf 'Built %s/%s\n' "$PWD" "$app"
