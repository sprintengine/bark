import FairspokenCore
import Foundation

/// Where a model is on its way to being usable: downloaded, unpacked (a model from a link),
/// compiled for this Mac's Neural Engine, loaded and warmed up.
public enum ModelStage: Sendable, Equatable {
    case downloading(Double)
    /// Unpacking and installing a model downloaded from a link.
    case unpacking
    case compiling
    case loading
    case warming
}
