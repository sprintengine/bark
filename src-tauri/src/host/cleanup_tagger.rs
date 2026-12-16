//! The cleanup tagger that the host's cleanup uses, when the owner has put a
//! model on this computer (PROTOCOL.md, "The cleanup tagger"). The host looks
//! for a model directory in the `cleanup-tagger` folder next to its config
//! file. `FAIRSPOKEN_HOST_CLEANUP_TAGGER`, then `cleanupTagger` in the config
//! file, can name another folder, or `off`.
//!
//! A model that cannot be loaded is logged in one line, and the rules clean
//! up dictations as they do without a model. It never stops the host.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bark_core::tagger::{OnnxTagger, TaggerOptions};

use super::config::HostLiveConfig;

pub(super) const CLEANUP_TAGGER_ENV: &str = "FAIRSPOKEN_HOST_CLEANUP_TAGGER";
/// The folder next to the config file where the host looks for a model.
pub(super) const DEFAULT_FOLDER: &str = "cleanup-tagger";
/// Two threads take a 400-word dictation from 41 ms on one thread to 35 ms.
/// More gain almost nothing and take cores from the speech model.
const THREADS: usize = 2;

/// Where the model comes from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Source {
    /// The environment or the config file said `off`.
    Off(&'static str),
    /// A folder that the environment or the config file named. It must
    /// hold a model.
    Named(PathBuf, &'static str),
    /// The default folder, which may not exist.
    Default(PathBuf),
}

/// `FAIRSPOKEN_HOST_CLEANUP_TAGGER` when it is set, else `cleanupTagger` in
/// the config file, else the default folder next to the config file. A
/// relative path in the file is relative to the file's folder.
pub(super) fn source(env: Option<&str>, saved: Option<&str>, config_path: &Path) -> Source {
    let config_dir = config_path.parent().unwrap_or_else(|| Path::new(""));
    let named = |value: &str, origin: &'static str, base: Option<&Path>| {
        if value.eq_ignore_ascii_case("off") {
            return Source::Off(origin);
        }
        let path = PathBuf::from(value);
        let path = match base {
            Some(base) if path.is_relative() => base.join(path),
            _ => path,
        };
        Source::Named(path, origin)
    };
    if let Some(value) = env.map(str::trim).filter(|v| !v.is_empty()) {
        return named(value, CLEANUP_TAGGER_ENV, None);
    }
    if let Some(value) = saved.map(str::trim).filter(|v| !v.is_empty()) {
        return named(
            value,
            "cleanupTagger in the host config file",
            Some(config_dir),
        );
    }
    Source::Default(config_dir.join(DEFAULT_FOLDER))
}

/// Loads the model that `source` names, logging what happened in one line.
pub(super) fn load(source: &Source) -> Option<Arc<OnnxTagger>> {
    let (path, origin) = match source {
        Source::Off(origin) => {
            println!("Cleanup tagger: off ({origin}); the rules clean up dictations");
            return None;
        }
        Source::Named(path, origin) => (path, *origin),
        // No default folder is the normal case: there is nothing to say.
        Source::Default(path) if !path.exists() => return None,
        Source::Default(path) => (path, "the default folder"),
    };
    match OnnxTagger::load(path, TaggerOptions { threads: THREADS }) {
        Ok(tagger) => {
            println!(
                "Cleanup tagger {}: loaded from {origin}; it makes the deletions of English dictations",
                tagger.model_id()
            );
            Some(Arc::new(tagger))
        }
        Err(err) => {
            eprintln!(
                "Cleanup tagger: the model in {} ({origin}) could not be loaded, so the rules clean up dictations: {err}",
                path.display()
            );
            None
        }
    }
}

/// Loads the model in the background, so that the host starts at once, and
/// hands it to `live` when it is ready. Dictations before then use the rules.
pub(super) fn load_in_background(live: Arc<HostLiveConfig>, source: Source) {
    let spawned = std::thread::Builder::new()
        .name("cleanup-tagger".into())
        .spawn(move || {
            if let Some(tagger) = load(&source) {
                live.set_cleanup_tagger(Some(tagger));
            }
        });
    if let Err(err) = spawned {
        eprintln!("Cleanup tagger: could not start loading the model, so the rules clean up dictations: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_wins_then_the_file_then_the_default_folder() {
        let config = Path::new("/Users/dev/host/host-config.json");
        assert_eq!(
            source(None, None, config),
            Source::Default(PathBuf::from("/Users/dev/host/cleanup-tagger"))
        );
        assert_eq!(
            source(Some("  "), Some("models/tagger"), config),
            Source::Named(
                PathBuf::from("/Users/dev/host/models/tagger"),
                "cleanupTagger in the host config file"
            )
        );
        assert_eq!(
            source(Some("/Users/dev/tagger"), Some("off"), config),
            Source::Named(PathBuf::from("/Users/dev/tagger"), CLEANUP_TAGGER_ENV)
        );
        assert_eq!(
            source(Some("OFF"), Some("/Users/dev/tagger"), config),
            Source::Off(CLEANUP_TAGGER_ENV)
        );
    }

    #[test]
    fn a_missing_or_broken_model_leaves_the_rules() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(&Source::Default(dir.path().join("cleanup-tagger"))).is_none());
        assert!(load(&Source::Named(
            dir.path().join("missing"),
            CLEANUP_TAGGER_ENV
        ))
        .is_none());
        std::fs::write(dir.path().join("runtime.json"), "{}").unwrap();
        assert!(load(&Source::Default(dir.path().to_path_buf())).is_none());
        assert!(load(&Source::Off(CLEANUP_TAGGER_ENV)).is_none());
    }
}
