#!/bin/sh
# Builds the viewer as an AppImage for Linux (SteamOS included): target/appimage/trilogy-rs-VERSION-x86_64.AppImage,
# and its .zsync, with which the AppImage updates itself from the latest GitHub release (only the changed parts are
# downloaded). The AppImage holds no game: the viewer finds your copy, or is given its path.
#
# The system's graphics drivers are used, not bundled ones. The AppImage's runtime is the static one (type 2): it
# needs no libfuse2. Needs curl, to fetch appimagetool once into target/appimage-tool, and rsvg-convert (librsvg) for
# the PNG icon AppImages want (without it the SVG icon is used, and appimagetool warns).
set -eu
cd "$(dirname "$0")/.."

arch=x86_64
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
out=target/appimage
tool=$PWD/target/appimage-tool/appimagetool-$arch.AppImage
name=trilogy-rs-$version-$arch.AppImage

cargo build --release --locked -p trilogy-viewer --bin trilogy-viewer

rm -rf "$out"
mkdir -p "$out/AppDir/usr/bin"
cp target/release/trilogy-viewer "$out/AppDir/usr/bin/"
cp packaging/linux/AppRun packaging/linux/trilogy-rs.desktop "$out/AppDir/"
chmod +x "$out/AppDir/AppRun"
if command -v rsvg-convert >/dev/null; then
    rsvg-convert -w 256 -h 256 packaging/linux/trilogy-rs.svg -o "$out/AppDir/trilogy-rs.png"
else
    echo "no rsvg-convert: the icon stays SVG" >&2
    cp packaging/linux/trilogy-rs.svg "$out/AppDir/"
fi

if [ ! -x "$tool" ]; then
    mkdir -p "$(dirname "$tool")"
    curl -fsSL -o "$tool" \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
    chmod +x "$tool"
fi

# In the output folder, where appimagetool also writes the .zsync. Run without FUSE (containers, CI): the tool
# unpacks itself.
cd "$out"
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$arch "$tool" --no-appstream \
    --updateinformation "gh-releases-zsync|lukasz-sklad|trilogy-rs|latest|trilogy-rs-*-$arch.AppImage.zsync" \
    AppDir "$name"
test -f "$name.zsync" || { echo "no $name.zsync was written" >&2; exit 1; }
echo "built $out/$name and $name.zsync"
