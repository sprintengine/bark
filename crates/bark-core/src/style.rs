//! Dictation styles: how a dictation is shaped for where it is going, and the
//! rules that pick a style for each app and website.
//!
//! Every style is deterministic and only reshapes words that were spoken. None
//! of them invents a greeting, a sign-off or a name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::app_categories::{categorize, AppCategory};
use crate::polish_input::Format;
use crate::transcript_cleanup::CleanupOptions;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// What was heard, with the user's dictionary and corrections only.
    Verbatim,
    /// A light tidy for chat: no full stop on a short single message, and the
    /// speaker's casing.
    Casual,
    /// Full cleanup in sentence case. This is the default.
    #[default]
    Clean,
    /// Clean, with a spoken greeting and sign-off on their own lines and
    /// paragraphs.
    Email,
    /// Clean, with spoken headings, lists and paragraphs.
    Document,
    /// Like document, with lists first, for notes apps.
    Notes,
    /// Fillers and corrections only. Punctuation and identifiers are left
    /// alone.
    Code,
}

impl Style {
    pub const ALL: [Style; 7] = [
        Style::Verbatim,
        Style::Casual,
        Style::Clean,
        Style::Email,
        Style::Document,
        Style::Notes,
        Style::Code,
    ];

    /// The id in settings and on the wire.
    pub fn id(self) -> &'static str {
        match self {
            Style::Verbatim => "verbatim",
            Style::Casual => "casual",
            Style::Clean => "clean",
            Style::Email => "email",
            Style::Document => "document",
            Style::Notes => "notes",
            Style::Code => "code",
        }
    }

    pub fn from_id(id: &str) -> Option<Style> {
        Style::ALL.into_iter().find(|style| style.id() == id)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Style::Verbatim => "Verbatim",
            Style::Casual => "Casual",
            Style::Clean => "Clean",
            Style::Email => "Email",
            Style::Document => "Document",
            Style::Notes => "Notes",
            Style::Code => "Code",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Style::Verbatim => "Exactly what you said, with your vocabulary and corrections.",
            Style::Casual => {
                "Light tidy for chat. Keeps your casing, no full stop on a short message."
            }
            Style::Clean => "Fillers, repeats and self-corrections removed, in sentence case.",
            Style::Email => "Clean, with your greeting and sign-off on their own lines.",
            Style::Document => "Clean, with spoken headings, lists and paragraphs.",
            Style::Notes => "Clean, with spoken bullet points, numbered lists and headings.",
            Style::Code => {
                "Fillers and corrections removed. Punctuation and identifiers left alone."
            }
        }
    }

    /// The cleanup steps that the style runs, before the user's switches.
    pub fn cleanup_options(self) -> CleanupOptions {
        match self {
            Style::Verbatim => CleanupOptions::NONE,
            Style::Casual => CleanupOptions {
                sentence_case: false,
                drop_final_full_stop_when_short: true,
                ..CleanupOptions::FULL
            },
            Style::Clean | Style::Email | Style::Document | Style::Notes => CleanupOptions::FULL,
            Style::Code => CleanupOptions {
                punctuation_tidy: false,
                sentence_case: false,
                ..CleanupOptions::FULL
            },
        }
    }

    /// Styles whose layout is pasted as rich text too.
    pub fn produces_html(self) -> bool {
        matches!(self, Style::Email | Style::Document | Style::Notes)
    }

    /// The polish model's format for the style. Clean is plain and casual is
    /// chat. Verbatim never reaches the stages or the model, and maps to plain.
    pub fn format(self) -> Format {
        match self {
            Style::Verbatim | Style::Clean => Format::Plain,
            Style::Casual => Format::Chat,
            Style::Email => Format::Email,
            Style::Document => Format::Document,
            Style::Notes => Format::Notes,
            Style::Code => Format::Code,
        }
    }

    /// The style that keeps a polish format's layout.
    pub fn for_format(format: Format) -> Style {
        match format {
            Format::Plain => Style::Clean,
            Format::Chat => Style::Casual,
            Format::Email => Style::Email,
            Format::Document => Style::Document,
            Format::Notes => Style::Notes,
            Format::Code => Style::Code,
        }
    }
}

/// Where a dictation is going, read when the recording starts. The address
/// keeps only its scheme, host and path, never a query or a fragment.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Destination {
    pub bundle_id: Option<String>,
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    /// "https://mail.example.com/mail/u/0/": scheme, host and path only.
    pub url: Option<String>,
    pub host: Option<String>,
    pub path: Option<String>,
    /// The focused field takes one line only: a search box, a subject line or
    /// a chat input.
    pub is_single_line_field: bool,
    /// A password field, or secure input is on.
    pub is_secure_field: bool,
}

/// An address cut to what a style rule needs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SanitizedUrl {
    pub url: String,
    pub host: String,
    pub path: String,
}

impl Destination {
    pub fn new(
        bundle_id: Option<String>,
        app_name: Option<String>,
        window_title: Option<String>,
        url: Option<&str>,
        is_single_line_field: bool,
        is_secure_field: bool,
    ) -> Self {
        let clean = url.and_then(sanitize_url);
        Self {
            bundle_id,
            app_name,
            window_title,
            url: clean.as_ref().map(|c| c.url.clone()),
            host: clean.as_ref().map(|c| c.host.clone()),
            path: clean.map(|c| c.path),
            is_single_line_field,
            is_secure_field,
        }
    }

    pub fn is_terminal(&self) -> bool {
        self.bundle_id
            .as_deref()
            .is_some_and(|id| categorize(id) == AppCategory::Terminal)
    }

    /// A reply ("Re: Thursday's clinic"), from the window title.
    pub fn is_reply(&self) -> bool {
        let Some(title) = &self.window_title else {
            return false;
        };
        let title = title.trim().to_lowercase();
        title.starts_with("re:")
            || title.contains(" re: ")
            || title.starts_with("aw:")
            || title.starts_with("sv:")
    }
}

/// Only http and https addresses, cut to the scheme, the host (lowercased,
/// without "www.") and the path. A user, a password, a port, the query and the
/// fragment are dropped.
pub fn sanitize_url(raw: &str) -> Option<SanitizedUrl> {
    let raw = raw.trim();
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, ""),
    };
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if authority.starts_with('[') {
        authority.split_inclusive(']').next().unwrap_or(authority)
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    let mut host = host.to_lowercase();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    if let Some(stripped) = host.strip_prefix("www.") {
        host = stripped.to_string();
    }
    let path = if path.is_empty() { "/" } else { path }.to_string();
    Some(SanitizedUrl {
        url: format!("{scheme}://{host}{path}"),
        host,
        path,
    })
}

/// The user's rule for an app.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStyleRule {
    #[serde(rename = "bundleID")]
    pub bundle_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    pub style: Style,
}

/// The user's rule for a website: a host, and optionally a path prefix for
/// one part of a site.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteStyleRule {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_prefix: Option<String>,
    pub style: Style,
}

impl SiteStyleRule {
    pub fn id(&self) -> String {
        format!("{}{}", self.host, self.path_prefix.as_deref().unwrap_or(""))
    }

    fn matches(&self, host: &str, path: &str) -> bool {
        if host != self.host && !host.ends_with(&format!(".{}", self.host)) {
            return false;
        }
        match self.path_prefix.as_deref() {
            None | Some("") | Some("/") => true,
            Some(prefix) => path.starts_with(prefix),
        }
    }
}

/// Why a dictation got its style.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StyleSource {
    /// Chosen for this dictation.
    Dictation,
    /// The user's rule for the app.
    App,
    /// The user's rule for the website.
    Site,
    /// Bark's own default for a website.
    BuiltInSite,
    /// Bark's own default for the app.
    BuiltInApp,
    /// The user's default style.
    Global,
    /// A terminal or a secure field: always verbatim and plain.
    Forced,
}

/// The style chosen for one dictation, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StyleResolution {
    pub style: Style,
    /// Short text for people: "Your rule for Mail", "You chose this",
    /// "mail.example.com".
    pub reason: String,
    pub source: StyleSource,
    /// Line breaks and layouts over several lines are allowed: not a field of
    /// one line, and not a terminal.
    pub allows_multiline: bool,
    /// Rich text may be pasted alongside plain text.
    pub allows_rich_text: bool,
}

/// The kinds of app and site that Bark has a style for out of the box. The
/// user can give a whole kind another style.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StyleCategory {
    Email,
    Chat,
    Notes,
    Documents,
    Code,
}

impl StyleCategory {
    pub const ALL: [StyleCategory; 5] = [
        StyleCategory::Email,
        StyleCategory::Chat,
        StyleCategory::Notes,
        StyleCategory::Documents,
        StyleCategory::Code,
    ];

    pub fn id(self) -> &'static str {
        match self {
            StyleCategory::Email => "email",
            StyleCategory::Chat => "chat",
            StyleCategory::Notes => "notes",
            StyleCategory::Documents => "documents",
            StyleCategory::Code => "code",
        }
    }

    pub fn from_id(id: &str) -> Option<StyleCategory> {
        StyleCategory::ALL.into_iter().find(|c| c.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            StyleCategory::Email => "Email",
            StyleCategory::Chat => "Chat",
            StyleCategory::Notes => "Notes",
            StyleCategory::Documents => "Documents",
            StyleCategory::Code => "Code",
        }
    }

    /// A few of the apps and sites in the kind, for the settings row.
    pub fn examples(self) -> &'static str {
        match self {
            StyleCategory::Email => "Mail, Outlook, Gmail and other webmail",
            StyleCategory::Chat => "Slack, Messages, WhatsApp, Discord, Teams",
            StyleCategory::Notes => "Notes, Obsidian, Bear",
            StyleCategory::Documents => "Pages, Word, Google Docs, Notion",
            StyleCategory::Code => "Xcode, VS Code, Cursor, GitHub",
        }
    }

    /// The style that Bark gives the kind unless the user changes it.
    pub fn built_in_style(self) -> Style {
        match self {
            StyleCategory::Email => Style::Email,
            StyleCategory::Chat => Style::Casual,
            StyleCategory::Notes => Style::Notes,
            StyleCategory::Documents => Style::Document,
            StyleCategory::Code => Style::Code,
        }
    }

    /// The kind that a built-in default belongs to. Each kind has its own
    /// built-in style.
    pub fn of_built_in(style: Style) -> Option<StyleCategory> {
        StyleCategory::ALL
            .into_iter()
            .find(|c| c.built_in_style() == style)
    }
}

/// What "Always use this for" attaches a rule to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuleTarget {
    App {
        bundle_id: String,
        name: Option<String>,
    },
    Site {
        host: String,
    },
}

impl RuleTarget {
    /// "Mail", "mail.example.com".
    pub fn label(&self) -> String {
        match self {
            RuleTarget::App { bundle_id, name } => {
                name.clone().unwrap_or_else(|| bundle_id.clone())
            }
            RuleTarget::Site { host } => host.clone(),
        }
    }
}

/// Which style each destination gets: the user's rule for the app, then the
/// user's rule for the site, then Bark's defaults (by site, then by app, each
/// as the user set its kind), then the user's default style.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StyleRules {
    pub default_style: Style,
    pub apps: Vec<AppStyleRule>,
    pub sites: Vec<SiteStyleRule>,
    /// The user's style for a whole kind of app. A kind that is not listed
    /// keeps its built-in style.
    pub categories: BTreeMap<StyleCategory, Style>,
}

/// Bundle id prefixes, and the style that Bark gives them unless the user
/// says otherwise.
pub const BUILT_IN_APPS: &[(&str, Style)] = &[
    ("com.apple.mail", Style::Email),
    ("com.microsoft.Outlook", Style::Email),
    ("com.readdle.SparkDesktop", Style::Email),
    ("com.readdle.smartemail", Style::Email),
    ("com.mimestream.Mimestream", Style::Email),
    ("com.superhuman.electron", Style::Email),
    ("com.apple.Notes", Style::Notes),
    ("md.obsidian", Style::Notes),
    ("net.shinyfrog.bear", Style::Notes),
    ("net.shinyfrog.panda", Style::Notes),
    ("com.apple.iWork.Pages", Style::Document),
    ("com.microsoft.Word", Style::Document),
    ("notion.id", Style::Document),
    ("com.tinyspeck.slackmacgap", Style::Casual),
    ("com.apple.MobileSMS", Style::Casual),
    ("net.whatsapp.WhatsApp", Style::Casual),
    ("desktop.WhatsApp", Style::Casual),
    ("com.hnc.Discord", Style::Casual),
    ("com.microsoft.teams", Style::Casual),
    ("org.telegram.desktop", Style::Casual),
    ("ru.keepcoder.Telegram", Style::Casual),
    ("org.whispersystems.signal-desktop", Style::Casual),
    ("com.apple.dt.Xcode", Style::Code),
    ("com.microsoft.VSCode", Style::Code),
    ("com.todesktop.230313mzl4w4u92", Style::Code),
    ("com.jetbrains.", Style::Code),
    ("dev.zed.Zed", Style::Code),
    ("com.sublimetext.", Style::Code),
    ("com.panic.Nova", Style::Code),
];

/// Hosts, with an optional path, and the style that Bark gives them.
pub const BUILT_IN_SITES: &[(&str, Style)] = &[
    ("mail.google.com", Style::Email),
    ("outlook.live.com", Style::Email),
    ("outlook.office.com", Style::Email),
    ("outlook.office365.com", Style::Email),
    ("mail.proton.me", Style::Email),
    ("mail.yahoo.com", Style::Email),
    ("icloud.com/mail", Style::Email),
    ("docs.google.com", Style::Document),
    ("notion.so", Style::Document),
    ("notion.site", Style::Document),
    ("app.slack.com", Style::Casual),
    ("web.whatsapp.com", Style::Casual),
    ("discord.com", Style::Casual),
    ("teams.microsoft.com", Style::Casual),
    ("teams.live.com", Style::Casual),
    ("messages.google.com", Style::Casual),
    ("github.com", Style::Code),
    ("gist.github.com", Style::Code),
    ("gitlab.com", Style::Code),
];

const PASSWORD_MANAGERS: &[&str] = &[
    "com.1password.",
    "com.agilebits.",
    "com.bitwarden.",
    "com.lastpass.",
    "org.keepassxc.",
    "com.apple.Passwords",
];

pub fn built_in_app_style(bundle_id: Option<&str>) -> Option<Style> {
    let bundle_id = bundle_id.filter(|id| !id.is_empty())?;
    if categorize(bundle_id) == AppCategory::Terminal {
        return Some(Style::Code);
    }
    BUILT_IN_APPS
        .iter()
        .find(|(prefix, _)| bundle_id.starts_with(prefix))
        .map(|(_, style)| *style)
}

pub fn built_in_site_style(host: &str, path: &str) -> Option<Style> {
    BUILT_IN_SITES
        .iter()
        .find(|(entry, _)| {
            let (h, sub) = match entry.split_once('/') {
                Some((h, sub)) => (h, Some(sub)),
                None => (*entry, None),
            };
            (host == h || host.ends_with(&format!(".{h}")))
                && sub.is_none_or(|sub| path.starts_with(&format!("/{sub}")))
        })
        .map(|(_, style)| *style)
}

fn is_password_manager(bundle_id: &str) -> bool {
    PASSWORD_MANAGERS
        .iter()
        .any(|prefix| bundle_id.starts_with(prefix))
}

impl StyleRules {
    pub const MAX_RULES: usize = 200;

    /// The style that a kind of app gets: the user's choice, else the built-in
    /// one.
    pub fn style_for(&self, category: StyleCategory) -> Style {
        self.categories
            .get(&category)
            .copied()
            .unwrap_or(category.built_in_style())
    }

    /// Gives a whole kind of app a style. Its built-in style clears the choice.
    pub fn set_category(&mut self, category: StyleCategory, style: Style) {
        if style == category.built_in_style() {
            self.categories.remove(&category);
        } else {
            self.categories.insert(category, style);
        }
    }

    /// A built-in default as the user has set its kind.
    fn category_style(&self, built_in: Style) -> Style {
        StyleCategory::of_built_in(built_in).map_or(built_in, |c| self.style_for(c))
    }

    /// The rules with blank and duplicate rules dropped (the later one wins)
    /// and hosts lowercased.
    pub fn normalized(&self) -> StyleRules {
        let mut out = self.clone();
        let mut seen = std::collections::HashSet::new();
        let mut apps: Vec<AppStyleRule> = self
            .apps
            .iter()
            .rev()
            .filter_map(|rule| {
                let mut rule = rule.clone();
                rule.bundle_id = rule.bundle_id.trim().to_string();
                (!rule.bundle_id.is_empty() && seen.insert(rule.bundle_id.clone())).then_some(rule)
            })
            .collect();
        apps.reverse();
        let mut seen = std::collections::HashSet::new();
        let mut sites: Vec<SiteStyleRule> = self
            .sites
            .iter()
            .rev()
            .filter_map(|rule| {
                let mut rule = rule.clone();
                let mut host = rule.host.trim().to_lowercase();
                let address = if host.contains("://") {
                    host.clone()
                } else {
                    format!("https://{host}")
                };
                if let Some(parsed) = sanitize_url(&address) {
                    host = parsed.host;
                }
                rule.host = host;
                rule.path_prefix = match rule.path_prefix.as_deref().map(str::trim) {
                    None | Some("") | Some("/") => None,
                    Some(prefix) if prefix.starts_with('/') => Some(prefix.to_string()),
                    Some(prefix) => Some(format!("/{prefix}")),
                };
                (!rule.host.is_empty() && seen.insert(rule.id())).then_some(rule)
            })
            .collect();
        sites.reverse();
        if apps.len() > Self::MAX_RULES {
            apps.drain(..apps.len() - Self::MAX_RULES);
        }
        if sites.len() > Self::MAX_RULES {
            sites.drain(..sites.len() - Self::MAX_RULES);
        }
        out.apps = apps;
        out.sites = sites;
        out
    }

    pub fn set_app(&mut self, bundle_id: &str, app_name: Option<String>, style: Style) {
        self.apps.retain(|rule| rule.bundle_id != bundle_id);
        self.apps.push(AppStyleRule {
            bundle_id: bundle_id.to_string(),
            app_name,
            style,
        });
        *self = self.normalized();
    }

    pub fn remove_app(&mut self, bundle_id: &str) {
        self.apps.retain(|rule| rule.bundle_id != bundle_id);
    }

    pub fn set_site(&mut self, host: &str, path_prefix: Option<String>, style: Style) {
        let rule = SiteStyleRule {
            host: host.to_string(),
            path_prefix,
            style,
        };
        let probe = StyleRules {
            sites: vec![rule],
            ..StyleRules::default()
        };
        let Some(clean) = probe.normalized().sites.into_iter().next() else {
            return;
        };
        self.sites.retain(|rule| rule.id() != clean.id());
        self.sites.push(clean);
        *self = self.normalized();
    }

    pub fn remove_site(&mut self, host: &str, path_prefix: Option<&str>) {
        let id = format!("{}{}", host.to_lowercase(), path_prefix.unwrap_or(""));
        self.sites.retain(|rule| rule.id() != id);
    }

    /// Terminals, password managers and secure fields: always verbatim and
    /// plain.
    fn is_forced(d: &Destination) -> bool {
        d.is_secure_field
            || d.is_terminal()
            || d.bundle_id.as_deref().is_some_and(is_password_manager)
    }

    /// The rule that "always use" would write for `destination`, so that it is
    /// the one that `resolve` then reaches: the website, unless the user
    /// already has a rule for the browser itself (an app rule beats a site
    /// rule), in which case that app rule. None for a terminal or a secure
    /// field, which are always verbatim, and when there is no app to attach a
    /// rule to.
    pub fn always_use_target(&self, destination: &Destination) -> Option<RuleTarget> {
        if Self::is_forced(destination) {
            return None;
        }
        let bundle_id = destination.bundle_id.clone().filter(|id| !id.is_empty());
        if let Some(host) = &destination.host {
            let browser_has_rule = bundle_id
                .as_ref()
                .is_some_and(|id| self.apps.iter().any(|rule| &rule.bundle_id == id));
            if !browser_has_rule {
                return Some(RuleTarget::Site { host: host.clone() });
            }
        }
        bundle_id.map(|bundle_id| RuleTarget::App {
            bundle_id,
            name: destination.app_name.clone(),
        })
    }

    /// "Always use this for" the destination's app or site. False when no rule
    /// could apply.
    pub fn always_use(&mut self, style: Style, destination: &Destination) -> bool {
        match self.always_use_target(destination) {
            Some(RuleTarget::Site { host }) => self.set_site(&host, None, style),
            Some(RuleTarget::App { bundle_id, name }) => self.set_app(&bundle_id, name, style),
            None => return false,
        }
        true
    }

    pub fn resolve(&self, d: &Destination, chosen: Option<Style>) -> StyleResolution {
        let multiline = !d.is_single_line_field && !d.is_terminal();
        let make = |style: Style, reason: String, source: StyleSource| StyleResolution {
            style,
            reason,
            source,
            allows_multiline: multiline,
            allows_rich_text: multiline && !d.is_terminal() && !d.is_secure_field,
        };
        let forced = |reason: &str| StyleResolution {
            style: Style::Verbatim,
            reason: reason.to_string(),
            source: StyleSource::Forced,
            allows_multiline: false,
            allows_rich_text: false,
        };
        // A password field is never reshaped, whatever was chosen.
        if d.is_secure_field || d.bundle_id.as_deref().is_some_and(is_password_manager) {
            return forced("Secure field");
        }
        // A terminal runs what it is given: no commands, no cleanup and
        // nothing rich, whatever was chosen.
        if d.is_terminal() {
            return forced("Terminal");
        }
        if let Some(style) = chosen {
            return make(style, "You chose this".into(), StyleSource::Dictation);
        }
        let app_name = d.app_name.as_deref().unwrap_or("this app");
        if let Some(bundle_id) = &d.bundle_id {
            if let Some(rule) = self
                .apps
                .iter()
                .rev()
                .find(|rule| &rule.bundle_id == bundle_id)
            {
                let name = rule.app_name.as_deref().unwrap_or(app_name);
                return make(
                    rule.style,
                    format!("Your rule for {name}"),
                    StyleSource::App,
                );
            }
        }
        if let Some(host) = &d.host {
            let path = d.path.as_deref().unwrap_or("/");
            let best = self
                .sites
                .iter()
                .filter(|rule| rule.matches(host, path))
                .max_by_key(|rule| {
                    (
                        rule.path_prefix.as_ref().map_or(0, |p| p.chars().count()),
                        rule.host.chars().count(),
                    )
                });
            if let Some(rule) = best {
                return make(
                    rule.style,
                    format!("Your rule for {}", rule.host),
                    StyleSource::Site,
                );
            }
            if let Some(built_in) = built_in_site_style(host, path) {
                return make(
                    self.category_style(built_in),
                    host.clone(),
                    StyleSource::BuiltInSite,
                );
            }
        }
        if let Some(built_in) = built_in_app_style(d.bundle_id.as_deref()) {
            let name = d.app_name.as_deref().unwrap_or("App");
            return make(
                self.category_style(built_in),
                format!("{name} rule"),
                StyleSource::BuiltInApp,
            );
        }
        let reason = if self.default_style == Style::Clean {
            "Default"
        } else {
            "Your default"
        };
        make(self.default_style, reason.into(), StyleSource::Global)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(bundle_id: &str) -> Destination {
        Destination {
            bundle_id: Some(bundle_id.into()),
            ..Destination::default()
        }
    }

    #[test]
    fn addresses_keep_only_scheme_host_and_path() {
        let clean =
            sanitize_url("https://user:pw@www.Example.com:8443/mail/u/0/?q=secret#frag").unwrap();
        assert_eq!(clean.url, "https://example.com/mail/u/0/");
        assert_eq!(clean.host, "example.com");
        assert_eq!(clean.path, "/mail/u/0/");
        assert_eq!(sanitize_url("https://example.com").unwrap().path, "/");
        assert!(sanitize_url("file:///Users/dev/notes.txt").is_none());
        assert!(sanitize_url("not a url").is_none());
    }

    #[test]
    fn rules_resolve_in_order() {
        let mut rules = StyleRules::default();
        assert_eq!(
            rules.resolve(&app("com.apple.mail"), None).style,
            Style::Email
        );
        assert_eq!(
            rules.resolve(&app("com.example.unknown"), None).source,
            StyleSource::Global
        );
        rules.set_app("com.apple.mail", Some("Mail".into()), Style::Clean);
        let mail = rules.resolve(&app("com.apple.mail"), None);
        assert_eq!(
            (mail.style, mail.reason.as_str()),
            (Style::Clean, "Your rule for Mail")
        );
        assert_eq!(
            rules
                .resolve(&app("com.apple.mail"), Some(Style::Code))
                .style,
            Style::Code
        );
        let terminal = rules.resolve(&app("com.apple.Terminal"), Some(Style::Email));
        assert_eq!(
            (terminal.style, terminal.allows_multiline),
            (Style::Verbatim, false)
        );
        let browser = Destination::new(
            Some("com.example.browser".into()),
            None,
            None,
            Some("https://docs.google.com/spreadsheets/d/1"),
            false,
            false,
        );
        assert_eq!(rules.resolve(&browser, None).style, Style::Document);
        rules.set_site("docs.google.com", Some("spreadsheets".into()), Style::Clean);
        assert_eq!(rules.sites[0].path_prefix.as_deref(), Some("/spreadsheets"));
        assert_eq!(rules.resolve(&browser, None).style, Style::Clean);
        rules.set_category(StyleCategory::Chat, Style::Clean);
        assert_eq!(
            rules.resolve(&app("com.tinyspeck.slackmacgap"), None).style,
            Style::Clean
        );
        rules.set_category(StyleCategory::Chat, Style::Casual);
        assert!(rules.categories.is_empty());
    }

    #[test]
    fn always_use_prefers_the_site_unless_the_browser_has_a_rule() {
        let mut rules = StyleRules::default();
        let page = Destination::new(
            Some("com.example.browser".into()),
            None,
            None,
            Some("https://example.com/a"),
            false,
            false,
        );
        assert_eq!(
            rules.always_use_target(&page),
            Some(RuleTarget::Site {
                host: "example.com".into()
            })
        );
        rules.set_app("com.example.browser", None, Style::Casual);
        assert!(matches!(
            rules.always_use_target(&page),
            Some(RuleTarget::App { .. })
        ));
        assert_eq!(rules.always_use_target(&app("com.apple.Terminal")), None);
    }
}
