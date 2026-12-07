#!/bin/sh
# Builds "dist/Retro FTP Server.app" for this Mac's processor, or for the
# targets given: ./build-macos.sh aarch64-apple-darwin x86_64-apple-darwin
set -eu
cd "$(dirname "$0")"
[ $# -gt 0 ] || set -- "$(rustc -vV | sed -n 's/^host: //p')"
app='dist/Retro FTP Server.app'
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
python3 packaging/licenses.py "$@" "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"
for target; do
    cargo build --locked --release --target "$target"
    shift
    set -- "$@" "target/$target/release/retro-ftp-server"
done
lipo -create "$@" -output "$app/Contents/MacOS/retro-ftp-server"
cp packaging/Info.plist "$app/Contents/"
cp packaging/AppIcon.icns LICENSE "$app/Contents/Resources/"
codesign --force --sign - "$app"
touch "$app"
echo "Built $app (local ad-hoc signature)."
