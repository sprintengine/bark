// swift-tools-version: 6.2
// bark-core, the Rust text pipeline, for the Mac apps: the dictionary, cleanup,
// spoken forms, corrections and snippets, styles and their layouts. The Rust
// library and its UniFFI bindings are build products of
// scripts/build-bark-core.sh, which build.sh and test.sh run first. This package
// adds the Swift names, methods and Codable conformances that the apps use.
import PackageDescription

let package = Package(
    name: "BarkCore",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "BarkCore", targets: ["BarkCore"])
    ],
    targets: [
        .binaryTarget(name: "BarkCoreFFI", path: "BarkCoreFFI.xcframework"),
        // The library links ONNX Runtime for the cleanup tagger, which is C++.
        .target(name: "BarkCore", dependencies: ["BarkCoreFFI"], linkerSettings: [.linkedLibrary("c++")]),
        .testTarget(name: "BarkCoreTests", dependencies: ["BarkCore"]),
    ]
)
