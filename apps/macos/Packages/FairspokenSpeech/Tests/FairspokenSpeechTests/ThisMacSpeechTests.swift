import FairspokenCore
import FairspokenWhisper
import Testing

/// The Mac app's own host serves every speech model that the app offers.
@Suite("This Mac's speech engines")
struct ThisMacSpeechTests {
    @Test func everyModelTheAppOffersHasAnEngine() {
        let backend = ThisMacSpeech.backend()
        #expect(Set(backend.catalog.map(\.id)) == Set(SpeechModelCatalog.all.map(\.id)))
        for model in SpeechModelCatalog.all {
            #expect(backend.backendName(for: model.id) == (model.engine == .whisper ? "whisper" : "parakeet"))
        }
    }
}
