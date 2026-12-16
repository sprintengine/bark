import Foundation
import Synchronization
import Testing
@testable import FairspokenCore

@Suite("Live text")
struct LiveTranscriptTests {
    // MARK: Joining pieces

    @Test func joinsPiecesWithSingleSpaces() {
        #expect(LiveTranscript.join(["Please send", "  the letter\ntoday. "]) == "Please send the letter today.")
        #expect(LiveTranscript.join(["", "  ", "Hello."]) == "Hello.")
        #expect(LiveTranscript.join([]) == "")
    }

    @Test func dropsTheFullStopOfAPieceCutMidSentence() {
        #expect(LiveTranscript.join(["mild shortness.", "of breath when climbing stairs."])
            == "mild shortness of breath when climbing stairs.")
    }

    @Test func keepsRealSentenceEnds() {
        #expect(LiveTranscript.join(["Book it.", "Then call Anna."]) == "Book it. Then call Anna.")
        #expect(LiveTranscript.join(["Wait for it...", "now go"]) == "Wait for it... now go")
        #expect(LiveTranscript.join(["Is it ready?", "yes"]) == "Is it ready? yes")
        #expect(LiveTranscript.join(["in.", "10 days"]) == "in. 10 days")
    }

    // MARK: Fitting the pill

    @Test func shortTextIsShownWhole() {
        #expect(LiveTranscript.displayTail("  hello   world ", maxCharacters: 40) == "hello world")
        #expect(LiveTranscript.displayTail("hello", maxCharacters: 5) == "hello")
    }

    @Test func longTextKeepsTheNewestWholeWords() {
        let text = "The patient reports a dry cough for two weeks with no fever"
        #expect(LiveTranscript.displayTail(text, maxCharacters: 22) == "…weeks with no fever")
        let tail = LiveTranscript.displayTail(text, maxCharacters: 24)
        #expect(tail == "…two weeks with no fever")
        #expect(tail.count <= 24)
        #expect(text.hasSuffix(tail.dropFirst()))
    }

    @Test func aCutOnASpaceKeepsTheWholeNextWord() {
        // "abc def ghi" with 8 characters: the 7 kept are "def ghi", already a word boundary.
        #expect(LiveTranscript.displayTail("abc def ghi", maxCharacters: 8) == "…def ghi")
    }

    @Test func oneLongWordIsCutMidWord() {
        let tail = LiveTranscript.displayTail("supercalifragilistic", maxCharacters: 8)
        #expect(tail == "…ilistic")
        #expect(tail.count == 8)
    }

    @Test func tinyBudgetsShowNothing() {
        #expect(LiveTranscript.displayTail("hello", maxCharacters: 1) == "")
        #expect(LiveTranscript.displayTail("hello", maxCharacters: 0) == "")
    }

    @Test func quietDetection() {
        #expect(LiveTranscript.isQuiet([]))
        #expect(LiveTranscript.isQuiet([Float](repeating: 0.0005, count: 1600)[...]))
        #expect(!LiveTranscript.isQuiet(tone(seconds: 0.1)[...]))
    }

    // MARK: Segmenting

    @Test func segmenterWaitsFor12Seconds() {
        #expect(LiveSegmenter().cutPoint(tone(seconds: 11.9)[...], sampleRate: 16_000) == nil)
    }

    @Test func segmenterCutsAtThePause() {
        var audio = tone(seconds: 13)
        let pause = Int(9.5 * 16_000)
        for i in pause..<(pause + 1600) { audio[i] = 0 }
        let cut = LiveSegmenter().cutPoint(audio[...], sampleRate: 16_000)
        #expect(cut.map { (pause..<(pause + 1600)).contains($0) } == true)
    }

    @Test func segmenterWorksOnSlices() {
        var audio = tone(seconds: 20)
        let pause = Int(16 * 16_000)
        for i in pause..<(pause + 800) { audio[i] = 0 }
        let slice = audio[(8 * 16_000)...]  // starts mid-array, as the live tail does
        let cut = LiveSegmenter().cutPoint(slice, sampleRate: 16_000)
        #expect(cut.map { (8 * 16_000 + $0) >= pause && (8 * 16_000 + $0) < pause + 800 } == true)
    }

    // MARK: Live text from the server

    @Test func partialsShowTheCommittedTextThenTheTentativeText() throws {
        let partial = try #require(LiveTextEvent(SSEEvent(type: "partial", data: #"{"revision":3,"committed":"mild shortness.","tentative":"of breath"}"#)))
        #expect(partial == .partial(revision: 3, committed: "mild shortness.", tentative: "of breath"))
        #expect(partial.text == "mild shortness of breath")
        #expect(LiveTextEvent(SSEEvent(type: "partial", data: #"{"revision":1,"committed":"","tentative":"Hello"}"#))?.text == "Hello")
        #expect(LiveTextEvent(SSEEvent(type: "final", data: #"{"text":"Hello."}"#)) == .final)
        #expect(LiveTextEvent(SSEEvent(type: "error", data: #"{"status":404,"error":"No stream with this id"}"#))
                == .error(status: 404, message: "No stream with this id"))
        #expect(LiveTextEvent(SSEEvent(type: "something-new", data: "{}")) == nil)
        // This app never asks for polish, so it has no use for the text without it, and skips the event.
        #expect(LiveTextEvent(SSEEvent(type: "cleaned", data: #"{"text":"Hello."}"#)) == nil)
        #expect(LiveTextEvent(SSEEvent(type: "partial", data: "not json")) == nil)
        #expect(LiveTextEvent.final.text == nil)
    }

}

private func tone(seconds: Double) -> [Float] {
    (0..<Int(seconds * 16_000)).map { Float(sin(Double($0) / 8)) * 0.2 }
}
