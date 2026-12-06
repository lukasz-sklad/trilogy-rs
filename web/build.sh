#!/bin/sh
# Builds the browser version into web/dist: the page, and the viewer compiled to WebAssembly.
#
# Needs the wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown) and wasm-bindgen-cli of the
# version Cargo.lock names for wasm-bindgen (cargo install --locked wasm-bindgen-cli --version X).
# To try it: serve web/dist (for example python3 -m http.server -d web/dist) and open it in the browser.
set -eu
cd "$(dirname "$0")/.."

wanted=$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p;}' Cargo.lock)
have=$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2 || true)
if [ "$have" != "$wanted" ]; then
    echo "wasm-bindgen-cli $wanted is needed (found: ${have:-none}):" >&2
    echo "  cargo install --locked wasm-bindgen-cli --version $wanted" >&2
    exit 1
fi

# The release profile strips everything, which here would take the section that tells wasm-bindgen which WebAssembly
# features the module uses: only debug information is stripped, and wasm-bindgen leaves out the names after.
CARGO_PROFILE_RELEASE_STRIP=debuginfo cargo build --release -p trilogy-viewer --lib --target wasm32-unknown-unknown
rm -rf web/dist
mkdir -p web/dist
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-dir web/dist/pkg target/wasm32-unknown-unknown/release/trilogy_viewer.wasm
cp web/index.html web/dist/
echo "built web/dist"
