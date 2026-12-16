#!/usr/bin/env bash
# Builds bark-core, the Rust text pipeline, for the Mac apps:
#   1. the static library of crates/bark-core-ffi for Apple silicon (release);
#   2. the Swift bindings that UniFFI generates from that library;
#   3. Packages/BarkCore/BarkCoreFFI.xcframework, which wraps the library and
#      its C header for the BarkCore Swift package.
# Before it is wrapped, the library is linked into one object that exports
# only the UniFFI functions, so the copy of the Rust standard library inside
# it stays private. Without that step its symbols, such as
# rust_eh_personality, clash with any other Rust static library in the same
# app.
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

cargo build --manifest-path "$repo/Cargo.toml" -p bark-core-ffi --release --target "$target" --quiet
library="$repo/target/$target/release/libbark_core_ffi.a"

generated="$(mktemp -d)"
trap 'rm -rf "$generated"' EXIT
cargo run --manifest-path "$repo/Cargo.toml" -p bark-core-ffi --features cli --bin uniffi-bindgen --release --quiet -- \
  generate --library "$library" --language swift --out-dir "$generated" >/dev/null

# Link the library into one object whose only global symbols are the UniFFI
# functions that the generated Swift calls, then wrap it as a static library
# again. The bindings above are generated from the original library, because
# UniFFI reads its metadata symbols, which this step makes private.
printf '_uniffi_bark_core_ffi_*\n_ffi_bark_core_ffi_*\n' > "$generated/exports"
xcrun ld -r -arch arm64 -platform_version macos 26.0 26.0 -force_load "$library" \
  -exported_symbols_list "$generated/exports" -o "$generated/bark_core_ffi.o"
mkdir -p "$generated/lib"
xcrun libtool -static -no_warning_for_no_symbols -o "$generated/lib/libbark_core_ffi.a" "$generated/bark_core_ffi.o"

mkdir -p "$generated/headers"
cp "$generated/bark_core_ffiFFI.h" "$generated/headers/"
cp "$generated/bark_core_ffiFFI.modulemap" "$generated/headers/module.modulemap"
rm -rf "$package/BarkCoreFFI.xcframework"
xcodebuild -create-xcframework -library "$generated/lib/libbark_core_ffi.a" -headers "$generated/headers" \
  -output "$package/BarkCoreFFI.xcframework" >/dev/null
mkdir -p "$package/Sources/BarkCore/Generated"
cp "$generated/bark_core_ffi.swift" "$package/Sources/BarkCore/Generated/bark_core_ffi.swift"
echo "Built $package/BarkCoreFFI.xcframework"
