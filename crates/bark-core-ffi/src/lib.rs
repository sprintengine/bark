//! The Swift face of bark-core. UniFFI turns these records, enums and
//! functions into Swift code (`apps/macos/scripts/build-bark-core.sh`), and
//! `apps/macos/Packages/BarkCore` wraps them in the names and methods that the
//! Mac app uses.
//!
//! The types here are named for Swift, and each one converts to and from its
//! bark-core counterpart. No logic lives here: every function forwards to
//! bark-core.

use std::collections::HashMap;
use std::sync::Arc;

use bark_core::{
    app_categories, corrections, layout, note_edit, pipeline, style, transcript_cleanup,
};

uniffi::setup_scaffolding!();

// Styles.

/// A dictation style. Swift calls it `DictationStyle.ID`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, uniffi::Enum)]
pub enum DictationStyleId {
    Verbatim,
    Casual,
    Clean,
    Email,
    Document,
    Notes,
    Code,
}

impl From<DictationStyleId> for style::Style {
    fn from(id: DictationStyleId) -> Self {
        match id {
            DictationStyleId::Verbatim => style::Style::Verbatim,
            DictationStyleId::Casual => style::Style::Casual,
            DictationStyleId::Clean => style::Style::Clean,
            DictationStyleId::Email => style::Style::Email,
            DictationStyleId::Document => style::Style::Document,
            DictationStyleId::Notes => style::Style::Notes,
            DictationStyleId::Code => style::Style::Code,
        }
    }
}

impl From<style::Style> for DictationStyleId {
    fn from(style: style::Style) -> Self {
        match style {
            style::Style::Verbatim => DictationStyleId::Verbatim,
            style::Style::Casual => DictationStyleId::Casual,
            style::Style::Clean => DictationStyleId::Clean,
            style::Style::Email => DictationStyleId::Email,
            style::Style::Document => DictationStyleId::Document,
            style::Style::Notes => DictationStyleId::Notes,
            style::Style::Code => DictationStyleId::Code,
        }
    }
}

/// The style's id in settings: "verbatim", "casual" and so on.
#[uniffi::export]
pub fn dictation_style_raw_value(style: DictationStyleId) -> String {
    style::Style::from(style).id().to_string()
}

#[uniffi::export]
pub fn dictation_style_from_raw_value(raw_value: String) -> Option<DictationStyleId> {
    style::Style::from_id(&raw_value).map(Into::into)
}

#[uniffi::export]
pub fn dictation_style_display_name(style: DictationStyleId) -> String {
    style::Style::from(style).display_name().to_string()
}

#[uniffi::export]
pub fn dictation_style_summary(style: DictationStyleId) -> String {
    style::Style::from(style).summary().to_string()
}

#[uniffi::export]
pub fn dictation_style_produces_html(style: DictationStyleId) -> bool {
    style::Style::from(style).produces_html()
}

#[uniffi::export]
pub fn all_dictation_styles() -> Vec<DictationStyleId> {
    style::Style::ALL.into_iter().map(Into::into).collect()
}

/// Where a dictation is going. Make one with `make_destination`, which keeps
/// only the scheme, host and path of the address.
#[derive(Clone, Debug, Default, Eq, PartialEq, uniffi::Record)]
pub struct DictationDestination {
    pub bundle_id: Option<String>,
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub host: Option<String>,
    pub path: Option<String>,
    pub is_single_line_field: bool,
    pub is_secure_field: bool,
}

impl From<DictationDestination> for style::Destination {
    fn from(d: DictationDestination) -> Self {
        style::Destination {
            bundle_id: d.bundle_id,
            app_name: d.app_name,
            window_title: d.window_title,
            url: d.url,
            host: d.host,
            path: d.path,
            is_single_line_field: d.is_single_line_field,
            is_secure_field: d.is_secure_field,
        }
    }
}

impl From<style::Destination> for DictationDestination {
    fn from(d: style::Destination) -> Self {
        DictationDestination {
            bundle_id: d.bundle_id,
            app_name: d.app_name,
            window_title: d.window_title,
            url: d.url,
            host: d.host,
            path: d.path,
            is_single_line_field: d.is_single_line_field,
            is_secure_field: d.is_secure_field,
        }
    }
}

#[uniffi::export]
pub fn make_destination(
    bundle_id: Option<String>,
    app_name: Option<String>,
    window_title: Option<String>,
    url: Option<String>,
    is_single_line_field: bool,
    is_secure_field: bool,
) -> DictationDestination {
    style::Destination::new(
        bundle_id,
        app_name,
        window_title,
        url.as_deref(),
        is_single_line_field,
        is_secure_field,
    )
    .into()
}

#[uniffi::export]
pub fn destination_is_terminal(destination: DictationDestination) -> bool {
    style::Destination::from(destination).is_terminal()
}

#[uniffi::export]
pub fn destination_is_reply(destination: DictationDestination) -> bool {
    style::Destination::from(destination).is_reply()
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct SanitizedUrl {
    pub url: String,
    pub host: String,
    pub path: String,
}

/// Only http and https addresses, cut to the scheme, the host and the path.
#[uniffi::export]
pub fn sanitize_url(raw: String) -> Option<SanitizedUrl> {
    style::sanitize_url(&raw).map(|u| SanitizedUrl {
        url: u.url,
        host: u.host,
        path: u.path,
    })
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct AppStyleRule {
    pub bundle_id: String,
    pub app_name: Option<String>,
    pub style: DictationStyleId,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct SiteStyleRule {
    pub host: String,
    pub path_prefix: Option<String>,
    pub style: DictationStyleId,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, uniffi::Enum)]
pub enum StyleCategory {
    Email,
    Chat,
    Notes,
    Documents,
    Code,
}

impl From<StyleCategory> for style::StyleCategory {
    fn from(c: StyleCategory) -> Self {
        match c {
            StyleCategory::Email => style::StyleCategory::Email,
            StyleCategory::Chat => style::StyleCategory::Chat,
            StyleCategory::Notes => style::StyleCategory::Notes,
            StyleCategory::Documents => style::StyleCategory::Documents,
            StyleCategory::Code => style::StyleCategory::Code,
        }
    }
}

impl From<style::StyleCategory> for StyleCategory {
    fn from(c: style::StyleCategory) -> Self {
        match c {
            style::StyleCategory::Email => StyleCategory::Email,
            style::StyleCategory::Chat => StyleCategory::Chat,
            style::StyleCategory::Notes => StyleCategory::Notes,
            style::StyleCategory::Documents => StyleCategory::Documents,
            style::StyleCategory::Code => StyleCategory::Code,
        }
    }
}

#[uniffi::export]
pub fn style_category_raw_value(category: StyleCategory) -> String {
    style::StyleCategory::from(category).id().to_string()
}

#[uniffi::export]
pub fn style_category_from_raw_value(raw_value: String) -> Option<StyleCategory> {
    style::StyleCategory::from_id(&raw_value).map(Into::into)
}

#[uniffi::export]
pub fn style_category_name(category: StyleCategory) -> String {
    style::StyleCategory::from(category).name().to_string()
}

#[uniffi::export]
pub fn style_category_examples(category: StyleCategory) -> String {
    style::StyleCategory::from(category).examples().to_string()
}

#[uniffi::export]
pub fn style_category_built_in_style(category: StyleCategory) -> DictationStyleId {
    style::StyleCategory::from(category).built_in_style().into()
}

#[uniffi::export]
pub fn style_category_of_built_in(style: DictationStyleId) -> Option<StyleCategory> {
    style::StyleCategory::of_built_in(style.into()).map(Into::into)
}

#[uniffi::export]
pub fn all_style_categories() -> Vec<StyleCategory> {
    style::StyleCategory::ALL
        .into_iter()
        .map(Into::into)
        .collect()
}

/// Why a dictation got its style. Swift calls it `StyleResolution.Source`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, uniffi::Enum)]
pub enum StyleSource {
    Dictation,
    App,
    Site,
    BuiltInSite,
    BuiltInApp,
    Global,
    Forced,
}

impl From<style::StyleSource> for StyleSource {
    fn from(s: style::StyleSource) -> Self {
        match s {
            style::StyleSource::Dictation => StyleSource::Dictation,
            style::StyleSource::App => StyleSource::App,
            style::StyleSource::Site => StyleSource::Site,
            style::StyleSource::BuiltInSite => StyleSource::BuiltInSite,
            style::StyleSource::BuiltInApp => StyleSource::BuiltInApp,
            style::StyleSource::Global => StyleSource::Global,
            style::StyleSource::Forced => StyleSource::Forced,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct StyleResolution {
    pub style: DictationStyleId,
    pub reason: String,
    pub source: StyleSource,
    pub allows_multiline: bool,
    pub allows_rich_text: bool,
}

impl From<style::StyleResolution> for StyleResolution {
    fn from(r: style::StyleResolution) -> Self {
        StyleResolution {
            style: r.style.into(),
            reason: r.reason,
            source: r.source.into(),
            allows_multiline: r.allows_multiline,
            allows_rich_text: r.allows_rich_text,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct StyleRules {
    pub default_style: DictationStyleId,
    pub apps: Vec<AppStyleRule>,
    pub sites: Vec<SiteStyleRule>,
    pub categories: HashMap<StyleCategory, DictationStyleId>,
}

impl From<StyleRules> for style::StyleRules {
    fn from(r: StyleRules) -> Self {
        style::StyleRules {
            default_style: r.default_style.into(),
            apps: r
                .apps
                .into_iter()
                .map(|a| style::AppStyleRule {
                    bundle_id: a.bundle_id,
                    app_name: a.app_name,
                    style: a.style.into(),
                })
                .collect(),
            sites: r
                .sites
                .into_iter()
                .map(|s| style::SiteStyleRule {
                    host: s.host,
                    path_prefix: s.path_prefix,
                    style: s.style.into(),
                })
                .collect(),
            categories: r
                .categories
                .into_iter()
                .map(|(c, s)| (c.into(), s.into()))
                .collect(),
        }
    }
}

impl From<style::StyleRules> for StyleRules {
    fn from(r: style::StyleRules) -> Self {
        StyleRules {
            default_style: r.default_style.into(),
            apps: r
                .apps
                .into_iter()
                .map(|a| AppStyleRule {
                    bundle_id: a.bundle_id,
                    app_name: a.app_name,
                    style: a.style.into(),
                })
                .collect(),
            sites: r
                .sites
                .into_iter()
                .map(|s| SiteStyleRule {
                    host: s.host,
                    path_prefix: s.path_prefix,
                    style: s.style.into(),
                })
                .collect(),
            categories: r
                .categories
                .into_iter()
                .map(|(c, s)| (c.into(), s.into()))
                .collect(),
        }
    }
}

/// What "Always use this for" attaches a rule to. Swift calls it
/// `StyleRules.RuleTarget`.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum RuleTarget {
    App {
        bundle_id: String,
        name: Option<String>,
    },
    Site {
        host: String,
    },
}

impl From<style::RuleTarget> for RuleTarget {
    fn from(t: style::RuleTarget) -> Self {
        match t {
            style::RuleTarget::App { bundle_id, name } => RuleTarget::App { bundle_id, name },
            style::RuleTarget::Site { host } => RuleTarget::Site { host },
        }
    }
}

impl From<RuleTarget> for style::RuleTarget {
    fn from(t: RuleTarget) -> Self {
        match t {
            RuleTarget::App { bundle_id, name } => style::RuleTarget::App { bundle_id, name },
            RuleTarget::Site { host } => style::RuleTarget::Site { host },
        }
    }
}

#[uniffi::export]
pub fn rule_target_label(target: RuleTarget) -> String {
    style::RuleTarget::from(target).label()
}

#[uniffi::export]
pub fn style_rules_max_rules() -> u32 {
    style::StyleRules::MAX_RULES as u32
}

#[uniffi::export]
pub fn resolve_style(
    rules: StyleRules,
    destination: DictationDestination,
    chosen: Option<DictationStyleId>,
) -> StyleResolution {
    style::StyleRules::from(rules)
        .resolve(&destination.into(), chosen.map(Into::into))
        .into()
}

#[uniffi::export]
pub fn style_rules_normalized(rules: StyleRules) -> StyleRules {
    style::StyleRules::from(rules).normalized().into()
}

#[uniffi::export]
pub fn style_rules_style_for(rules: StyleRules, category: StyleCategory) -> DictationStyleId {
    style::StyleRules::from(rules)
        .style_for(category.into())
        .into()
}

#[uniffi::export]
pub fn style_rules_set_category(
    rules: StyleRules,
    category: StyleCategory,
    style: DictationStyleId,
) -> StyleRules {
    let mut rules = style::StyleRules::from(rules);
    rules.set_category(category.into(), style.into());
    rules.into()
}

#[uniffi::export]
pub fn style_rules_set_app(
    rules: StyleRules,
    bundle_id: String,
    app_name: Option<String>,
    style: DictationStyleId,
) -> StyleRules {
    let mut rules = style::StyleRules::from(rules);
    rules.set_app(&bundle_id, app_name, style.into());
    rules.into()
}

#[uniffi::export]
pub fn style_rules_remove_app(rules: StyleRules, bundle_id: String) -> StyleRules {
    let mut rules = style::StyleRules::from(rules);
    rules.remove_app(&bundle_id);
    rules.into()
}

#[uniffi::export]
pub fn style_rules_set_site(
    rules: StyleRules,
    host: String,
    path_prefix: Option<String>,
    style: DictationStyleId,
) -> StyleRules {
    let mut rules = style::StyleRules::from(rules);
    rules.set_site(&host, path_prefix, style.into());
    rules.into()
}

#[uniffi::export]
pub fn style_rules_remove_site(
    rules: StyleRules,
    host: String,
    path_prefix: Option<String>,
) -> StyleRules {
    let mut rules = style::StyleRules::from(rules);
    rules.remove_site(&host, path_prefix.as_deref());
    rules.into()
}

#[uniffi::export]
pub fn style_rules_always_use_target(
    rules: StyleRules,
    destination: DictationDestination,
) -> Option<RuleTarget> {
    style::StyleRules::from(rules)
        .always_use_target(&destination.into())
        .map(Into::into)
}

/// The rules with "Always use this" applied, or none when no rule could
/// apply.
#[uniffi::export]
pub fn style_rules_always_use(
    rules: StyleRules,
    style: DictationStyleId,
    destination: DictationDestination,
) -> Option<StyleRules> {
    let mut rules = style::StyleRules::from(rules);
    rules
        .always_use(style.into(), &destination.into())
        .then(|| rules.into())
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct BuiltInAppStyle {
    pub prefix: String,
    pub style: DictationStyleId,
}

#[uniffi::export]
pub fn built_in_app_styles() -> Vec<BuiltInAppStyle> {
    style::BUILT_IN_APPS
        .iter()
        .map(|(prefix, s)| BuiltInAppStyle {
            prefix: prefix.to_string(),
            style: (*s).into(),
        })
        .collect()
}

#[uniffi::export]
pub fn built_in_app_style(bundle_id: Option<String>) -> Option<DictationStyleId> {
    style::built_in_app_style(bundle_id.as_deref()).map(Into::into)
}

#[uniffi::export]
pub fn built_in_site_style(host: String, path: String) -> Option<DictationStyleId> {
    style::built_in_site_style(&host, &path).map(Into::into)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, uniffi::Enum)]
pub enum AppCategory {
    Messaging,
    Email,
    Docs,
    Code,
    Terminal,
    Other,
}

/// The kind of app that a bundle id belongs to.
#[uniffi::export]
pub fn app_category_of(bundle_id: Option<String>) -> AppCategory {
    match bundle_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(app_categories::categorize)
    {
        Some(app_categories::AppCategory::Messaging) => AppCategory::Messaging,
        Some(app_categories::AppCategory::Email) => AppCategory::Email,
        Some(app_categories::AppCategory::Docs) => AppCategory::Docs,
        Some(app_categories::AppCategory::Code) => AppCategory::Code,
        Some(app_categories::AppCategory::Terminal) => AppCategory::Terminal,
        Some(app_categories::AppCategory::Other) | None => AppCategory::Other,
    }
}

// Cleanup and the pipeline.

/// The kind of a cleanup edit. Swift calls it `CleanupEdit.Kind`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, uniffi::Enum)]
pub enum CleanupEditKind {
    Filler,
    Repetition,
    Restart,
    SelfCorrection,
    SpokenCommand,
    Punctuation,
    Formatting,
    Vocabulary,
}

impl From<transcript_cleanup::EditKind> for CleanupEditKind {
    fn from(kind: transcript_cleanup::EditKind) -> Self {
        use transcript_cleanup::EditKind as K;
        match kind {
            K::Filler => CleanupEditKind::Filler,
            K::Repetition => CleanupEditKind::Repetition,
            K::Restart => CleanupEditKind::Restart,
            K::SelfCorrection => CleanupEditKind::SelfCorrection,
            K::SpokenCommand => CleanupEditKind::SpokenCommand,
            K::Punctuation => CleanupEditKind::Punctuation,
            K::Formatting => CleanupEditKind::Formatting,
            K::Vocabulary => CleanupEditKind::Vocabulary,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, uniffi::Record)]
pub struct CleanupEdit {
    pub kind: CleanupEditKind,
    pub removed: String,
    pub inserted: String,
}

fn edits(list: Vec<transcript_cleanup::CleanupEdit>) -> Vec<CleanupEdit> {
    list.into_iter()
        .map(|e| CleanupEdit {
            kind: e.kind.into(),
            removed: e.removed,
            inserted: e.inserted,
        })
        .collect()
}

/// The user's cleanup switches.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, uniffi::Record)]
pub struct CleanupSettings {
    pub remove_fillers: bool,
    pub fix_self_corrections: bool,
    pub spoken_commands: bool,
}

impl From<CleanupSettings> for transcript_cleanup::CleanupSettings {
    fn from(s: CleanupSettings) -> Self {
        transcript_cleanup::CleanupSettings {
            remove_fillers: s.remove_fillers,
            fix_self_corrections: s.fix_self_corrections,
            spoken_commands: s.spoken_commands,
        }
    }
}

/// One of the user's corrections, as the pipeline needs it.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct PipelineCorrection {
    pub enabled: bool,
    pub from: String,
    pub to: String,
    pub case_sensitive: bool,
    pub whole_phrase: bool,
    pub models: Vec<String>,
}

/// One of the user's snippets, as the pipeline needs it.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct PipelineSnippet {
    pub enabled: bool,
    pub trigger: String,
    pub expansion: String,
}

/// What one dictation is processed with besides its text.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct PipelineInput {
    pub language: String,
    pub style: DictationStyleId,
    pub cleanup: CleanupSettings,
    pub vocabulary: Vec<String>,
    /// Other terms that keep their capitals where the text writes them, such
    /// as the speech model's hints and the vocabulary pack terms. The
    /// dictionary stage does not write them in.
    pub kept_terms: Vec<String>,
    pub corrections: Vec<PipelineCorrection>,
    pub snippets: Vec<PipelineSnippet>,
    pub speech_model: String,
    pub allows_multiline: bool,
    pub allows_rich_text: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct PipelineOutput {
    /// The cleaned text with its spoken line breaks, before the layout.
    pub text: String,
    /// The text to type.
    pub plain_text: String,
    pub html: Option<String>,
    pub edits: Vec<CleanupEdit>,
    pub corrections_applied: u32,
}

/// A dictation through the whole pipeline: the dictionary, the style's cleanup
/// as the user's switches allow, the corrections and snippets, and the
/// style's layout.
#[uniffi::export]
pub fn process_dictation(raw: String, input: PipelineInput) -> PipelineOutput {
    process(raw, input, None)
}

/// `process_dictation` with a cleanup tagger, which makes the deletions of
/// English text instead of the rules.
#[uniffi::export]
pub fn process_dictation_with_tagger(
    raw: String,
    input: PipelineInput,
    tagger: Arc<CleanupTagger>,
) -> PipelineOutput {
    process(raw, input, tagger.word_tagger())
}

/// Why a cleanup tagger could not be loaded.
#[derive(Debug, uniffi::Error)]
pub enum CleanupTaggerError {
    /// The model directory is missing or broken, or this build has no model
    /// runtime. The message says which, without quoting the model.
    Unavailable { message: String },
}

impl std::fmt::Display for CleanupTaggerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CleanupTaggerError::Unavailable { message } => f.write_str(message),
        }
    }
}

/// A cleanup tagger model loaded from a directory that
/// `training/cleanup-tagger/export.py` wrote (`bark_core::tagger`). A build
/// without the `tagger` feature has no model runtime, and `load` always
/// fails, so that the Swift code is the same either way.
#[derive(Debug, uniffi::Object)]
pub struct CleanupTagger {
    #[cfg(feature = "tagger")]
    model: Arc<bark_core::tagger::OnnxTagger>,
}

#[uniffi::export]
impl CleanupTagger {
    /// Loads and checks the model in `directory`, running it on `threads`
    /// threads (0 leaves the choice to ONNX Runtime).
    #[uniffi::constructor]
    pub fn load(directory: String, threads: u32) -> Result<Arc<Self>, CleanupTaggerError> {
        #[cfg(feature = "tagger")]
        {
            let options = bark_core::tagger::TaggerOptions {
                threads: threads as usize,
            };
            bark_core::tagger::OnnxTagger::load(std::path::Path::new(&directory), options)
                .map(|model| {
                    Arc::new(Self {
                        model: Arc::new(model),
                    })
                })
                .map_err(|err| CleanupTaggerError::Unavailable {
                    message: err.to_string(),
                })
        }
        #[cfg(not(feature = "tagger"))]
        {
            let _ = (directory, threads);
            Err(CleanupTaggerError::Unavailable {
                message: "this build has no cleanup tagger runtime".to_string(),
            })
        }
    }

    /// The model's short id: the first twelve hex digits of its SHA-256.
    pub fn model_id(&self) -> String {
        #[cfg(feature = "tagger")]
        {
            self.model.model_id()
        }
        #[cfg(not(feature = "tagger"))]
        {
            String::new()
        }
    }
}

impl CleanupTagger {
    fn word_tagger(&self) -> Option<Arc<dyn bark_core::tagger::WordTagger>> {
        #[cfg(feature = "tagger")]
        {
            Some(self.model.clone() as Arc<dyn bark_core::tagger::WordTagger>)
        }
        #[cfg(not(feature = "tagger"))]
        {
            None
        }
    }
}

fn process(
    raw: String,
    input: PipelineInput,
    tagger: Option<Arc<dyn bark_core::tagger::WordTagger>>,
) -> PipelineOutput {
    let style = style::Style::from(input.style);
    let switches = transcript_cleanup::CleanupSettings::from(input.cleanup);
    let dictation = pipeline::Dictation {
        language: input.language,
        style,
        cleanup: style.cleanup_options().restricted_by(switches),
        vocabulary: input.vocabulary,
        kept_terms: input.kept_terms,
        corrections: input
            .corrections
            .into_iter()
            .map(|c| corrections::Correction {
                enabled: c.enabled,
                from: c.from,
                to: c.to,
                case_sensitive: c.case_sensitive,
                whole_phrase: c.whole_phrase,
                models: c.models,
            })
            .collect(),
        snippets: input
            .snippets
            .into_iter()
            .map(|s| corrections::Snippet {
                enabled: s.enabled,
                trigger: s.trigger,
                expansion: s.expansion,
            })
            .collect(),
        speech_model: input.speech_model,
        allows_multiline: input.allows_multiline,
        allows_rich_text: input.allows_rich_text,
        layout: true,
        spoken_cues: switches.spoken_commands,
        tagger,
    };
    let out = pipeline::process(&raw, &dictation);
    PipelineOutput {
        text: out.text,
        plain_text: out.plain_text,
        html: out.html,
        edits: edits(out.edits),
        corrections_applied: out.corrections_applied as u32,
    }
}

/// Fits the edges of `text` to where it is inserted, without a model
/// (`cursor::fit_to_cursor`). After `before` that ends mid-sentence, a capital
/// that the cleanup added comes off the first word. Before `after` that
/// carries on the sentence, a final period that was not spoken comes off.
#[uniffi::export]
pub fn fit_to_cursor(
    raw: String,
    text: String,
    before: Option<String>,
    after: Option<String>,
) -> String {
    bark_core::cursor::fit_to_cursor(&raw, &text, before.as_deref(), after.as_deref())
}

/// The deterministic cleanup that runs before a polish model
/// (`transcript_cleanup::tidy`): fillers, stutters and stray capitals, and
/// never an added word. `capitalised_terms` keep their capitals.
#[uniffi::export]
pub fn tidy_transcript(text: String, language: String, capitalised_terms: Vec<String>) -> String {
    transcript_cleanup::tidy(&text, &language, &capitalised_terms)
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct FormattedText {
    pub plain_text: String,
    pub html: Option<String>,
    pub edits: Vec<CleanupEdit>,
}

/// Lays out text that is already cleaned for a style.
#[uniffi::export]
pub fn format_text(
    text: String,
    style: DictationStyleId,
    multiline: bool,
    rich_text: bool,
    spoken_cues: bool,
) -> FormattedText {
    let out = layout::format_text(&text, style.into(), multiline, rich_text, spoken_cues);
    FormattedText {
        plain_text: out.plain_text,
        html: out.html,
        edits: edits(out.edits),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct NoteEditResult {
    pub text: String,
    pub edits: Vec<CleanupEdit>,
}

/// What the composer under a dictation typed, read as an edit command for
/// `text` ("change X to Y"). None when it is not a command that applies.
#[uniffi::export]
pub fn note_edit_command(typed: String, text: String) -> Option<NoteEditResult> {
    note_edit::command(&typed, &text).map(|r| NoteEditResult {
        text: r.text,
        edits: edits(r.edits),
    })
}

/// The words that start an edit command.
#[uniffi::export]
pub fn note_edit_verbs() -> Vec<String> {
    note_edit::VERBS.iter().map(|v| v.to_string()).collect()
}

// Text that a speech model made up from noise (`bark_core::phantom`). The
// engines measure the voiced audio themselves and pass the decision the text.

/// True when `text`, ignoring punctuation, case and spacing, is a single
/// filler, which a chunk of noise often decodes to.
#[uniffi::export]
pub fn phantom_is_lone_filler(text: String) -> bool {
    bark_core::phantom::is_lone_filler(&text)
}

/// True when the whole of `text` is one of the stock phrases that speech
/// models decode from noise.
#[uniffi::export]
pub fn phantom_is_stock_phrase(text: String) -> bool {
    bark_core::phantom::is_stock_phrase(&text)
}

/// The voiced audio, in milliseconds, that saying the shortest stock phrase
/// takes. A chunk with less that still decodes to one did not hear it.
#[uniffi::export]
pub fn phantom_min_voiced_ms() -> u32 {
    bark_core::phantom::MIN_VOICED_MS
}
