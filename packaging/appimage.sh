#!/bin/sh
# Builds the viewer as an AppImage for Linux (SteamOS included): target/appimage/trilogy-rs-VERSION-x86_64.AppImage,
# and its .zsync, with which the AppImage updates itself from the latest GitHub release (only the changed parts are
# downloaded). The AppImage holds no game: the viewer finds your copy, or is given its path.
#
# The system's graphics drivers are used, not bundled ones. The AppImage's runtime is the static one (type 2): it
# needs no libfuse2. Needs curl, to fetch appimagetool once into target/appimage.
set -eu
cd "$(dirname "$0")/.."

arch=x86_64
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
out=target/appimage
tool=$out/appimagetool-$arch.AppImage
name=trilogy-rs-$version-$arch.AppImage

cargo build --release --locked -p trilogy-viewer --bin trilogy-viewer

rm -rf "$out/AppDir"
mkdir -p "$out/AppDir/usr/bin"
cp target/release/trilogy-viewer "$out/AppDir/usr/bin/"
cp packaging/linux/AppRun packaging/linux/trilogy-rs.desktop packaging/linux/trilogy-rs.svg "$out/AppDir/"
chmod +x "$out/AppDir/AppRun"

if [ ! -x "$tool" ]; then
    curl -fsSL -o "$tool" \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
    chmod +x "$tool"
fi

rm -f "$out/$name" "$out/$name.zsync"
# Run without FUSE (containers, CI): the tool unpacks itself.
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$arch "$tool" --no-appstream \
    --updateinformation "gh-releases-zsync|lukasz-sklad|trilogy-rs|latest|trilogy-rs-*-$arch.AppImage.zsync" \
    "$out/AppDir" "$out/$name"
echo "built $out/$name"
