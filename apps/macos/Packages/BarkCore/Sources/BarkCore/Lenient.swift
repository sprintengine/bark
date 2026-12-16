import Foundation

extension KeyedDecodingContainer {
    /// The value for `key`, or nil when it is missing or malformed, so that one bad field in
    /// settings does not reset the rest.
    func lenient<T: Decodable>(_ type: T.Type, _ key: Key) -> T? {
        (try? decodeIfPresent(type, forKey: key)) ?? nil
    }
}

/// Decodes an array element, or nil when it is malformed, so that one bad rule does not drop the
/// rest.
struct LenientElement<T: Decodable>: Decodable {
    var value: T?
    init(from decoder: Decoder) throws { value = try? T(from: decoder) }
}
