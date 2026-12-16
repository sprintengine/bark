//! Tests of the cleanup that the corpus in `shared/cleanup-conformance` does
//! not cover: the tidy that the polish model and the host use, the punctuation
//! rules, and edits.

use super::*;

fn tidy_plain(text: &str, language: &str) -> String {
    tidy(text, language, &[])
}

fn clean_en(text: &str) -> CleanupOutput {
    clean(text, CleanupOptions::FULL, &StageOptions::new("en"))
}

#[test]
fn strips_trailing_non_speech_sentences() {
    assert_eq!(
        tidy_plain(
            "And review it for its soundness, architectural Robustness. Mm-hmm.",
            "en"
        ),
        "And review it for its soundness, architectural Robustness."
    );
    assert_eq!(
        tidy_plain("at least for now. Mm hmm.", "en"),
        "at least for now."
    );
}

#[test]
fn filler_hands_its_capital_and_period_on() {
    assert_eq!(
        tidy_plain("Um, so I think we ship.", "en"),
        "So I think we ship."
    );
    assert_eq!(
        tidy_plain("we could try, uh. Then we stop", "en"),
        "we could try. Then we stop"
    );
    assert_eq!(
        tidy_plain("I was thinking uh that we could er ship", "en"),
        "I was thinking that we could ship"
    );
}

#[test]
fn language_gated_fillers_survive_other_languages() {
    assert_eq!(tidy_plain("um dia de sol uh", "pt"), "um dia de sol");
    assert_eq!(tidy_plain("um dia de sol", "auto"), "um dia de sol");
}

#[test]
fn text_without_fillers_is_returned_untouched() {
    let text = "We have two goals:\n1. Fix the  login bug\n2. Write docs";
    assert_eq!(tidy_plain(text, "en"), text);
}

#[test]
fn tidy_repairs_what_speech_leaves_behind() {
    for (raw, tidied) in [
            // Stray periods and capitals around a pause.
            (
                "how long the Transcription takes, how long the transcription model takes. and the rest",
                "how long the transcription takes, how long the transcription model takes and the rest",
            ),
            // "polished" is no evidence that "Polish" is an ordinary word.
            (
                "Find out what the Polish got wrong. and what had to be polished.",
                "Find out what the Polish got wrong and what had to be polished.",
            ),
            (
                "we give them some sentences and then we can train the model. based on that. Could that work?",
                "we give them some sentences and then we can train the model based on that. Could that work?",
            ),
            (
                "only in the text box because you know, the the text box Where it polishes.",
                "only in the text box because the text box where it polishes.",
            ),
            // Restarted phrases; the second attempt is the one that continues.
            (
                "So we don't need to worry about the So we don't need to worry about the ads yet.",
                "So we don't need to worry about the ads yet.",
            ),
            ("show it as a new a new conversation", "show it as a new conversation"),
            ("I have been using it for a For a time.", "I have been using it for a time."),
            // Split contraction.
            ("I d like to know if that works.", "I'd like to know if that works."),
        ] {
            assert_eq!(tidy(raw, "en", &[]), tidied);
        }
}

#[test]
fn tidy_leaves_meaning_alone() {
    for text in [
        "Do you know, I think it works.",
        "No. No. That is very very wrong.",
        "Ask Claude about Railway. Then tell Sam.",
        "We need version 2.4 of settings.json e.g. the new one.",
        "We have two goals:\n1. Fix the  login bug\n2. Write docs",
        "I think I'll ask Hypercube Labs about Canvas MCP today.",
    ] {
        assert_eq!(tidy(text, "en", &[]), text, "{text}");
    }
    // Word rules are English; structure rules are not.
    assert_eq!(
        tidy("sabes, you know, que si", "es", &[]),
        "sabes, you know, que si"
    );
}

#[test]
fn names_that_are_also_words_keep_their_capital() {
    for text in [
        "Ask Will whether he will come.",
        "Tell Bill the bill is paid.",
        "I asked Mark to mark it and Grace said grace.",
        "Maybe May may come too.",
    ] {
        assert_eq!(tidy(text, "en", &[]), text, "{text}");
    }
}

#[test]
fn dictionary_and_pack_terms_keep_their_capital() {
    // "Transcription" seen lowercase is lowered, unless it is a term.
    let text = "how the Transcription takes, how the transcription model takes";
    assert_eq!(
        tidy(text, "en", &[]),
        "how the transcription takes, how the transcription model takes"
    );
    assert_eq!(tidy(text, "en", &["Transcription".to_string()]), text);
    // Continuation words that make up a multi-word term stay too.
    let text = "we shipped it with The Who playing";
    assert_eq!(tidy(text, "en", &[]), "we shipped it with the who playing");
    assert_eq!(tidy(text, "en", &["The Who".to_string()]), text);
    // A lowercase dictionary term gives no capital to keep.
    assert_eq!(
        tidy("ask Will and will", "en", &["will".to_string()]),
        "ask Will and will"
    );
}

#[test]
fn clean_records_each_change_in_transcript_order() {
    let output = clean_en("um I said, you know, the the plan works");
    assert_eq!(output.text, "I said the plan works");
    let kinds: Vec<EditKind> = output.edits.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![EditKind::Filler, EditKind::Filler, EditKind::Repetition]
    );
}

#[test]
fn a_line_that_would_be_emptied_is_restored() {
    assert_eq!(clean_en("Um.").text, "Um.");
    assert_eq!(
        remove_disfluencies("Hello there.\nUm.", &StageOptions::new("en")),
        "Hello there.\nUm."
    );
}

#[test]
fn spoken_commands_run_before_the_deletions() {
    assert_eq!(
        clean_en("um the list new line uh the second item").text,
        "The list\nThe second item"
    );
}

fn deletions_with(text: &str, terms: &[&str]) -> String {
    let options = StageOptions {
        language: "en".into(),
        dictionary: terms.iter().map(|t| DictionaryEntry::new(t)).collect(),
        ..StageOptions::default()
    };
    remove_disfluencies(text, &options)
}

#[test]
fn the_guard_keeps_terms_that_nothing_replaces() {
    // A stutter or a filler that is part of a term is never removed.
    assert_eq!(
        deletions_with("We hired the the With With crew.", &["With With"]),
        "We hired the With With crew."
    );
    assert_eq!(
        deletions_with("Ask Um Bongo now.", &["Um Bongo"]),
        "Ask Um Bongo now."
    );
    // A cue correction may swap one term for another, written as the term.
    assert_eq!(
        deletions_with("Deploy to brk, sorry, to npm.", &["brk", "npm"]),
        "Deploy to npm."
    );
    // But not lose a term to an ordinary word.
    assert_eq!(
        deletions_with("Deploy to Tidewell, sorry, to Cork.", &["Tidewell"]),
        "Deploy to Tidewell, sorry, to Cork."
    );
}

#[test]
fn a_cue_correction_crosses_only_the_sentence_end_before_its_cue() {
    assert_eq!(
        deletions_with("See you on Tuesday. Sorry, Wednesday.", &[]),
        "See you on Wednesday."
    );
    assert_eq!(
        deletions_with("It is 5. Then 6, sorry, 7.", &[]),
        "It is 5. Then 7."
    );
}
