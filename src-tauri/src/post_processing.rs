use crate::settings::Settings;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranscriptPostProcessResult {
    pub text: String,
    pub corrections_applied: usize,
}

/// The deterministic text steps for a desktop dictation, through the shared
/// pipeline (`bark_core::pipeline`): the dictionary, the tidy, the user's
/// corrections and snippets. It runs whether or not a polish pass ran: it is
/// the whole cleanup when polish is off, and a pass that tripped a guard
/// contributes its raw tail. The tidy leaves casing at the start of the text
/// alone, because the caret decides it (`bark_core::cursor::adjust_for_caret`).
pub fn apply_transcript_post_processing(
    transcript: &str,
    settings: &Settings,
) -> TranscriptPostProcessResult {
    if !settings.post_process {
        return TranscriptPostProcessResult {
            text: transcript.to_string(),
            corrections_applied: 0,
        };
    }
    let processed = bark_core::pipeline::process(transcript, &dictation(transcript, settings));
    TranscriptPostProcessResult {
        text: processed.text,
        corrections_applied: processed.corrections_applied,
    }
}

/// What the shared pipeline needs from the desktop settings.
pub fn dictation(transcript: &str, settings: &Settings) -> bark_core::pipeline::Dictation {
    bark_core::pipeline::Dictation {
        language: settings.language.clone(),
        style: bark_core::style::Style::Clean,
        cleanup: bark_core::transcript_cleanup::CleanupOptions::TIDY,
        vocabulary: settings.vocabulary_hints.clone(),
        kept_terms: crate::vocabulary_packs::capitalised_terms(transcript, settings),
        corrections: settings
            .transcript_corrections
            .iter()
            .map(|c| bark_core::corrections::Correction {
                enabled: c.enabled,
                from: c.from.clone(),
                to: c.to.clone(),
                case_sensitive: c.case_sensitive,
                whole_phrase: c.whole_phrase,
                models: c.models.clone(),
            })
            .collect(),
        snippets: settings
            .snippets
            .iter()
            .map(|s| bark_core::corrections::Snippet {
                enabled: s.enabled,
                trigger: s.trigger.clone(),
                expansion: s.expansion.clone(),
            })
            .collect(),
        speech_model: settings.speech_model_id(),
        allows_multiline: true,
        allows_rich_text: false,
        layout: false,
        spoken_cues: true,
    }
}

#[cfg(test)]
mod tests {
    use super::apply_transcript_post_processing;
    use crate::settings::{Settings, Snippet, TranscriptCorrection};

    #[test]
    fn applies_case_insensitive_phrase_correction() {
        let settings = settings_with_corrections(vec![TranscriptCorrection {
            enabled: true,
            from: "fair spoken".to_string(),
            to: "Fairspoken".to_string(),
            case_sensitive: false,
            whole_phrase: true,
            ..TranscriptCorrection::default()
        }]);

        let result = apply_transcript_post_processing("Open fair spoken settings.", &settings);

        assert_eq!(result.text, "Open Fairspoken settings.");
        assert_eq!(result.corrections_applied, 1);
    }

    #[test]
    fn whole_phrase_correction_does_not_replace_inside_words() {
        let settings = settings_with_corrections(vec![TranscriptCorrection {
            enabled: true,
            from: "app".to_string(),
            to: "application".to_string(),
            case_sensitive: false,
            whole_phrase: true,
            ..TranscriptCorrection::default()
        }]);

        let result = apply_transcript_post_processing("The app maps happen.", &settings);

        assert_eq!(result.text, "The application maps happen.");
        assert_eq!(result.corrections_applied, 1);
    }

    #[test]
    fn strips_filler_noises_without_counting_them_as_corrections() {
        let settings = Settings {
            language: "en".to_string(),
            ..Settings::default()
        };

        let result = apply_transcript_post_processing(
            "Um, let's get rid of channels, at least for now. Mm-hmm.",
            &settings,
        );

        assert_eq!(result.text, "Let's get rid of channels, at least for now.");
        assert_eq!(result.corrections_applied, 0);
    }

    #[test]
    fn disabled_post_processing_skips_corrections() {
        let mut settings = settings_with_corrections(vec![TranscriptCorrection {
            enabled: true,
            from: "toury".to_string(),
            to: "Tauri".to_string(),
            case_sensitive: false,
            whole_phrase: true,
            ..TranscriptCorrection::default()
        }]);
        settings.post_process = false;

        let result = apply_transcript_post_processing("toury app", &settings);

        assert_eq!(result.text, "toury app");
        assert_eq!(result.corrections_applied, 0);
    }

    #[test]
    fn model_scoped_correction_only_applies_to_its_speech_models() {
        let mut settings = settings_with_corrections(vec![TranscriptCorrection {
            from: "cloud code".to_string(),
            to: "Claude Code".to_string(),
            models: vec!["parakeet-tdt-0.6b-v2".to_string()],
            ..TranscriptCorrection::default()
        }]);
        settings.model = crate::models::SttModel::ParakeetV2;
        assert_eq!(
            apply_transcript_post_processing("Ask cloud code.", &settings).text,
            "Ask Claude Code."
        );

        settings.model = crate::models::SttModel::Parakeet;
        assert_eq!(
            apply_transcript_post_processing("Ask cloud code.", &settings).text,
            "Ask cloud code."
        );
    }

    #[test]
    fn expands_snippet_trigger_phrase() {
        let settings = Settings {
            snippets: vec![Snippet {
                enabled: true,
                trigger: "my email".to_string(),
                expansion: "jane@example.com".to_string(),
            }],
            ..Settings::default()
        };

        let result = apply_transcript_post_processing("Send it to my email please.", &settings);

        assert_eq!(result.text, "Send it to jane@example.com please.");
        assert_eq!(result.corrections_applied, 1);
    }

    #[test]
    fn disabled_snippet_is_not_expanded() {
        let settings = Settings {
            snippets: vec![Snippet {
                enabled: false,
                trigger: "my email".to_string(),
                expansion: "jane@example.com".to_string(),
            }],
            ..Settings::default()
        };

        let result = apply_transcript_post_processing("Send it to my email please.", &settings);

        assert_eq!(result.text, "Send it to my email please.");
        assert_eq!(result.corrections_applied, 0);
    }

    fn settings_with_corrections(corrections: Vec<TranscriptCorrection>) -> Settings {
        Settings {
            transcript_corrections: corrections,
            ..Settings::default()
        }
    }
}
