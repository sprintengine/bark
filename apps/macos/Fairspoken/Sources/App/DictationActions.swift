import AppKit
import FairspokenCore

/// What can be done with a dictation in history: copy it, paste it into its app again, open the
/// app, transcribe its kept recording again, correct its text, delete it.
extension AppModel {
    func copy(_ item: TranscriptHistoryItem) {
        TextInserter.copy(item.text)
        notify("Copied")
    }

    /// Brings the dictation's app forward and pastes the text again (left on the clipboard when
    /// the app isn't running or can't take it).
    func pasteAgain(_ item: TranscriptHistoryItem) {
        guard let bundle = item.appBundleId, !item.isBarkNote,
              let app = NSRunningApplication.runningApplications(withBundleIdentifier: bundle).first else {
            TextInserter.copy(item.text)
            notify("Copied: \(DictationText.appName(item)) isn't open")
            return
        }
        app.activate()
        let s = settings.settings
        let name = app.localizedName ?? DictationText.appName(item)
        Task { @MainActor in
            // Wait for the app to come forward; never paste into whatever else is in front.
            for _ in 0..<15 where NSWorkspace.shared.frontmostApplication?.processIdentifier != app.processIdentifier {
                try? await Task.sleep(for: .milliseconds(50))
            }
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == app.processIdentifier else {
                TextInserter.copy(item.text)
                notify("Copied: \(name) didn't come forward")
                return
            }
            switch await TextInserter.deliver(item.text, paste: true, restoreClipboard: s.restoreClipboard,
                                              expectedApp: app.processIdentifier, requireExpectedApp: true) {
            case .pasted: notify("Pasted into \(name)")
            case .copied(let reason): notify(reason)
            case .withdrawn: break
            }
        }
    }

    /// The newest dictation (a note written in Bark isn't one).
    var lastDictation: TranscriptHistoryItem? { history.items.first { !$0.isBarkNote } }

    /// "Paste last dictation" (⌥⇧V, the menu bar, ⌘K): the newest dictation into the app in
    /// front, with Paste again's care. It is pasted only if that app is still in front when ⌘V
    /// goes, and only into a text field; otherwise it is left on the clipboard. From Bark's own
    /// window it goes back to the app it was dictated into. The pill says what happened.
    func pasteLast() {
        guard !dictation.phase.isActive, !pastingLast else { return }
        guard let item = lastDictation else {
            NSSound.beep()
            return
        }
        guard let front = NSWorkspace.shared.frontmostApplication, front.bundleIdentifier != Bundle.main.bundleIdentifier else {
            pasteAgain(item)
            return
        }
        let s = settings.settings
        let name = front.localizedName
        pastingLast = true
        Task { @MainActor in
            defer { pastingLast = false }
            let outcome = await TextInserter.deliver(item.text, paste: true, restoreClipboard: s.restoreClipboard,
                                                     expectedApp: front.processIdentifier, requireExpectedApp: true)
            let delivery: DictationController.Delivery
            switch outcome {
            case .pasted: delivery = .pasted(app: name)
            case .copied(let reason): delivery = .copied(reason)
            case .withdrawn: return
            }
            dictation.announce(.init(text: item.text, words: item.wordCount, delivery: delivery, latencyMs: 0,
                                     placement: .neuralEngine))
        }
    }

    func canOpenApp(_ item: TranscriptHistoryItem) -> Bool {
        guard !item.isBarkNote, let bundle = item.appBundleId else { return false }
        return NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle) != nil
    }

    func openApp(_ item: TranscriptHistoryItem) {
        if let host = item.destinationHost, let url = URL(string: "https://\(host)") {
            NSWorkspace.shared.open(url)
            return
        }
        guard let bundle = item.appBundleId, let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle) else { return }
        NSWorkspace.shared.openApplication(at: url, configuration: NSWorkspace.OpenConfiguration())
    }

    /// Saves a corrected text. The words as heard (`rawText`), when recorded, are kept, so the diff
    /// shows the correction too.
    func correct(_ item: TranscriptHistoryItem, to text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != item.text else { return }
        // Typed over the text as a command ("change Tuesday to Friday", "delete really",
        // "add see you then at the end"): applied to the text, and the change listed with its edits.
        if let result = NoteEditCommand.command(trimmed, for: item.text) {
            history.update(item.id) { entry in
                entry.recordingID = entry.recordingID ?? keptRecordingID(for: item)
                entry.text = result.text
                entry.cleanupEdits = (entry.cleanupEdits ?? []) + result.edits
            }
            notify("Changed")
            return
        }
        history.update(item.id) { entry in
            // Before a correction loses the words that found it, keep its recording's id.
            entry.recordingID = entry.recordingID ?? keptRecordingID(for: item)
            entry.text = trimmed
        }
        notify("Saved")
    }

    /// Deletes a dictation; the selection moves to its neighbour in `visible`, or back to Home.
    func deleteDictation(_ id: String, visible: [TranscriptHistoryItem]) {
        if selectedDictationID == id {
            let index = visible.firstIndex { $0.id == id }
            let neighbour = index.flatMap { i in visible.indices.contains(i + 1) ? visible[i + 1] : i > 0 ? visible[i - 1] : nil }
            selectedDictationID = neighbour?.id
        }
        history.delete(id)
    }

    // MARK: Retry

    /// The id of a dictation's kept post-training recording: the one stored with it, or, for one
    /// kept before that, found by its words and time. Nil when the recording isn't on disk.
    func keptRecordingID(for item: TranscriptHistoryItem) -> String? {
        guard !item.isBarkNote else { return nil }
        let id: String
        if let recordingID = item.recordingID {
            id = recordingID
        } else {
            let created = item.createdAt / 1000
            guard let entry = training.entries.first(where: { e in
                abs(e.createdAt - created) <= 300 && (e.finalText == item.text || (item.rawText != nil && e.rawText == item.rawText))
            }) else { return nil }
            id = entry.id
        }
        return FileManager.default.fileExists(atPath: training.audioURL(for: id).path) ? id : nil
    }

    func canRetry(_ item: TranscriptHistoryItem) -> Bool { keptRecordingID(for: item) != nil }

    /// Sends the kept recording to the chosen server again (and to this Mac's own server if a
    /// chosen host fails), and replaces the dictation's text. It isn't pasted anywhere.
    func retry(_ item: TranscriptHistoryItem) {
        guard !retryingDictations.contains(item.id) else { return }
        guard let recordingID = keptRecordingID(for: item) else {
            notify("No recording was kept for this one")
            return
        }
        guard let wav = try? Data(contentsOf: training.audioURL(for: recordingID)) else {
            notify("The kept recording couldn't be read")
            return
        }
        let s = settings.settings
        let chosen: TranscriptionServer
        do {
            chosen = try ServerRouting.chosen(settings: s, remoteToken: settings.remoteToken, thisMac: server.server)
        } catch {
            notify(error.localizedDescription)
            return
        }
        // The style it had, or what the rules give its app now. Nothing is pasted, so only the
        // text changes (a note keeps the notes style).
        let destination = DictationDestination(bundleID: item.appBundleId, appName: item.appName)
        let resolution = item.styleID.map { StyleResolution(style: $0, reason: item.styleReason ?? "As before", source: .dictation) }
            ?? s.styleRules.resolve(destination)
        let request = TranscriptionRequest.dictation(settings: s, resolution: resolution,
                                                     destination: item.appBundleId == nil ? nil : destination)
        let fallback = ServerRouting.fallback(for: chosen, thisMac: server.server)
        let timeout = Duration.seconds(s.remoteTimeoutSeconds + 30)
        retryingDictations.insert(item.id)
        Task { @MainActor in
            defer { retryingDictations.remove(item.id) }
            do {
                let output: TranscriptionOutput
                do {
                    output = try await RemoteBatchClient(server: chosen, request: request).transcribe(wav: wav, timeout: timeout)
                } catch where fallback != nil && DictationRetryPolicy.isRetryable(error) {
                    output = try await RemoteBatchClient(server: fallback!, request: request).transcribe(wav: wav, timeout: timeout)
                }
                let answer = output.answer
                history.update(item.id) { entry in
                    entry.recordingID = recordingID
                    entry.rawText = answer.rawText
                    entry.text = answer.text
                    entry.model = output.model
                    entry.backend = output.backend
                    entry.location = output.placement == .remoteHost ? "remote-host" : "local"
                    entry.timings = DictationTimings(transcribeMs: output.roundTripMs, speechModelMs: answer.timings.transcribeMs, totalMs: 0)
                    entry.cleanupEdits = answer.edits
                    entry.cleanupMs = answer.timings.cleanupMs
                    entry.style = resolution.style.rawValue
                    entry.styleReason = resolution.reason
                }
                notify("Transcribed again with \(SpeechModelCatalog.model(id: output.model)?.shortName ?? output.model)")
            } catch RemoteTranscriptionError.noSpeech {
                notify("No words this time")
            } catch {
                notify(error.localizedDescription)
            }
        }
    }

    /// Says what an action did, for a moment, under the actions card (and to VoiceOver).
    func notify(_ message: String) {
        dictationNotice = message
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested,
                             userInfo: [.announcement: message, .priority: NSAccessibilityPriorityLevel.high.rawValue])
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(2.2))
            if dictationNotice == message { dictationNotice = nil }
        }
    }
}

extension AppModel {
    /// Saves Home's composer as a note. Dictations made into it (`replacing`) whose words are still
    /// in it are folded into the note rather than kept twice. Returns the note's id.
    func saveNote(_ text: String, replacing sources: [String]) -> String? {
        let folded = sources.compactMap { history.item($0) }.filter { $0.isBarkNote && text.contains($0.text) }
        guard let id = history.addNote(text) else { return nil }
        for source in folded where source.id != id { history.delete(source.id) }
        return id
    }
}
