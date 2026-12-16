// swift-tools-version: 6.2
// Speech recognition on the Apple Neural Engine, shared by Bark (the dictation client)
// and Bark Server. Absorbs engine API churn in one place; both engines are pinned exactly.
//
//   FairspokenSpeech   Parakeet through FluidAudio (Core ML): the client's engine and the
//                      server's worker pool. The only code that touches FluidAudio.
//   FairspokenWhisper  Whisper through WhisperKit (Core ML), the model store under
//                      Application Support, and the host backend that serves Whisper in the
//                      Mac app's own host. The only code that touches WhisperKit; Bark Server
//                      doesn't link it.
//   FairspokenSpeechHost  The transcription host's speech engine (`FluidAudioBackend`), which
//                      Bark Server's host and the host inside the Mac app both run.
import PackageDescription

let package = Package(
    name: "FairspokenSpeech",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "FairspokenSpeech", targets: ["FairspokenSpeech"]),
        .library(name: "FairspokenWhisper", targets: ["FairspokenWhisper"]),
        .library(name: "FairspokenSpeechHost", targets: ["FairspokenSpeechHost"]),
    ],
    dependencies: [
        // No traits: this leaves out FluidAudio's NeMo text normalisation, a prebuilt Rust
        // static library that Bark doesn't use and whose Rust runtime would clash with
        // bark-core's at link time. It also makes the apps about 8 MB smaller.
        .package(url: "https://github.com/FluidInference/FluidAudio.git", exact: "0.17.5", traits: []),
        .package(url: "https://github.com/argmaxinc/WhisperKit.git", exact: "1.1.1"),
        .package(path: "../FairspokenCore"),
        .package(path: "../FairspokenHost"),
    ],
    targets: [
        .target(name: "FairspokenSpeech", dependencies: [
            .product(name: "FluidAudio", package: "FluidAudio"),
            "FairspokenCore",
        ]),
        .target(name: "FairspokenWhisper", dependencies: [
            "FairspokenSpeech",
            "FairspokenCore",
            .product(name: "WhisperKit", package: "WhisperKit"),
            .product(name: "FairspokenHost", package: "FairspokenHost"),
            "FairspokenSpeechHost",
        ]),
        .target(name: "FairspokenSpeechHost", dependencies: [
            "FairspokenSpeech",
            "FairspokenCore",
            .product(name: "FairspokenHost", package: "FairspokenHost"),
        ]),
        // Opt-in checks against real models (skipped unless FAIRSPOKEN_REAL_MODEL_LINK or
        // FAIRSPOKEN_REAL_WHISPER is set); not part of scripts/test.sh.
        .testTarget(name: "FairspokenSpeechTests", dependencies: [
            "FairspokenSpeech",
            "FairspokenWhisper",
            "FairspokenSpeechHost",
            "FairspokenCore",
            .product(name: "FairspokenHost", package: "FairspokenHost"),
            .product(name: "FluidAudio", package: "FluidAudio"),
        ]),
    ]
)
