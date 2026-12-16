//! The styles, their layouts, the style rules, the whole pipeline, spoken
//! symbols, the dictionary stage's casing and the user's corrections, through
//! the public API. These are the tests that the Mac app had for the same code
//! when it was written in Swift.

use bark_core::corrections::{apply_corrections, Correction};
use bark_core::dictionary_match::apply_dictionary;
use bark_core::dictionary_match::DictionaryEntry;
use bark_core::pipeline::{process, Dictation, Processed};
use bark_core::style::{
    AppStyleRule, Destination, RuleTarget, SiteStyleRule, Style, StyleCategory, StyleRules,
    StyleSource,
};
use bark_core::transcript_cleanup::{
    clean, CleanupEdit, CleanupOptions, CleanupSettings, EditKind, StageOptions,
};

fn dictation(style: Style, settings: CleanupSettings) -> Dictation {
    Dictation {
        language: "en".into(),
        style,
        cleanup: style.cleanup_options().restricted_by(settings),
        speech_model: "parakeet-tdt-0.6b-v3".into(),
        allows_multiline: true,
        allows_rich_text: true,
        layout: true,
        spoken_cues: settings.spoken_commands,
        ..Dictation::default()
    }
}

fn run_with(raw: &str, style: Style, multiline: bool) -> Processed {
    let mut d = dictation(style, CleanupSettings::default());
    d.allows_multiline = multiline;
    d.allows_rich_text = multiline;
    process(raw, &d)
}

fn run(raw: &str, style: Style) -> Processed {
    run_with(raw, style, true)
}

fn plain(raw: &str, style: Style) -> String {
    run(raw, style).plain_text
}

fn correction(from: &str, to: &str) -> Correction {
    Correction {
        enabled: true,
        from: from.into(),
        to: to.into(),
        case_sensitive: false,
        whole_phrase: true,
        models: Vec::new(),
    }
}

fn app(bundle_id: &str) -> Destination {
    Destination::new(Some(bundle_id.into()), None, None, None, false, false)
}

fn app_named(bundle_id: &str, name: &str) -> Destination {
    Destination::new(
        Some(bundle_id.into()),
        Some(name.into()),
        None,
        None,
        false,
        false,
    )
}

fn page(bundle_id: Option<&str>, url: &str) -> Destination {
    Destination::new(
        bundle_id.map(Into::into),
        None,
        None,
        Some(url),
        false,
        false,
    )
}

// Layouts.

#[test]
fn email_greeting_body_and_sign_off() {
    let r = run(
        "Hi Aoife, um, I hope you're well. We can go through them on Thursday, no wait, Friday. Kind regards, Pádraig.",
        Style::Email,
    );
    assert_eq!(
        r.plain_text,
        "Hi Aoife,\n\nI hope you're well. We can go through them on Friday.\n\nKind regards,\nPádraig"
    );
    assert_eq!(
        r.html.as_deref(),
        Some("<div>Hi Aoife,</div><div><br></div><div>I hope you're well. We can go through them on Friday.</div><div><br></div><div>Kind regards,</div><div>Pádraig</div>")
    );
    assert_eq!(
        r.text,
        "Hi Aoife, I hope you're well. We can go through them on Friday. Kind regards, Pádraig."
    );
}

#[test]
fn email_with_title_and_spoken_paragraph() {
    let r = run(
        "Dear Mr Byrne, thank you for your letter. New paragraph. The appointment is confirmed for 3 pm. Many thanks.",
        Style::Email,
    );
    assert_eq!(
        r.plain_text,
        "Dear Mr Byrne,\n\nThank you for your letter.\n\nThe appointment is confirmed for 3 pm.\n\nMany thanks"
    );
    assert_eq!(
        r.html.as_deref(),
        Some("<div>Dear Mr Byrne,</div><div><br></div><div>Thank you for your letter.</div><div><br></div><div>The appointment is confirmed for 3 pm.</div><div><br></div><div>Many thanks</div>")
    );
}

#[test]
fn email_never_invents_a_greeting_or_sign_off() {
    assert_eq!(
        plain("Thanks for the update, see you Friday.", Style::Email),
        "Thanks for the update, see you Friday."
    );
    assert_eq!(
        plain(
            "Can you send the minutes when you get a chance? Thanks for your help with the audit.",
            Style::Email
        ),
        "Can you send the minutes when you get a chance? Thanks for your help with the audit."
    );
    // "Best" alone is not a sign-off. With a name it is.
    assert_eq!(
        plain("See you then. Best.", Style::Email),
        "See you then. Best."
    );
    assert_eq!(
        plain("See you then. Best, Niamh.", Style::Email),
        "See you then.\n\nBest,\nNiamh"
    );
}

#[test]
fn email_topic_paragraphs_only_in_long_bodies() {
    assert_eq!(
        plain(
            "Hello team. The rota is up. Also, the party is on the 19th. Cheers, Niamh.",
            Style::Email
        ),
        "Hello team,\n\nThe rota is up. Also, the party is on the 19th.\n\nCheers,\nNiamh"
    );
    assert_eq!(
        plain(
            "Hello team. The rota is up. It covers December. Also, the party is on the 19th. Separately, can everyone check their leave?",
            Style::Email
        ),
        "Hello team,\n\nThe rota is up. It covers December.\n\nAlso, the party is on the 19th.\n\nSeparately, can everyone check their leave?"
    );
}

#[test]
fn email_in_a_single_line_field_stays_one_line() {
    let r = run_with(
        "Hi Aoife, see you Friday. Thanks, Pádraig.",
        Style::Email,
        false,
    );
    assert_eq!(r.plain_text, "Hi Aoife, see you Friday. Thanks, Pádraig.");
    assert_eq!(r.html, None);
}

#[test]
fn notes_heading_and_bullets() {
    let r = run(
        "Heading: shopping list. Bullet point milk bullet point eggs, bullet point bread and",
        Style::Notes,
    );
    assert_eq!(r.plain_text, "Shopping list\n\n- Milk\n- Eggs\n- Bread");
    assert_eq!(
        r.html.as_deref(),
        Some("<h2>Shopping list</h2><ul><li>Milk</li><li>Eggs</li><li>Bread</li></ul>")
    );
    let removed: Vec<&str> = r
        .edits
        .iter()
        .filter(|e| e.kind == EditKind::Formatting)
        .map(|e| e.removed.as_str())
        .collect();
    assert_eq!(
        removed,
        vec!["Heading:", "Bullet point", "bullet point", "bullet point"]
    );
}

#[test]
fn notes_numbered_list() {
    let r = run(
        "Things to do today. Number one, ring the pharmacy. Number two, send the referral. Number three, book the room.",
        Style::Notes,
    );
    assert_eq!(
        r.plain_text,
        "Things to do today.\n\n1. Ring the pharmacy\n2. Send the referral\n3. Book the room"
    );
    assert_eq!(
        r.html.as_deref(),
        Some("<div>Things to do today.</div><ol><li>Ring the pharmacy</li><li>Send the referral</li><li>Book the room</li></ol>")
    );
}

#[test]
fn a_list_ends_with_its_last_sentence() {
    let r = run(
        "Number one, ring the pharmacy. Number two, book the room. Let me know if that works.",
        Style::Notes,
    );
    assert_eq!(
        r.plain_text,
        "1. Ring the pharmacy\n2. Book the room\n\nLet me know if that works."
    );
    assert_eq!(
        r.html.as_deref(),
        Some("<ol><li>Ring the pharmacy</li><li>Book the room</li></ol><div>Let me know if that works.</div>")
    );
}

#[test]
fn abbreviations_do_not_end_list_items() {
    assert_eq!(
        plain(
            "Number one, ring the pharmacy. Number two, see Dr. Byrne today.",
            Style::Notes
        ),
        "1. Ring the pharmacy\n2. See Dr. Byrne today"
    );
    assert_eq!(
        plain(
            "Number one, ring the pharmacy. Number two, book the room for 9 a.m. tomorrow.",
            Style::Notes
        ),
        "1. Ring the pharmacy\n2. Book the room for 9 a.m. tomorrow"
    );
    assert_eq!(
        plain(
            "Bullet point call Dr. Smith tomorrow. Bullet point ring Mrs. Byrne.",
            Style::Notes
        ),
        "- Call Dr. Smith tomorrow\n- Ring Mrs. Byrne"
    );
    assert_eq!(
        plain(
            "First, update the form. Second, call Mr. Byrne about it.",
            Style::Document
        ),
        "1. Update the form\n2. Call Mr. Byrne about it"
    );
}

#[test]
fn the_spoken_commands_switch_keeps_layout_cues_as_words() {
    let raw = "Heading: shopping list. Bullet point milk bullet point eggs";
    let settings = CleanupSettings {
        spoken_commands: false,
        ..CleanupSettings::default()
    };
    assert_eq!(
        process(raw, &dictation(Style::Notes, settings)).plain_text,
        raw
    );
}

#[test]
fn document_ordinal_list() {
    let r = run(
        "First, we need to update the consent form. Second, the audit is due. Third, the new nurse starts Monday.",
        Style::Document,
    );
    assert_eq!(
        r.plain_text,
        "1. We need to update the consent form\n2. The audit is due\n3. The new nurse starts Monday"
    );
    assert_eq!(
        r.html.as_deref(),
        Some("<ol><li>We need to update the consent form</li><li>The audit is due</li><li>The new nurse starts Monday</li></ol>")
    );
}

#[test]
fn structured_styles_leave_ordinary_words_alone() {
    for raw in [
        "Heading home now.",
        "Add a bullet point here.",
        "She is my number one priority.",
        "First of all, thanks for coming.",
        "The first patient is at nine and the second at four.",
        "Use bullet points for the summary.",
        "We should use bullet points here and keep it short.",
        "Put it in bullet point form.",
    ] {
        assert_eq!(plain(raw, Style::Notes), raw);
        assert_eq!(plain(raw, Style::Document), raw);
    }
}

#[test]
fn html_is_escaped_and_minimal() {
    let r = run(
        "Bullet point fish & chips bullet point <b>bold</b>",
        Style::Notes,
    );
    assert_eq!(
        r.html.as_deref(),
        Some("<ul><li>Fish &amp; chips</li><li>&lt;b&gt;bold&lt;/b&gt;</li></ul>")
    );
    assert!(!r.html.unwrap_or_default().contains("style"));
}

#[test]
fn casual_clean_and_verbatim() {
    assert_eq!(
        plain("Grand, see you at 8 so.", Style::Casual),
        "Grand, see you at 8 so"
    );
    let raw = "um so the the meeting's at 3, sorry, 4.";
    assert_eq!(plain(raw, Style::Casual), "so the meeting's at 4");
    assert_eq!(plain(raw, Style::Clean), "So the meeting's at 4.");
    assert_eq!(plain(raw, Style::Verbatim), raw);
    assert_eq!(run(raw, Style::Clean).html, None);
}

#[test]
fn code_keeps_punctuation_and_identifiers() {
    let r = run(
        "um the getUserName function, uh, returns nil. period",
        Style::Code,
    );
    assert_eq!(r.plain_text, "the getUserName function returns nil.");
    assert_eq!(r.html, None);
}

#[test]
fn spoken_line_breaks_become_spaces_in_single_line_fields() {
    assert_eq!(plain("Milk new line eggs", Style::Clean), "Milk\nEggs");
    assert_eq!(
        run_with("Milk new line eggs", Style::Clean, false).plain_text,
        "Milk Eggs"
    );
}

#[test]
fn format_text_lays_out_cleaned_text() {
    let out = bark_core::layout::format_text(
        "Hi Aoife, see you Friday. Thanks, Pádraig.",
        Style::Email,
        true,
        false,
        true,
    );
    assert_eq!(
        out.plain_text,
        "Hi Aoife,\n\nSee you Friday.\n\nThanks,\nPádraig"
    );
    assert_eq!(out.html, None);
    assert!(out.edits.iter().all(|e| e.kind == EditKind::Formatting));
}

// Style rules.

#[test]
fn a_category_style_replaces_the_built_in_default_for_the_whole_kind() {
    let mut rules = StyleRules::default();
    rules.set_category(StyleCategory::Chat, Style::Clean);
    assert_eq!(
        rules
            .resolve(&app_named("com.tinyspeck.slackmacgap", "Slack"), None)
            .style,
        Style::Clean
    );
    assert_eq!(
        rules
            .resolve(&app_named("com.apple.MobileSMS", "Messages"), None)
            .style,
        Style::Clean
    );
    assert_eq!(
        rules
            .resolve(
                &page(Some("com.apple.Safari"), "https://app.slack.com/client"),
                None
            )
            .style,
        Style::Clean
    );
    // Other kinds, the user's own rules and terminals are untouched.
    assert_eq!(
        rules.resolve(&app("com.apple.mail"), None).style,
        Style::Email
    );
    rules.set_app("com.tinyspeck.slackmacgap", None, Style::Verbatim);
    assert_eq!(
        rules.resolve(&app("com.tinyspeck.slackmacgap"), None).style,
        Style::Verbatim
    );
    assert_eq!(
        rules.resolve(&app("com.apple.Terminal"), None).style,
        Style::Verbatim
    );
    // Its built-in style clears the choice.
    rules.set_category(StyleCategory::Chat, Style::Casual);
    assert!(rules.categories.is_empty());
    assert_eq!(rules.style_for(StyleCategory::Chat), Style::Casual);
}

#[test]
fn categories_round_trip() {
    let mut rules = StyleRules::default();
    rules.set_category(StyleCategory::Email, Style::Clean);
    let json = serde_json::to_string(&rules).unwrap();
    assert_eq!(serde_json::from_str::<StyleRules>(&json).unwrap(), rules);
    let old: StyleRules = serde_json::from_str(r#"{"defaultStyle":"casual"}"#).unwrap();
    assert!(old.categories.is_empty());
    assert_eq!(old.default_style, Style::Casual);
}

#[test]
fn built_in_defaults() {
    let rules = StyleRules::default();
    let mail = rules.resolve(&app_named("com.apple.mail", "Mail"), None);
    assert_eq!(
        (mail.style, mail.reason.as_str()),
        (Style::Email, "Mail rule")
    );
    for (bundle_id, style) in [
        ("com.apple.Notes", Style::Notes),
        ("md.obsidian", Style::Notes),
        ("com.microsoft.Word", Style::Document),
        ("com.tinyspeck.slackmacgap", Style::Casual),
        ("com.apple.MobileSMS", Style::Casual),
        ("com.apple.dt.Xcode", Style::Code),
        ("com.microsoft.VSCode", Style::Code),
        ("com.example.unknown", Style::Clean),
    ] {
        assert_eq!(
            rules.resolve(&app(bundle_id), None).style,
            style,
            "{bundle_id}"
        );
    }
    assert_eq!(
        rules.resolve(&app("com.example.unknown"), None).source,
        StyleSource::Global
    );
    let gmail = page(
        Some("com.google.Chrome"),
        "https://mail.google.com/mail/u/0/?tab=rm#inbox",
    );
    let resolved = rules.resolve(&gmail, None);
    assert_eq!(
        (resolved.style, resolved.reason.as_str()),
        (Style::Email, "mail.google.com")
    );
    for (url, style) in [
        ("https://docs.google.com/document/d/x/edit", Style::Document),
        ("https://github.com/org/repo/pull/1", Style::Code),
        ("https://www.notion.so/page", Style::Document),
        ("https://example.com/", Style::Clean),
    ] {
        assert_eq!(
            rules
                .resolve(&page(Some("com.apple.Safari"), url), None)
                .style,
            style,
            "{url}"
        );
    }
}

#[test]
fn precedence() {
    let mut rules = StyleRules {
        default_style: Style::Casual,
        ..StyleRules::default()
    };
    let chrome_gmail = Destination::new(
        Some("com.google.Chrome".into()),
        Some("Chrome".into()),
        None,
        Some("https://mail.google.com/mail/"),
        false,
        false,
    );
    assert_eq!(
        rules.resolve(&chrome_gmail, None).source,
        StyleSource::BuiltInSite
    );
    rules.set_site("mail.google.com", None, Style::Clean);
    let site = rules.resolve(&chrome_gmail, None);
    assert_eq!((site.style, site.source), (Style::Clean, StyleSource::Site));
    rules.set_app("com.google.Chrome", Some("Chrome".into()), Style::Verbatim);
    let browser = rules.resolve(&chrome_gmail, None);
    assert_eq!(
        (browser.style, browser.reason.as_str()),
        (Style::Verbatim, "Your rule for Chrome")
    );
    let chosen = rules.resolve(&chrome_gmail, Some(Style::Notes));
    assert_eq!(
        (chosen.style, chosen.reason.as_str()),
        (Style::Notes, "You chose this")
    );
    // The user's default beats nothing but itself.
    assert_eq!(
        rules.resolve(&app("com.example.unknown"), None).style,
        Style::Casual
    );
    assert_eq!(
        rules.resolve(&app("com.apple.mail"), None).style,
        Style::Email
    );
}

#[test]
fn site_path_prefix_and_subdomains() {
    let mut rules = StyleRules::default();
    rules.set_site("example.com", None, Style::Notes);
    rules.set_site("example.com", Some("/wiki".into()), Style::Document);
    assert_eq!(
        rules
            .resolve(&page(None, "https://example.com/blog"), None)
            .style,
        Style::Notes
    );
    assert_eq!(
        rules
            .resolve(&page(None, "https://www.example.com/wiki/page"), None)
            .style,
        Style::Document
    );
    assert_eq!(
        rules
            .resolve(&page(None, "https://team.example.com/"), None)
            .style,
        Style::Notes
    );
    assert_eq!(
        rules
            .resolve(&page(None, "https://notexample.com/"), None)
            .style,
        Style::Clean
    );
}

#[test]
fn terminals_and_secure_fields_are_verbatim_and_plain() {
    let rules = StyleRules::default();
    let terminal = rules.resolve(&app("com.apple.Terminal"), None);
    assert_eq!(terminal.style, Style::Verbatim);
    assert!(!terminal.allows_multiline && !terminal.allows_rich_text);
    let secure_mail =
        Destination::new(Some("com.apple.mail".into()), None, None, None, false, true);
    let secure = rules.resolve(&secure_mail, Some(Style::Email));
    assert_eq!(
        (secure.style, secure.source),
        (Style::Verbatim, StyleSource::Forced)
    );
    assert_eq!(
        rules.resolve(&app("com.1password.1password"), None).style,
        Style::Verbatim
    );
    // Not even a choice in the pill reshapes what a terminal runs, and no rule
    // is written for one.
    assert_eq!(
        rules
            .resolve(&app("com.apple.Terminal"), Some(Style::Clean))
            .style,
        Style::Verbatim
    );
    let mut writable = rules.clone();
    assert!(!writable.always_use(Style::Clean, &app("com.apple.Terminal")));
    assert!(writable.apps.is_empty());
    assert_eq!(rules.always_use_target(&secure_mail), None);
}

#[test]
fn single_line_fields_get_no_layouts() {
    let field = Destination::new(Some("com.apple.mail".into()), None, None, None, true, false);
    let r = StyleRules::default().resolve(&field, None);
    assert_eq!(r.style, Style::Email);
    assert!(!r.allows_multiline && !r.allows_rich_text);
}

#[test]
fn always_use_writes_a_site_or_app_rule() {
    let mut rules = StyleRules::default();
    assert!(rules.always_use(
        Style::Casual,
        &page(Some("com.google.Chrome"), "https://mail.google.com/mail/")
    ));
    assert_eq!(
        rules.sites,
        vec![SiteStyleRule {
            host: "mail.google.com".into(),
            path_prefix: None,
            style: Style::Casual
        }]
    );
    assert!(rules.always_use(Style::Notes, &app_named("com.apple.mail", "Mail")));
    assert_eq!(
        rules.apps,
        vec![AppStyleRule {
            bundle_id: "com.apple.mail".into(),
            app_name: Some("Mail".into()),
            style: Style::Notes
        }]
    );
    assert!(!rules.always_use(Style::Notes, &Destination::default()));
    rules.remove_app("com.apple.mail");
    rules.remove_site("mail.google.com", None);
    assert!(rules.apps.is_empty() && rules.sites.is_empty());
    // With a rule for the browser itself, a site rule would never be reached,
    // so the browser's rule is the one that is updated.
    rules.set_app("com.google.Chrome", Some("Chrome".into()), Style::Verbatim);
    let gmail = Destination::new(
        Some("com.google.Chrome".into()),
        Some("Chrome".into()),
        None,
        Some("https://mail.google.com/mail/"),
        false,
        false,
    );
    assert_eq!(
        rules.always_use_target(&gmail),
        Some(RuleTarget::App {
            bundle_id: "com.google.Chrome".into(),
            name: Some("Chrome".into())
        })
    );
    assert!(rules.always_use(Style::Email, &gmail));
    assert_eq!(rules.resolve(&gmail, None).style, Style::Email);
    assert!(rules.sites.is_empty());
}

#[test]
fn urls_keep_only_scheme_host_and_path() {
    let d = page(
        None,
        "https://user:secret@www.Example.com:8443/inbox/42?token=abc#frag",
    );
    assert_eq!(d.url.as_deref(), Some("https://example.com/inbox/42"));
    assert_eq!(d.host.as_deref(), Some("example.com"));
    assert_eq!(page(None, "file:///Users/dev/notes.txt").url, None);
    assert_eq!(page(None, "about:blank").host, None);
}

#[test]
fn a_reply_comes_from_the_window_title() {
    let titled = |title: &str| Destination::new(None, None, Some(title.into()), None, false, false);
    assert!(titled("Re: Thursday's clinic").is_reply());
    assert!(!titled("Thursday's clinic").is_reply());
}

#[test]
fn rules_normalise() {
    let rules = StyleRules {
        apps: vec![
            AppStyleRule {
                bundle_id: " com.apple.mail ".into(),
                app_name: None,
                style: Style::Notes,
            },
            AppStyleRule {
                bundle_id: "com.apple.mail".into(),
                app_name: None,
                style: Style::Casual,
            },
            AppStyleRule {
                bundle_id: String::new(),
                app_name: None,
                style: Style::Notes,
            },
        ],
        sites: vec![SiteStyleRule {
            host: "HTTPS://WWW.Example.com/x".into(),
            path_prefix: Some("/".into()),
            style: Style::Notes,
        }],
        ..StyleRules::default()
    }
    .normalized();
    assert_eq!(
        rules.apps,
        vec![AppStyleRule {
            bundle_id: "com.apple.mail".into(),
            app_name: None,
            style: Style::Casual
        }]
    );
    assert_eq!(
        rules.sites,
        vec![SiteStyleRule {
            host: "example.com".into(),
            path_prefix: None,
            style: Style::Notes
        }]
    );
}

// The pipeline.

#[test]
fn the_order_is_dictionary_cleanup_corrections_then_layout() {
    let mut d = dictation(Style::Clean, CleanupSettings::default());
    d.vocabulary = vec!["HbA1c".into()];
    d.corrections = vec![correction("neve", "Niamh")];
    let r = process("  um, neve's hba1c is 48, sorry, 52.  ", &d);
    assert_eq!(r.plain_text, "Niamh's HbA1c is 52.");
    // Sentence case is part of the cleanup, so it capitalises "neve's" before
    // the correction runs.
    let kinds: Vec<EditKind> = r.edits.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            EditKind::Filler,
            EditKind::Punctuation,
            EditKind::Vocabulary,
            EditKind::Vocabulary,
            EditKind::SelfCorrection
        ]
    );
    assert_eq!(
        r.edits[2],
        CleanupEdit::new(EditKind::Vocabulary, "Neve's", "Niamh's")
    );
    assert_eq!(
        r.edits[3],
        CleanupEdit::new(EditKind::Vocabulary, "hba1c", "HbA1c")
    );
}

#[test]
fn switches_turn_steps_off() {
    let raw = "Um, see you Tuesday, no wait, Wednesday comma thanks";
    let run =
        |settings: CleanupSettings| process(raw, &dictation(Style::Clean, settings)).plain_text;
    let all = CleanupSettings::default();
    assert_eq!(run(all), "See you Wednesday, thanks");
    assert_eq!(
        run(CleanupSettings {
            remove_fillers: false,
            ..all
        }),
        "Um, see you Wednesday, thanks"
    );
    assert_eq!(
        run(CleanupSettings {
            fix_self_corrections: false,
            ..all
        }),
        "See you Tuesday, no wait, Wednesday, thanks"
    );
    // "comma" after the repair is a word now, so the repair no longer stands
    // alone, and it is left as heard.
    let no_commands = CleanupSettings {
        spoken_commands: false,
        ..all
    };
    assert_eq!(
        run(no_commands),
        "See you Tuesday, no wait, Wednesday comma thanks"
    );
    assert_eq!(
        process(
            "See you Tuesday, no wait, Wednesday",
            &dictation(Style::Clean, no_commands)
        )
        .plain_text,
        "See you Wednesday"
    );
}

/// The shared corpus restores a line that the deletions would empty, so a
/// dictation of only a filler comes through as it was heard.
#[test]
fn a_dictation_of_only_a_filler_is_kept() {
    assert_eq!(plain("Um.", Style::Clean), "Um.");
}

#[test]
fn edits_are_in_transcript_order() {
    let r = run(
        "Hi Aoife, um, the the meeting is on Tuesday, sorry, Wednesday. Thanks, Niamh.",
        Style::Email,
    );
    let kinds: Vec<EditKind> = r.edits.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            EditKind::Formatting,
            EditKind::Filler,
            EditKind::Repetition,
            EditKind::SelfCorrection,
            EditKind::Formatting,
            EditKind::Formatting
        ]
    );
}

#[test]
fn a_correction_that_changes_the_word_count_is_one_edit() {
    let mut d = dictation(Style::Verbatim, CleanupSettings::default());
    d.corrections = vec![correction("neve", "Niamh Byrne")];
    let r = process("send it to neve today", &d);
    assert_eq!(r.plain_text, "send it to Niamh Byrne today");
    assert_eq!(
        r.edits,
        vec![CleanupEdit::new(
            EditKind::Vocabulary,
            "neve",
            "Niamh Byrne"
        )]
    );
}

#[test]
fn verbatim_trims_and_writes_dictionary_terms() {
    let mut d = dictation(Style::Verbatim, CleanupSettings::default());
    d.vocabulary = vec!["Amoxicillin".into()];
    assert_eq!(
        process("  the patient takes amoxicillin  ", &d).plain_text,
        "the patient takes Amoxicillin"
    );
    d.vocabulary = vec!["HbA1c".into()];
    d.corrections = vec![correction("neve", "Niamh")];
    assert_eq!(process("  neve's hba1c ", &d).plain_text, "Niamh's HbA1c");
}

// Spoken symbols.

fn cleaned(raw: &str, style: Style) -> String {
    clean(raw, style.cleanup_options(), &StageOptions::new("en")).text
}

#[test]
fn spoken_symbols_are_written() {
    for (raw, expected) in [
        // A slash, only next to an address or a file name.
        (
            "See example dot com slash pricing",
            "See example.com/pricing",
        ),
        (
            "Go to example dot com slash pricing slash plans, then save",
            "Go to example.com/pricing/plans, then save",
        ),
        ("Open docs slash readme dot md", "Open docs/readme.md"),
        (
            "Open src slash docs slash readme dot md now",
            "Open src/docs/readme.md now",
        ),
        (
            "Go to example dot com, it has a slash through the logo",
            "Go to example.com, it has a slash through the logo",
        ),
        // A dot in web addresses and file names.
        ("It is on example dot com.", "It is on example.com."),
        (
            "Call api dot example dot com, then retry",
            "Call api.example.com, then retry",
        ),
        ("See Example dot co dot uk", "See example.co.uk"),
        (
            "Update the README dot md and Package dot swift",
            "Update the README.md and Package.swift",
        ),
        (
            "The config is in settings dot json",
            "The config is in settings.json",
        ),
        (
            "Visit example dot com slash sprintengine slash Bark",
            "Visit example.com/sprintengine/Bark",
        ),
        // A word of code is never changed, and "GitHub" has a capital inside
        // it, so its address stays as spoken.
        (
            "Visit GitHub dot com slash sprintengine",
            "Visit GitHub dot com slash sprintengine",
        ),
        // Email addresses.
        (
            "Write to name at domain dot com.",
            "Write to name@domain.com.",
        ),
        (
            "Email John at Example dot ie today",
            "Email john@example.ie today",
        ),
        (
            "Have a look at example dot com",
            "Have a look at example.com",
        ),
        ("Find us at example dot org", "Find us at example.org"),
        // Money and per cent.
        ("And then two euros per hour", "And then €2 per hour"),
        ("It was 1 euro per hour", "It was €1 per hour"),
        ("That costs 2.50 euro, I think", "That costs €2.50, I think"),
        ("It costs twenty-two pounds.", "It costs £22."),
        ("It costs twenty two dollars", "It costs $22"),
        ("We raised a hundred euros", "We raised €100"),
        ("We raised one hundred dollars", "We raised $100"),
        ("We had one hundred twenty euros", "We had €120"),
        (
            "The meeting is at ten fifteen am",
            "The meeting is at 10:15 am",
        ),
        ("Five euros each", "€5 each"),
        ("Growth was 5 percent last year", "Growth was 5% last year"),
        ("Growth was twelve per cent.", "Growth was 12%."),
        ("I'm a hundred percent sure", "I'm 100% sure"),
    ] {
        assert_eq!(cleaned(raw, Style::Clean), expected, "{raw}");
    }
}

#[test]
fn ordinary_uses_of_symbol_words_stay() {
    for raw in [
        "It is like a little pulsing orange dot",
        "Dot the i's and cross the t's",
        "There was a dot on the map",
        "The dot com bubble burst",
        "We wrote it in dot net",
        "Meet at five",
        "Look at the dot",
        "It ends with a slash",
        "Just slash",
        "Essentially, actions is equivalent to me typing a forward slash in the terminal",
        "Show a big list of all the sort of slash command options that I can run",
        "The source code is on GitHub sprintengine slash Bark.",
        "We need a separate route to slash landing",
        "You can use and slash or here",
        "I'm using slash like a word",
        "It costs a few euros",
        "Euros are fine",
        "Five people came",
        "Pay in pounds",
        "The percent sign",
        "He said \"slash landing\" twice",
    ] {
        // The other steps may change case or punctuation, but the words stay
        // as heard.
        assert_eq!(
            cleaned(raw, Style::Clean).to_lowercase(),
            raw.to_lowercase(),
            "{raw}"
        );
    }
}

#[test]
fn verbatim_and_the_commands_switch_keep_spoken_symbols() {
    assert_eq!(
        cleaned("route to slash landing for two euros", Style::Verbatim),
        "route to slash landing for two euros"
    );
    let options = CleanupOptions::FULL.restricted_by(CleanupSettings {
        spoken_commands: false,
        ..CleanupSettings::default()
    });
    assert_eq!(
        clean(
            "Route to slash landing for two euros",
            options,
            &StageOptions::new("en")
        )
        .text,
        "Route to slash landing for two euros"
    );
}

#[test]
fn a_spoken_symbol_records_a_formatting_edit() {
    let edits = clean(
        "See example dot com",
        CleanupOptions::FULL,
        &StageOptions::new("en"),
    )
    .edits;
    assert!(edits.contains(&CleanupEdit::new(
        EditKind::Formatting,
        "example dot com",
        "example.com"
    )));
}

// The dictionary stage's casing.

fn with_terms(terms: &[&str]) -> StageOptions {
    StageOptions {
        language: "en".into(),
        dictionary: terms.iter().map(|t| DictionaryEntry::new(t)).collect(),
        ..StageOptions::default()
    }
}

#[test]
fn the_dictionary_restores_the_users_casing_on_whole_words() {
    let options = with_terms(&["Amoxicillin", "pnpm", "Dr O'Keeffe", "kubectl"]);
    assert_eq!(
        apply_dictionary("start amoxicillin 500 mg, see dr o'keeffe.", &options),
        "start Amoxicillin 500 mg, see Dr O'Keeffe."
    );
    assert_eq!(
        apply_dictionary("Run PNPM install", &options),
        "Run pnpm install"
    );
    // It never touches part of another word.
    assert_eq!(
        apply_dictionary("kubectlx and pnpmfoo", &options),
        "kubectlx and pnpmfoo"
    );
    assert_eq!(
        apply_dictionary("nothing here", &with_terms(&[])),
        "nothing here"
    );
}

/// The shared corpus leaves a term shorter than four letters alone unless it
/// is a listed misspelling, so "it" never becomes "IT".
#[test]
fn short_terms_are_not_recased() {
    assert_eq!(
        apply_dictionary("is it on", &with_terms(&["IT"])),
        "is it on"
    );
}

// Corrections.

#[test]
fn corrections_apply_in_order_within_their_scope() {
    let model = "parakeet-tdt-0.6b-v3";
    let mut scoped = correction("cloud code", "Claude Code");
    scoped.models = vec![model.into()];
    let corrections = vec![scoped, correction("neve", "Niamh")];
    assert_eq!(
        apply_corrections("ask Cloud Code and neve.", &corrections, model).0,
        "ask Claude Code and Niamh."
    );
    // Another model may hear the phrase correctly, so the scoped correction
    // leaves it alone.
    assert_eq!(
        apply_corrections("ask cloud code and neve", &corrections, "remote-host").0,
        "ask cloud code and Niamh"
    );
    // Whole phrases only.
    assert_eq!(
        apply_corrections("Genevieve", &corrections, model).0,
        "Genevieve"
    );
    let mut disabled = corrections[1].clone();
    disabled.enabled = false;
    assert_eq!(apply_corrections("neve", &[disabled], model).0, "neve");
}
