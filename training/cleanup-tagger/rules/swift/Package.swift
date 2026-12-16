// swift-tools-version: 6.2
// Runs the macOS app's deterministic cleanup (`TranscriptCleanup.clean`) over
// transcripts, one per line on stdin, so that eval.py can compare the tagger
// with the rules that ship. Build it outside the repository:
//
//     swift build -c release --package-path rules/swift --scratch-path <dir>
import PackageDescription

let package = Package(
    name: "CleanLines",
    platforms: [.macOS(.v26)],
    dependencies: [.package(path: "../../../../apps/macos/Packages/FairspokenCore")],
    targets: [
        .executableTarget(name: "CleanLines", dependencies: [.product(name: "FairspokenCore", package: "FairspokenCore")])
    ]
)
