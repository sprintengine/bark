//! The optional format classifier: one short model call that labels a site or
//! app no rule knows (`format_context`), made while the user is still
//! speaking and remembered per site or app so each is classified once.
//!
//! Off unless the user turns on "Detect format with AI for unknown apps". It
//! asks the polish model that this computer's server has loaded, on the
//! llama.cpp runtime that the app shares with that server. It never loads a
//! model for it, and never waits past its deadline for a polish pass, so
//! nothing leaves the computer for it. Its input is the app name, window
//! title, site host and field labels; its output is one label. Anything
//! else (a timeout, an unloaded model, an answer that is not a label) is
//! unavailable, and the dictation stays `plain`.

use crate::format_context::{Classifier, ClassifierInput};
use crate::settings::Settings;
use bark_core::polish_input::Format;
use std::time::Instant;
use tauri::{AppHandle, Manager};

const SYSTEM_PROMPT: &str = "You decide how text dictated into an app should be laid out. Reply with one word: email, chat, document, notes, code or plain.
- email: writing or replying to an email
- chat: a chat or direct message
- document: a document, article or long-form page
- notes: a note, list or outline
- code: source code, a code review or an issue comment
- plain: a search box, a form, a prompt to an AI assistant, or anything else";

fn describe(input: &ClassifierInput) -> String {
    [
        ("App", &input.app_name),
        ("Window", &input.window_title),
        ("Site", &input.host),
        ("Field", &input.field),
    ]
    .iter()
    .filter(|(_, value)| !value.trim().is_empty())
    .map(|(label, value)| format!("{label}: {}", value.trim()))
    .collect::<Vec<_>>()
    .join("\n")
}

pub fn messages(input: &ClassifierInput) -> serde_json::Value {
    serde_json::json!([
        {"role":"system", "content":SYSTEM_PROMPT},
        {"role":"user", "content":describe(input)},
    ])
}

/// The label in a model's answer: its first word, if that is a format.
pub fn parse_label(answer: &str) -> Option<Format> {
    let word: String = answer
        .trim()
        .trim_start_matches(|c: char| !c.is_alphabetic())
        .chars()
        .take_while(|c| c.is_alphabetic())
        .collect();
    Format::from_id(&word.to_lowercase())
}

/// The classifier for this recording, or `None` when the user has not turned
/// it on (or polish is off).
pub fn for_settings(app: &AppHandle, settings: &Settings) -> Option<Classifier> {
    if !settings.polish_enabled || !settings.format_ai_detection {
        return None;
    }
    let model = settings.polish_model.clone();
    let app = app.clone();
    Some(Box::new(move |input: &ClassifierInput, deadline: Instant| {
        let services = app.state::<crate::AppServices>();
        let answer = services
            .local_models
            .complete_short(&model, messages(input), 4, deadline)?;
        // Never the answer itself: it could repeat the window title, and
        // the reason is stored with the dictation.
        parse_label(&answer).ok_or_else(|| "the answer was not a label".to_string())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_parse_to_a_label_or_nothing() {
        assert_eq!(parse_label("email"), Some(Format::Email));
        assert_eq!(parse_label(" Document."), Some(Format::Document));
        assert_eq!(parse_label("**chat**"), Some(Format::Chat));
        assert_eq!(parse_label("notes\n"), Some(Format::Notes));
        assert_eq!(parse_label("It looks like email"), None);
        assert_eq!(parse_label(""), None);
    }

    #[test]
    fn the_model_sees_only_the_four_inputs() {
        let input = ClassifierInput {
            key: "site:intranet.example.com".into(),
            app_name: "Google Chrome".into(),
            window_title: "Team wiki".into(),
            host: "intranet.example.com".into(),
            field: String::new(),
        };
        let messages = messages(&input);
        assert_eq!(
            messages[1]["content"],
            "App: Google Chrome\nWindow: Team wiki\nSite: intranet.example.com"
        );
        assert_eq!(messages.as_array().unwrap().len(), 2);
    }
}
