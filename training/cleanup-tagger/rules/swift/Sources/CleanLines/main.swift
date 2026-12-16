import FairspokenCore

// The app's full cleanup, except spoken symbols and amounts ("fifty euros" as
// "€50"), which rewrite words rather than remove them and which the tagger
// leaves to the rules. Each output line escapes backslashes and line breaks.
var options = CleanupOptions.full
options.spokenSymbols = false
while let line = readLine(strippingNewline: true) {
    let cleaned = TranscriptCleanup.clean(line, options: options).text
    print(cleaned.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\n", with: "\\n"))
}
