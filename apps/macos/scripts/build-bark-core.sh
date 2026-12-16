#!/usr/bin/env bash
# Builds bark-core, the Rust text pipeline, for the Mac apps:
#   1. the static library of crates/bark-core-ffi for Apple silicon (release);
#   2. the Swift bindings that UniFFI generates from that library;
#   3. Packages/BarkCore/BarkCoreFFI.xcframework, which wraps the library and
#      its C header for the BarkCore Swift package.
# The XCFramework and the generated Swift file are build products: they are
# not in git, and build.sh, test.sh and release.sh run this script first.
# Cargo only rebuilds what changed, so running it again is quick.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$here/../.." && pwd)"
package="$here/Packages/BarkCore"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
command -v cargo >/dev/null || { echo "build-bark-core.sh: cargo missing; install Rust from https://rustup.rs" >&2; exit 1; }
cd "$repo"
target=aarch64-apple-darwin
if command -v rustup >/dev/null; then rustup target add "$target" >/dev/null; fi

# The cleanup tagger's model runtime (ONNX Runtime) is linked in. The hosts load a model
# only when the owner has put one on the Mac (PROTOCOL.md, "The cleanup tagger").
cargo build --manifest-path "$repo/Cargo.toml" -p bark-core-ffi --features tagger --release --target "$target" --quiet
library="$repo/target/$target/release/libbark_core_ffi.a"

generated="$(mktemp -d)"
trap 'rm -rf "$generated"' EXIT
cargo run --manifest-path "$repo/Cargo.toml" -p bark-core-ffi --features cli --bin uniffi-bindgen --release --quiet -- \
  generate --library "$library" --language swift --out-dir "$generated" >/dev/null

mkdir -p "$generated/headers"
cp "$generated/bark_core_ffiFFI.h" "$generated/headers/"
cp "$generated/bark_core_ffiFFI.modulemap" "$generated/headers/module.modulemap"
rm -rf "$package/BarkCoreFFI.xcframework"
xcodebuild -create-xcframework -library "$library" -headers "$generated/headers" \
  -output "$package/BarkCoreFFI.xcframework" >/dev/null
mkdir -p "$package/Sources/BarkCore/Generated"
cp "$generated/bark_core_ffi.swift" "$package/Sources/BarkCore/Generated/bark_core_ffi.swift"
echo "Built $package/BarkCoreFFI.xcframework"
