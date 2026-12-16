//! Generates the Swift bindings: `apps/macos/scripts/build-bark-core.sh` runs
//! it on the built library.

fn main() {
    uniffi::uniffi_bindgen_main()
}
