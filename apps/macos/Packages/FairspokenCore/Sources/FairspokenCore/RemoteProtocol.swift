import Foundation

/// Paths, headers and error messages of the transcription host protocol (protocol 2,
/// `src-tauri/src/host/PROTOCOL.md`). The options of a transcription travel in its request
/// frame (`TranscriptionRequest`), not in headers.
public enum RemoteProtocol {
    public static let healthPath = "v1/health"
    public static let statsPath = "v1/stats"
    public static let eventsPath = "v1/events"
    public static let configPath = "v1/config"
    public static let streamPath = "v1/transcriptions/stream"
    public static let batchPath = "v1/transcriptions"
    public static let livePath = "v1/transcriptions/live"
    /// The content type of a body that starts with a request frame.
    public static let transcriptionContentType = "application/vnd.fairspoken.transcription"

    public static func authHeaders(token: String) -> [String: String] {
        let token = token.trimmingCharacters(in: .whitespacesAndNewlines)
        return token.isEmpty ? [:] : ["Authorization": "Bearer \(token)"]
    }

    /// Builds the user-facing error for a non-2xx response, surfacing the host's `{"error": …}` body.
    public static func errorMessage(statusCode: Int, body: Data?) -> String {
        let display = statusDisplay(statusCode)
        var serverMessage: String?
        if let body, let object = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
           let message = object["error"] as? String,
           !message.trimmingCharacters(in: .whitespaces).isEmpty {
            serverMessage = message
        }
        if let serverMessage {
            return "The transcription server returned an error (\(display)): \(serverMessage)"
        }
        return "The transcription server returned an error: \(display)"
    }

    /// `"429 Too Many Requests"`, matching reqwest's `StatusCode` display.
    public static func statusDisplay(_ code: Int) -> String {
        let reasons: [Int: String] = [
            400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found",
            408: "Request Timeout", 409: "Conflict", 413: "Payload Too Large", 429: "Too Many Requests",
            500: "Internal Server Error", 502: "Bad Gateway", 503: "Service Unavailable", 504: "Gateway Timeout",
        ]
        if let reason = reasons[code] { return "\(code) \(reason)" }
        return "\(code) \(HTTPURLResponse.localizedString(forStatusCode: code).capitalized)"
    }
}

public struct RemoteHealth: Codable, Sendable, Equatable {
    public var ok: Bool
    public var mode: String
    public var backend: String
    public var serverVersion: String?
}
