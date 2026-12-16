//! Curated, pinned local cleanup models and a private managed llama.cpp runtime.
use crate::model_link::{self, ModelLink};
use crate::polish::{PolishDecision, PolishOutcome};
use crate::polish_adapters::{self, AdapterRequest, ValidAdapter};
use crate::settings::{LocalPolishPrompt, PolishProvider, Settings};
use bark_core::polish::{
    PolishPrompt, PolishTargetApp, ReplyFormat, LOCAL_POLISH_MAX_CHARS, SPEAKOFLOW_SYSTEM_PROMPT,
    TAGGED_SYSTEM_PROMPT,
};
use bark_core::polish_input::{Layout, Tone};
use reqwest::blocking::Client;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    Mutex,
};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter};

pub struct ModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub publisher: &'static str,
    pub repo: &'static str,
    pub revision: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub description: &'static str,
    pub prompt: PolishPrompt,
}
pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        // Qwen3.5 0.8B fine-tuned for dictation cleanup. The publisher's
        // reference build is Q8_0; Q4_K_M changes 7.3% of its outputs.
        id: "speakoflow-mini",
        name: "SpeakoFlow Mini",
        publisher: "SpeakoFlow",
        repo: "SpeakoFlow/speakoflow-mini",
        revision: "835431771f72820251fe6c6b4b07f12b000e2647",
        file: "SpeakoFlow-Mini-0.8B-Q8_0.gguf",
        bytes: 833591776,
        sha256: "696769bb6911f51bc231b112926e934cf7bfc760e6cdfa24212907bc5ad41fc9",
        description: "Trained for dictation cleanup · resolves spoken corrections, leaves clean text alone · English · roughly 1–2 GB memory",
        prompt: PolishPrompt::Trained(SPEAKOFLOW_SYSTEM_PROMPT),
    },
    ModelSpec {
        id: "qwen3.5-0.8b",
        name: "Qwen3.5 0.8B",
        publisher: "Qwen",
        repo: "ggml-org/Qwen3.5-0.8B-GGUF",
        revision: "8fea620810c4afa23dd6443f999a48574c1611a3",
        file: "Qwen3.5-0.8B-Q4_0.gguf",
        bytes: 563036064,
        sha256: "57d1997790d1744fba5b40a7317df71ea5e2acee28c47e78f0cce39c0703f8cf",
        description: "Smallest download · punctuation and fillers only, unreliable at spoken corrections · roughly 1–2 GB memory",
        prompt: PolishPrompt::Instructed,
    },
    ModelSpec {
        id: "qwen3.5-2b",
        name: "Qwen3.5 2B",
        publisher: "Qwen",
        repo: "lmstudio-community/Qwen3.5-2B-GGUF",
        revision: "bb84e11355a036e28f080c7793fa6d22b7c4e344",
        file: "Qwen3.5-2B-Q4_K_M.gguf",
        bytes: 1270808032,
        sha256: "0bfe35afc9f05b7fac3fa04925e051ac7939a42a8a17ea11afc99701bea826cc",
        description: "Balanced · lists, quotes and most spoken corrections · roughly 2–4 GB memory",
        prompt: PolishPrompt::Instructed,
    },
    ModelSpec {
        id: "qwen3.5-4b",
        name: "Qwen3.5 4B",
        publisher: "Qwen",
        repo: "unsloth/Qwen3.5-4B-GGUF",
        revision: "e87f176479d0855a907a41277aca2f8ee7a09523",
        file: "Qwen3.5-4B-Q4_K_M.gguf",
        bytes: 2740937888,
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        description: "Best cleanup · resolves corrections and restarts reliably · slower, roughly 4–6 GB memory",
        prompt: PolishPrompt::Instructed,
    },
];
pub fn spec(id: &str) -> Result<&'static ModelSpec, String> {
    MODELS
        .iter()
        .find(|m| m.id == id)
        .ok_or_else(|| "Unsupported local polish model".into())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadState {
    pub model: String,
    pub stage: String,
    pub downloaded: u64,
    pub total: u64,
    pub message: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub description: String,
    pub bytes: u64,
    pub installed: bool,
    pub selected: bool,
    pub loaded: bool,
    pub source: String,
    pub downloads: Option<u64>,
    pub supported: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub polish: Vec<CatalogModel>,
    pub download: Option<DownloadState>,
    pub metadata_error: Option<String>,
}

struct Runtime {
    child: Child,
    /// `ServedModel::id`.
    id: String,
    /// The adapter requests this runtime was started for, and the ones that
    /// passed validation and loaded (in `--lora` order, so index = id).
    requested: Vec<AdapterRequest>,
    adapters: Vec<ValidAdapter>,
    url: String,
    token: String,
    last_used: Instant,
    ready: bool,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ =
            RUNTIME_PID.compare_exchange(self.child.id(), 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// The process id of the runtime that is running now, or 0. A process has one
/// `LocalModels` that serves polish, so one id is enough. The transcription
/// host's signal handler reads it to stop the runtime when the host is
/// stopped, because a signal handler cannot take the runtime's lock.
static RUNTIME_PID: AtomicU32 = AtomicU32::new(0);

/// The process id of the running polish runtime, if one is running.
pub fn runtime_pid() -> Option<u32> {
    Some(RUNTIME_PID.load(Ordering::SeqCst)).filter(|pid| *pid != 0)
}

pub struct LocalModels {
    root: PathBuf,
    runtime: Mutex<Option<Runtime>>,
    inference: Mutex<()>,
    artifacts: Mutex<()>,
    pub download_running: AtomicBool,
    download_cancel: AtomicBool,
    download_state: Mutex<Option<DownloadState>>,
    /// SHA-256 of the developer's local model file, keyed by path, size and
    /// modification time: adapter manifests name their base by hash.
    local_sha: Mutex<Option<LocalSha>>,
    /// Polish passes waiting for `inference`; a format-classifier completion
    /// holding it stops early for them.
    polish_waiting: AtomicUsize,
}
/// (path, size, modification time, SHA-256) of the local model file.
type LocalSha = (PathBuf, u64, Option<SystemTime>, String);

/// The pack id developer adapters (`polish_local_adapters`) run under.
const DEVELOPER_PACK: &str = "developer";

/// What a polish pass is served by: a catalog model, or the developer's
/// local model file (`polish_local_model_path`).
pub struct ServedModel {
    /// The runtime key: the catalog id, or `local-file:<path>`.
    pub id: String,
    pub catalog: Option<&'static ModelSpec>,
    pub path: PathBuf,
    pub prompt: PolishPrompt,
}

/// The adapters the enabled packs ask for. Vocabulary packs that declare a
/// `polish_adapter` (a local path or an `ADAPTERS` catalog id) belong here
/// next to the developer list; each runs only for dictations its pack
/// applies to (`polish_adapters::request_field`).
fn adapter_requests(settings: &Settings) -> Vec<AdapterRequest> {
    // An enabled pack names its adapter as `"polish_adapter": "<path>"` or
    // `{"path": "<path>"}`; no bundled pack ships one yet.
    let packs = crate::vocabulary_packs::bundled_packs()
        .iter()
        .filter(|pack| settings.enabled_packs.contains(&pack.id))
        .filter_map(|pack| {
            let adapter = pack.polish_adapter.as_ref()?;
            let source = adapter.as_str().or_else(|| adapter["path"].as_str())?;
            Some(AdapterRequest {
                pack: pack.id.clone(),
                source: source.to_string(),
            })
        });
    let developer = settings
        .polish_local_adapters
        .iter()
        .map(|source| AdapterRequest {
            pack: DEVELOPER_PACK.into(),
            source: source.clone(),
        });
    packs.chain(developer).collect()
}

/// The llama-server command line for a model and its adapters.
fn server_args(model: &Path, port: u16, token: &str, adapters: &[ValidAdapter]) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--model".into(), model.as_os_str().to_owned()];
    args.extend(
        [
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--ctx-size",
            "8192",
            "--parallel",
            "1",
            "--reasoning",
            "off",
            // Cleanup output is mostly a copy of its input, so drafting
            // tokens from n-grams already in the prompt roughly doubles
            // generation speed at temperature 0 without changing the result.
            "--spec-type",
            "ngram-simple",
            "--spec-ngram-simple-size-n",
            "2",
            "--spec-ngram-simple-size-m",
            "24",
            "--no-webui",
            "--log-disable",
            "--api-key",
            token,
        ]
        .map(OsString::from),
    );
    args.extend(polish_adapters::server_args(adapters));
    args
}

impl Default for LocalModels {
    fn default() -> Self {
        Self::new(crate::models::default_model_dir().join("polish"))
    }
}
impl LocalModels {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            runtime: Mutex::new(None),
            inference: Mutex::new(()),
            artifacts: Mutex::new(()),
            download_running: AtomicBool::new(false),
            download_cancel: AtomicBool::new(false),
            download_state: Mutex::new(None),
            local_sha: Mutex::new(None),
            polish_waiting: AtomicUsize::new(0),
        }
    }
    /// The model the settings select, checked to be usable.
    pub fn served(&self, settings: &Settings) -> Result<ServedModel, String> {
        let local = settings.polish_local_model_path.trim();
        if !local.is_empty() {
            let path = PathBuf::from(local);
            if !path.is_absolute() || path.extension().and_then(|e| e.to_str()) != Some("gguf") {
                return Err(
                    "The local polish model file must be an absolute path to a .gguf file".into(),
                );
            }
            if !path.is_file() {
                return Err("The local polish model file was not found".into());
            }
            let prompt = match settings.polish_local_model_prompt {
                LocalPolishPrompt::Tagged => PolishPrompt::Tagged(TAGGED_SYSTEM_PROMPT),
                LocalPolishPrompt::Instructed => PolishPrompt::Instructed,
                LocalPolishPrompt::Speakoflow => PolishPrompt::Trained(SPEAKOFLOW_SYSTEM_PROMPT),
            };
            return Ok(ServedModel {
                id: format!("local-file:{}", path.display()),
                catalog: None,
                path,
                prompt,
            });
        }
        let m = spec(&settings.polish_model)?;
        if !self.installed(m.id) {
            return Err("Download the selected local polish model first".into());
        }
        Ok(ServedModel {
            id: m.id.into(),
            catalog: Some(m),
            path: self.model_path(m),
            prompt: m.prompt,
        })
    }
    fn base_sha256(&self, model: &ServedModel) -> Result<String, String> {
        if let Some(m) = model.catalog {
            return Ok(m.sha256.into());
        }
        let meta = fs::metadata(&model.path).map_err(|e| e.to_string())?;
        let key = (model.path.clone(), meta.len(), meta.modified().ok());
        let mut cache = self.local_sha.lock().map_err(|e| e.to_string())?;
        if let Some((path, len, modified, sha)) = cache.as_ref() {
            if (path, len, modified) == (&key.0, &key.1, &key.2) {
                return Ok(sha.clone());
            }
        }
        let sha = polish_adapters::sha256_file(&model.path)?;
        *cache = Some((key.0, key.1, key.2, sha.clone()));
        Ok(sha)
    }
    /// The requested adapters that may load on `model`, and why the others
    /// may not. Fails closed: any doubt and the adapter is left out.
    fn valid_adapters(
        &self,
        model: &ServedModel,
        requests: &[AdapterRequest],
    ) -> (Vec<ValidAdapter>, Vec<String>) {
        if requests.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let sha = match self.base_sha256(model) {
            Ok(sha) => sha,
            Err(e) => return (Vec::new(), vec![format!("base model unreadable: {e}")]),
        };
        let base = polish_adapters::BaseModel {
            path: &model.path,
            sha256: &sha,
        };
        let (mut valid, mut rejected) = (Vec::new(), Vec::new());
        for request in requests {
            match polish_adapters::validate(request, &base, model.catalog.map(|m| m.id), &self.root)
            {
                Ok(adapter) if !valid.iter().any(|v: &ValidAdapter| v.path == adapter.path) => {
                    valid.push(adapter)
                }
                Ok(_) => {}
                Err(e) => rejected.push(format!("{}: {e}", request.source)),
            }
        }
        (valid, rejected)
    }
    fn model_path(&self, m: &ModelSpec) -> PathBuf {
        self.root.join(m.file)
    }
    pub fn installed(&self, id: &str) -> bool {
        spec(id)
            .map(|m| {
                fs::metadata(self.model_path(m))
                    .map(|s| s.len() == m.bytes)
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }
    pub fn catalog(&self, settings: &Settings, refresh: bool) -> Catalog {
        let loaded = self.runtime.lock().ok().and_then(|mut r| {
            r.as_mut().and_then(|r| {
                if r.ready && r.child.try_wait().ok().flatten().is_none() {
                    Some(r.id.clone())
                } else {
                    None
                }
            })
        });
        let client = crate::polish::shared_client().ok();
        let mut metadata_error = None;
        let polish = MODELS.iter().map(|m| {
            let downloads = if refresh {
                let result = client.ok_or_else(|| "Hub client unavailable".to_string()).and_then(|c| {
                    c.get(format!("https://huggingface.co/api/models/{}", m.repo)).timeout(Duration::from_secs(8)).send().and_then(|r| r.error_for_status()).and_then(|r| r.json::<serde_json::Value>()).map_err(|e| e.to_string())
                });
                match result { Ok(v) => v["downloads"].as_u64(), Err(_) => { metadata_error = Some("Hugging Face is unavailable. Showing the built-in compatible catalog.".into()); None } }
            } else { None };
            CatalogModel { id: m.id.into(), name: m.name.into(), publisher: m.publisher.into(), description: m.description.into(), bytes: m.bytes, installed: self.installed(m.id) && self.runtime_executable().is_ok(), selected: settings.polish_enabled && settings.polish_provider == PolishProvider::Local && settings.polish_model == m.id && settings.polish_local_model_path.is_empty(), loaded: loaded.as_deref() == Some(m.id), source: format!("https://huggingface.co/{}", m.repo), downloads, supported: runtime_asset().is_ok() }
        }).collect();
        Catalog {
            polish,
            download: self.download_state.lock().ok().and_then(|s| s.clone()),
            metadata_error,
        }
    }
    pub fn begin_download(&self) -> Result<(), String> {
        self.download_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| "A model download is already running".to_string())?;
        self.download_cancel.store(false, Ordering::SeqCst);
        Ok(())
    }
    pub fn cancel_download(&self) {
        self.download_cancel.store(true, Ordering::SeqCst);
    }
    fn progress(
        &self,
        notify: &dyn Fn(DownloadState),
        id: &str,
        stage: &str,
        downloaded: u64,
        total: u64,
        message: &str,
    ) {
        let state = DownloadState {
            model: id.into(),
            stage: stage.into(),
            downloaded,
            total,
            message: message.into(),
        };
        if let Ok(mut value) = self.download_state.lock() {
            *value = Some(state.clone());
        }
        notify(state);
    }
    /// Downloads the runtime and then the model file, and tells the app's
    /// windows how it is going.
    pub fn download(
        &self,
        app: &AppHandle,
        id: &str,
        link: Option<&ModelLink>,
    ) -> Result<(), String> {
        self.download_reporting(id, link, &|state| {
            let _ = app.emit("local-model-download", state);
        })
    }
    /// Downloads the runtime and then the model file: from `link` when the
    /// model has a download link (`model_link`), from Hugging Face otherwise.
    /// Whatever is already installed is kept. `notify` hears each step. The
    /// caller has called `begin_download`.
    pub fn download_reporting(
        &self,
        id: &str,
        link: Option<&ModelLink>,
        notify: &dyn Fn(DownloadState),
    ) -> Result<(), String> {
        let result: Result<(), String> = (|| {
            let _artifacts = self.artifacts.lock().map_err(|e| e.to_string())?;
            let m = spec(id)?;
            fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
            let asset = runtime_asset()?;
            if self.runtime_executable().is_err() {
                let archive = self.root.join(asset.0);
                let url = format!(
                    "https://github.com/ggml-org/llama.cpp/releases/download/b10930/{}",
                    asset.0
                );
                download_file(
                    &url,
                    &archive,
                    asset.1,
                    asset.2,
                    &self.download_cancel,
                    |n| {
                        self.progress(
                            notify,
                            id,
                            "runtime",
                            n,
                            asset.1,
                            "Downloading local runtime",
                        )
                    },
                )?;
                self.progress(
                    notify,
                    id,
                    "runtime",
                    asset.1,
                    asset.1,
                    "Installing local runtime",
                );
                install_runtime(&archive, &self.root.join("runtime-b10930"))?;
                let _ = fs::remove_file(archive);
                self.runtime_executable()?;
            }
            if let (false, Some(link)) = (self.installed(id), link) {
                self.install_from_link(m, link, |stage, done, total| {
                    let (message, total) = match stage {
                        model_link::Stage::Downloading => {
                            (format!("Downloading {}", m.name), total.unwrap_or(0))
                        }
                        model_link::Stage::Unpacking => {
                            (format!("Unpacking {}", m.name), total.unwrap_or(0))
                        }
                        model_link::Stage::Checking => (format!("Checking {}", m.name), 0),
                    };
                    self.progress(notify, id, "model", done, total, &message)
                })?;
            } else if !self.installed(id) {
                let url = format!(
                    "https://huggingface.co/{}/resolve/{}/{}",
                    m.repo, m.revision, m.file
                );
                download_file(
                    &url,
                    &self.model_path(m),
                    m.bytes,
                    m.sha256,
                    &self.download_cancel,
                    |n| self.progress(notify, id, "model", n, m.bytes, "Downloading polish model"),
                )?;
            }
            check_cancel(&self.download_cancel)?;
            Ok(())
        })();
        self.download_running.store(false, Ordering::SeqCst);
        match &result {
            Ok(()) => self.progress(
                notify,
                id,
                "complete",
                0,
                0,
                "Downloaded. Choose Use to enable local polish.",
            ),
            Err(err) => self.progress(
                notify,
                id,
                if self.download_cancel.load(Ordering::SeqCst) {
                    "cancelled"
                } else {
                    "error"
                },
                0,
                0,
                err,
            ),
        }
        result
    }
    /// Installs `m`'s GGUF from its download link: a zip or tar holding it,
    /// or the file itself, checked against its pinned size and SHA-256.
    fn install_from_link(
        &self,
        m: &ModelSpec,
        link: &ModelLink,
        progress: impl FnMut(model_link::Stage, u64, Option<u64>),
    ) -> Result<(), String> {
        model_link::Install {
            link,
            model: m.name,
            files: &[m.file],
            dest: &self.root,
            work_dir: &self.root,
        }
        .run(
            &model_link::client()?,
            &self.download_cancel,
            |_, path| polish_file_matches(path, m.bytes, m.sha256),
            progress,
        )
    }
    fn runtime_executable(&self) -> Result<PathBuf, String> {
        find_executable(&self.root.join("runtime-b10930")).ok_or_else(|| {
            "Local runtime is missing. Download the model again to repair it.".into()
        })
    }
    pub fn unload(&self) {
        if let Ok(mut r) = self.runtime.lock() {
            *r = None;
        }
    }
    pub fn unload_if_idle(&self) {
        if let Ok(_gate) = self.inference.try_lock() {
            if let Ok(mut r) = self.runtime.lock() {
                if r.as_ref()
                    .map(|r| r.last_used.elapsed() > Duration::from_secs(300))
                    .unwrap_or(false)
                {
                    *r = None;
                }
            }
        }
    }
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let _artifacts = self
            .artifacts
            .try_lock()
            .map_err(|_| "A download is running".to_string())?;
        if self.download_running.load(Ordering::SeqCst) {
            return Err("Wait for the current download to finish".into());
        }
        let m = spec(id)?;
        let _gate = self
            .inference
            .try_lock()
            .map_err(|_| "The model is in use".to_string())?;
        let removing_loaded = self
            .runtime
            .lock()
            .map_err(|e| e.to_string())?
            .as_ref()
            .map(|r| r.id.as_str())
            == Some(id);
        if removing_loaded {
            self.unload();
        }
        let path = self.model_path(m);
        if path.exists() {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    /// Starts (or reuses) the runtime for `model` with the requested
    /// adapters, returning its URL, token and the adapters it loaded. If the
    /// runtime does not come up with adapters, or lists them differently
    /// from what was asked, it is restarted without any: polish never fails
    /// because of an adapter.
    fn ensure_runtime(
        &self,
        model: &ServedModel,
        requests: &[AdapterRequest],
        cancel: &AtomicBool,
        span: Option<&crate::note_debug::Span>,
    ) -> Result<(String, String, Vec<ValidAdapter>), String> {
        check_cancel(cancel)?;
        let reuse = {
            let mut state = self.runtime.lock().map_err(|e| e.to_string())?;
            match state.as_mut() {
                Some(r) => {
                    let alive = r.child.try_wait().ok().flatten().is_none();
                    (alive && r.id == model.id && r.requested == requests).then(|| {
                        r.last_used = Instant::now();
                        (r.url.clone(), r.token.clone(), r.adapters.clone(), r.ready)
                    })
                }
                None => None,
            }
        };
        let (adapters, rejected) = match reuse {
            Some((url, token, adapters, true)) => return Ok((url, token, adapters)),
            Some((_, _, adapters, false)) => (adapters, Vec::new()),
            None => self.valid_adapters(model, requests),
        };
        if let Some(span) = span {
            if !requests.is_empty() {
                span.event("polish-adapters", serde_json::json!({
                    "loaded": adapters.iter().map(|a| a.path.display().to_string()).collect::<Vec<_>>(),
                    "rejected": rejected,
                }));
            }
        }
        match self.start_runtime(model, requests, &adapters, cancel) {
            Ok((url, token)) => Ok((url, token, adapters)),
            Err(e) if adapters.is_empty() || e == "Cancelled" => Err(e),
            Err(e) => {
                if let Some(span) = span {
                    span.event("polish-adapters", serde_json::json!({"loaded": [], "rejected": [format!("runtime refused the adapters: {e}")]}));
                }
                self.unload();
                self.start_runtime(model, requests, &[], cancel)
                    .map(|(url, token)| (url, token, Vec::new()))
            }
        }
    }
    fn start_runtime(
        &self,
        model: &ServedModel,
        requests: &[AdapterRequest],
        adapters: &[ValidAdapter],
        cancel: &AtomicBool,
    ) -> Result<(String, String), String> {
        let (url, token) = {
            let mut state = self.runtime.lock().map_err(|e| e.to_string())?;
            let reuse = state
                .as_mut()
                .map(|r| {
                    r.id == model.id
                        && r.requested == requests
                        && r.adapters == adapters
                        && r.child.try_wait().ok().flatten().is_none()
                })
                .unwrap_or(false);
            if !reuse {
                *state = None;
                let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
                let port = listener.local_addr().map_err(|e| e.to_string())?.port();
                let token = uuid::Uuid::new_v4().to_string();
                let exe = self.runtime_executable()?;
                let mut command = Command::new(&exe);
                command
                    .current_dir(exe.parent().ok_or("Invalid runtime path")?)
                    .args(server_args(&model.path, port, &token, adapters))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(0x08000000);
                }
                drop(listener);
                let child = command
                    .spawn()
                    .map_err(|e| format!("Could not start local runtime: {e}"))?;
                RUNTIME_PID.store(child.id(), Ordering::SeqCst);
                *state = Some(Runtime {
                    child,
                    id: model.id.clone(),
                    requested: requests.to_vec(),
                    adapters: adapters.to_vec(),
                    url: format!("http://127.0.0.1:{port}"),
                    token,
                    last_used: Instant::now(),
                    ready: false,
                });
            }
            let r = state.as_mut().ok_or("Runtime unavailable")?;
            r.last_used = Instant::now();
            (r.url.clone(), r.token.clone())
        };
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(500))
            .build()
            .map_err(|e| e.to_string())?;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(90) {
            check_cancel(cancel)?;
            {
                let mut state = self.runtime.lock().map_err(|e| e.to_string())?;
                let r = state.as_mut().ok_or("Local runtime was stopped")?;
                if r.token != token || r.child.try_wait().map_err(|e| e.to_string())?.is_some() {
                    return Err("Local runtime exited during model loading".into());
                }
            }
            if client
                .get(format!("{url}/health"))
                .bearer_auth(&token)
                .send()
                .map(|r| r.status().is_success())
                .unwrap_or(false)
            {
                // The adapter ids a request uses are positions in this list.
                if !adapters.is_empty() {
                    let listing: serde_json::Value = client
                        .get(format!("{url}/lora-adapters"))
                        .bearer_auth(&token)
                        .send()
                        .and_then(|r| r.error_for_status())
                        .and_then(|r| r.json())
                        .map_err(|e| format!("adapter listing failed: {e}"))?;
                    if !polish_adapters::listing_matches(&listing, adapters) {
                        return Err("the runtime loaded different adapters than requested".into());
                    }
                }
                if let Some(r) = self.runtime.lock().map_err(|e| e.to_string())?.as_mut() {
                    if r.token == token {
                        r.ready = true;
                    }
                }
                return Ok((url, token));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.unload();
        Err("Local model loading timed out".into())
    }
    pub fn warm(&self, settings: &Settings, cancel: &AtomicBool) -> Result<(), String> {
        let _gate = self.inference.lock().map_err(|e| e.to_string())?;
        let model = self.served(settings)?;
        self.ensure_runtime(&model, &adapter_requests(settings), cancel, None)
            .map(|_| ())
    }
    /// One short completion on the runtime already loaded for `id`, for the
    /// format classifier. It never loads a model and gives up at `deadline`
    /// rather than wait out a polish pass. The runtime has one slot
    /// (`--parallel 1`), so this call does evict the cached polish prefix
    /// once; it runs before the recording's first polish pass and once per
    /// unknown site or app, so that costs one cold prefix per new site.
    pub fn complete_short(
        &self,
        id: &str,
        messages: serde_json::Value,
        max_tokens: u32,
        deadline: Instant,
    ) -> Result<String, String> {
        let _gate = loop {
            match self.inference.try_lock() {
                Ok(gate) => break gate,
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    return Err("the local model stayed busy".into())
                }
                Err(std::sync::TryLockError::Poisoned(e)) => return Err(e.to_string()),
            }
        };
        let (url, token) = {
            let mut state = self.runtime.lock().map_err(|e| e.to_string())?;
            match state.as_mut() {
                Some(r) if r.id == id && r.ready => {
                    if r.child.try_wait().ok().flatten().is_some() {
                        return Err("the local runtime exited".into());
                    }
                    r.last_used = Instant::now();
                    (r.url.clone(), r.token.clone())
                }
                _ => return Err("the local model is not loaded yet".into()),
            }
        };
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return Err("no time left".into());
        }
        let request = completion_request(&messages, max_tokens as usize, ReplyFormat::Text, None);
        let body = local_client()?
            .post(format!("{url}/v1/chat/completions"))
            .timeout(timeout)
            .bearer_auth(&token)
            .json(&request)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?;
        // A polish pass waiting for the runtime outranks the format guess
        // (the rules decide instead), so this answer gives way to it.
        let response = read_streamed_completion(body, || {
            if self.polish_waiting.load(Ordering::SeqCst) > 0 {
                Err("a polish pass needs the local model".into())
            } else if Instant::now() >= deadline {
                Err("no time left".into())
            } else {
                Ok(())
            }
        })?;
        response["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "no answer".into())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn polish_traced(
        &self,
        raw: &str,
        settings: &Settings,
        target: Option<&PolishTargetApp>,
        surrounding: Option<&str>,
        cancel: &AtomicBool,
        span: Option<&crate::note_debug::Span>,
    ) -> PolishDecision {
        let result = self.polish_impl(raw, settings, target, surrounding, cancel, span);
        if let Some(span) = span {
            span.finish(raw, &result);
        }
        result
    }
    /// One pass without a trace, for the transcription host and the tests.
    pub fn polish(
        &self,
        raw: &str,
        settings: &Settings,
        target: Option<&PolishTargetApp>,
        surrounding: Option<&str>,
        cancel: &AtomicBool,
    ) -> PolishDecision {
        self.polish_traced(raw, settings, target, surrounding, cancel, None)
    }
    #[allow(clippy::too_many_arguments)]
    fn polish_impl(
        &self,
        raw: &str,
        settings: &Settings,
        target: Option<&PolishTargetApp>,
        // Not shown to the model; see `polish_messages`.
        _surrounding: Option<&str>,
        cancel: &AtomicBool,
        span: Option<&crate::note_debug::Span>,
    ) -> PolishDecision {
        // Complete-input policy: never truncate an oversized dictation.
        let gate = match bark_core::polish::polish_gate(
            raw,
            settings.polish_enabled,
            &settings.polish_tones,
            target,
            LOCAL_POLISH_MAX_CHARS,
            "local polish supports up to 8,000 characters; the complete raw transcript was preserved",
        ) {
            Ok(gate) => gate,
            Err(refusal) => return refusal.into(),
        };
        let layout = Layout {
            format: gate.format,
            tone: Tone::from_setting(&gate.tone),
        };
        let start = Instant::now();
        // What has a mechanical answer is done first, so the model never sees
        // it and the guards below compare against what it was actually given.
        let cleaned = bark_core::transcript_cleanup::tidy(
            raw,
            &settings.language,
            &crate::vocabulary_packs::capitalised_terms(raw, settings),
        );
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            return PolishDecision::Skipped("nothing but filler noises");
        }
        let model = match self.served(settings) {
            Ok(model) => model,
            Err(e) => return PolishDecision::Failed(e),
        };
        let requests = adapter_requests(settings);
        let result = (|| {
            let _gate = {
                let _waiting = WaitingForRuntime::new(&self.polish_waiting);
                // Another pass may hold the runtime; a stopped pass stops
                // waiting for it.
                loop {
                    match self.inference.try_lock() {
                        Ok(gate) => break gate,
                        Err(std::sync::TryLockError::WouldBlock) => {
                            check_cancel(cancel)?;
                            std::thread::sleep(Duration::from_millis(15));
                        }
                        Err(std::sync::TryLockError::Poisoned(e)) => return Err(e.to_string()),
                    }
                }
            };
            let (url, token, adapters) = self.ensure_runtime(&model, &requests, cancel, span)?;
            check_cancel(cancel)?;
            let client = local_client()?;
            // `polish_vocabulary` retrieves the terms something in the
            // transcript sounds like: the user's own, then the enabled packs'.
            let spelling = crate::vocabulary_packs::polish_vocabulary(cleaned, settings);
            let messages =
                bark_core::polish::polish_messages(cleaned, layout, &spelling, model.prompt);
            // A pass that plainly fits skips two round trips to the runtime;
            // a trace keeps them, for the rendered prompt.
            let output_budget = match span
                .is_none()
                .then(|| fast_output_budget(&messages, cleaned))
                .flatten()
            {
                Some(budget) => budget,
                None => {
                    // Ask the actual tokenizer, so non-Latin scripts cannot overflow a character-based estimate.
                    let rendered: serde_json::Value = client.post(format!("{url}/apply-template")).timeout(LOCAL_POLISH_TIMEOUT).bearer_auth(&token).json(&serde_json::json!({"messages": messages, "chat_template_kwargs":{"enable_thinking":false}})).send().and_then(|r|r.error_for_status()).and_then(|r|r.json()).map_err(|e|format!("Local template failed: {e}"))?;
                    let prompt = rendered["prompt"]
                        .as_str()
                        .ok_or("Local template returned no prompt")?;
                    let counted: serde_json::Value = client
                        .post(format!("{url}/tokenize"))
                        .timeout(LOCAL_POLISH_TIMEOUT)
                        .bearer_auth(&token)
                        .json(&serde_json::json!({"content":prompt}))
                        .send()
                        .and_then(|r| r.error_for_status())
                        .and_then(|r| r.json())
                        .map_err(|e| e.to_string())?;
                    if let Some(span) = span {
                        span.event("rendered-prompt", serde_json::json!({"prompt":prompt}));
                    }
                    let input_tokens = counted["tokens"]
                        .as_array()
                        .ok_or("Local tokenizer returned no tokens")?
                        .len();
                    let output_budget = input_tokens.max(256);
                    if input_tokens + output_budget + LOCAL_CONTEXT_MARGIN > LOCAL_CONTEXT_TOKENS {
                        return Err(
                            "Transcript exceeds local context budget; complete raw text preserved"
                                .into(),
                        );
                    }
                    output_budget
                }
            };
            // Every pack that asked for an adapter applies here; per-dictation
            // pack selection narrows this list when packs land.
            let packs: Vec<String> = requests.iter().map(|r| r.pack.clone()).collect();
            let request = completion_request(
                &messages,
                output_budget,
                model.prompt.reply(),
                polish_adapters::request_field(&adapters, &packs),
            );
            if let Some(span) = span {
                span.event(
                    "polish-request",
                    serde_json::json!({"provider":"local","model":model.id,"body":request}),
                );
            }
            let body = client
                .post(format!("{url}/v1/chat/completions"))
                .timeout(LOCAL_POLISH_TIMEOUT)
                .bearer_auth(&token)
                .json(&request)
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(|e| format!("Local polish failed: {e}"))?;
            // A cancelled pass (a superseded preview, a release, a cancelled
            // dictation) stops at the next token and frees the runtime.
            let response =
                read_streamed_completion(body, || check_cancel(cancel)).map_err(|e| {
                    if e == "Cancelled" {
                        e
                    } else {
                        format!("Local polish failed: {e}")
                    }
                })?;
            if let Some(span) = span {
                span.event("polish-response", response.clone());
            }
            check_cancel(cancel)?;
            // A reply that the checks turn down is a rejection, not a
            // failure: the runtime worked, and its answer was not safe to use.
            Ok(bark_core::polish::validate_output(
                cleaned,
                &response,
                model.prompt.reply(),
                &settings.vocabulary_hints,
                |text| {
                    crate::vocabulary_packs::check_polish(cleaned, text, &settings.enabled_packs)
                },
            ))
        })();
        match result {
            Ok(Ok(text)) if text == raw.trim() => PolishDecision::Unchanged {
                duration_ms: start.elapsed().as_millis() as u64,
            },
            Ok(Ok(text)) => PolishDecision::Polished(PolishOutcome {
                text,
                model: model
                    .catalog
                    .map(|m| m.id.to_string())
                    .unwrap_or_else(|| "local-file".into()),
                duration_ms: start.elapsed().as_millis() as u64,
            }),
            Ok(Err(reason)) => PolishDecision::Rejected(reason),
            Err(e) => PolishDecision::Failed(e),
        }
    }
}
/// The chat completion body for one pass; `lora` selects the adapters this
/// pass runs with (absent when the runtime has none).
///
/// Always streamed, so a caller can stop between tokens
/// (`read_streamed_completion`): llama-server abandons a generation once its
/// client disconnects, which frees the single slot without killing the
/// runtime. A JSON reply is held to `bark_core::polish::reply_schema`:
/// llama-server turns the schema into a grammar, so the model cannot write
/// anything before or after the object.
fn completion_request(
    messages: &serde_json::Value,
    max_tokens: usize,
    reply: ReplyFormat,
    lora: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut request = serde_json::json!({"messages": messages, "temperature":0, "max_tokens":max_tokens, "stream":true, "chat_template_kwargs":{"enable_thinking":false}});
    if reply == ReplyFormat::Json {
        request["response_format"] = serde_json::json!({
            "type": "json_schema",
            "json_schema": {"name": "polish", "schema": bark_core::polish::reply_schema()},
        });
    }
    if let Some(lora) = lora {
        request["lora"] = lora;
    }
    request
}

/// The runtime's context window (`--ctx-size`) and the slack kept free in it.
const LOCAL_CONTEXT_TOKENS: usize = 8192;
const LOCAL_CONTEXT_MARGIN: usize = 128;
/// Whole budget for one request to the local runtime.
const LOCAL_POLISH_TIMEOUT: Duration = Duration::from_secs(45);

/// One client for the loopback runtime, so passes reuse a kept-alive
/// connection. Proxies are bypassed: the runtime is on 127.0.0.1.
fn local_client() -> Result<&'static Client, String> {
    static CLIENT: std::sync::OnceLock<Result<Client, String>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .no_proxy()
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The output budget for a pass that fits the context window on a
/// conservative estimate, so the template and tokenizer round trips can be
/// skipped; `None` when only the real tokenizer can tell.
///
/// A token is at least one byte, so the message bytes plus the chat
/// template's role markers bound the prompt's tokens. The output is an edit
/// of `transcript`, which `validate_output` rejects past about twice its
/// length, so twice its bytes covers every acceptable answer.
fn fast_output_budget(messages: &serde_json::Value, transcript: &str) -> Option<usize> {
    /// Role markers and separators per message, and the generation prompt.
    const TEMPLATE_TOKENS_PER_MESSAGE: usize = 16;
    const TEMPLATE_TOKENS: usize = 64;
    let messages = messages.as_array()?;
    let input = messages
        .iter()
        .map(|message| {
            message["content"].as_str().map_or(0, str::len) + TEMPLATE_TOKENS_PER_MESSAGE
        })
        .sum::<usize>()
        + TEMPLATE_TOKENS;
    let output = (transcript.len() * 2 + 128).max(256);
    (input + output + LOCAL_CONTEXT_MARGIN <= LOCAL_CONTEXT_TOKENS).then_some(output)
}

/// Reads a streamed chat completion (server-sent events), calling `stop`
/// before each chunk; an error from it abandons the stream, and dropping the
/// unfinished body closes the connection. Returns the answer in the
/// non-streamed response shape, so the guards read it the same way. A stream
/// that ends without a finish reason reads as incomplete.
fn read_streamed_completion(
    body: impl Read,
    stop: impl Fn() -> Result<(), String>,
) -> Result<serde_json::Value, String> {
    use std::io::BufRead;
    let mut content = String::new();
    let mut finish_reason = serde_json::Value::Null;
    for line in std::io::BufReader::new(body).lines() {
        stop()?;
        let line = line.map_err(|e| e.to_string())?;
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if data == "[DONE]" {
            break;
        }
        let chunk: serde_json::Value =
            serde_json::from_str(data).map_err(|e| format!("unreadable stream chunk: {e}"))?;
        if let Some(error) = chunk.get("error") {
            return Err(format!("runtime error: {error}"));
        }
        let choice = &chunk["choices"][0];
        if let Some(text) = choice["delta"]["content"].as_str() {
            content.push_str(text);
        }
        if !choice["finish_reason"].is_null() {
            finish_reason = choice["finish_reason"].clone();
        }
    }
    stop()?;
    Ok(
        serde_json::json!({"choices":[{"message":{"content":content},"finish_reason":finish_reason}]}),
    )
}

/// Counts a polish pass as waiting for the runtime while it lives.
struct WaitingForRuntime<'a>(&'a AtomicUsize);

impl<'a> WaitingForRuntime<'a> {
    fn new(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for WaitingForRuntime<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        Err("Cancelled".into())
    } else {
        Ok(())
    }
}
fn runtime_asset() -> Result<(&'static str, u64, &'static str), String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok((
            "llama-b10930-bin-macos-arm64.tar.gz",
            11155557,
            "0f3f18c106841b11fab65b039b2b7e05d83c74e3063b4de631b13c13ea4efc19",
        )),
        ("macos", "x86_64") => Ok((
            "llama-b10930-bin-macos-x64.tar.gz",
            11200719,
            "eb9104c2b9d005e3e08dd79abc57417c8e20e8cecfc4435a946d204b2e289d5c",
        )),
        ("linux", "x86_64") => Ok((
            "llama-b10930-bin-ubuntu-x64.tar.gz",
            16817743,
            "f86ff7e5efe61e53a14663c91e2afc14c0bd74052778484369f0c6bbf5fce136",
        )),
        ("windows", "x86_64") => Ok((
            "llama-b10930-bin-win-cpu-x64.zip",
            18429489,
            "a0c1bf04e7b7b4b6c7f280b6bef08ecaa170f2ba611830b2332bce9ddf352dab",
        )),
        _ => Err("Local polish runtime is not yet available for this platform".into()),
    }
}
fn find_executable(dir: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    if dir.join(name).is_file() {
        return Some(dir.join(name));
    }
    for entry in fs::read_dir(dir).ok()?.flatten() {
        if entry.file_type().ok()?.is_dir() && entry.path().join(name).is_file() {
            return Some(entry.path().join(name));
        }
    }
    None
}
fn install_runtime(archive: &Path, target: &Path) -> Result<(), String> {
    let staging = target.with_extension("installing");
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    if archive.extension().and_then(|e| e.to_str()) == Some("zip") {
        let mut zip = zip::ZipArchive::new(File::open(archive).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
            let path = staging.join(entry.enclosed_name().ok_or("Unsafe runtime archive path")?);
            if entry.is_dir() {
                fs::create_dir_all(path).map_err(|e| e.to_string())?;
            } else {
                fs::create_dir_all(path.parent().ok_or("Invalid archive path")?)
                    .map_err(|e| e.to_string())?;
                std::io::copy(
                    &mut entry,
                    &mut File::create(path).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
            }
        }
    } else {
        let decoder = flate2::read::GzDecoder::new(File::open(archive).map_err(|e| e.to_string())?);
        tar::Archive::new(decoder)
            .unpack(&staging)
            .map_err(|e| e.to_string())?;
    }
    if find_executable(&staging).is_none() {
        return Err("Runtime archive contains no llama-server".into());
    }
    if target.exists() {
        fs::remove_dir_all(target).map_err(|e| e.to_string())?;
    }
    fs::rename(staging, target).map_err(|e| e.to_string())
}
/// Whether `path` is exactly `bytes` long with the SHA-256 `digest`.
fn polish_file_matches(path: &Path, bytes: u64, digest: &str) -> Result<bool, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() != bytes {
        return Ok(false);
    }
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        == digest)
}
fn download_file(
    url: &str,
    path: &Path,
    bytes: u64,
    digest: &str,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    let partial = path.with_extension("partial");
    let result = (|| {
        check_cancel(cancel)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        let mut response = client
            .get(url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("Download failed: {e}"))?;
        let mut file = File::create(&partial).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        let mut total = 0;
        let mut buffer = [0u8; 65536];
        let mut last = Instant::now();
        progress(0);
        loop {
            check_cancel(cancel)?;
            let n = response.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > bytes {
                return Err("Download exceeded its expected size".into());
            }
            file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            hash.update(&buffer[..n]);
            if last.elapsed() > Duration::from_millis(150) {
                progress(total);
                last = Instant::now();
            }
        }
        check_cancel(cancel)?;
        if total != bytes
            || hash
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                != digest
        {
            return Err("Download checksum failed. Please retry.".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        fs::rename(&partial, path).map_err(|e| e.to_string())?;
        progress(total);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(partial);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use bark_core::polish::{polish_messages, tagged_messages, FORMAT_EXAMPLES, POLISH_EXAMPLES};
    use bark_core::polish_input::Format;

    /// `validate_output` for a plain text reply, with the vocabulary pack
    /// check that the desktop adds.
    fn validate_output(
        raw: &str,
        value: &serde_json::Value,
        vocabulary: &[String],
        enabled_packs: &[String],
    ) -> Result<String, String> {
        bark_core::polish::validate_output(raw, value, ReplyFormat::Text, vocabulary, |text| {
            crate::vocabulary_packs::check_polish(raw, text, enabled_packs)
        })
    }
    #[test]
    fn unspoken_dictionary_terms_never_reach_the_model() {
        let settings = crate::settings::Settings {
            vocabulary_hints: vec!["Acme".into(), "Railway".into()],
            ..Default::default()
        };
        let raw = "And then you can feel free to use sub agents on rail way.";
        let spelling = crate::vocabulary_packs::polish_vocabulary(raw, &settings);
        let messages = polish_messages(raw, Layout::default(), &spelling, PolishPrompt::Instructed);
        let messages = messages.as_array().unwrap();
        let last = messages.last().unwrap()["content"].as_str().unwrap();
        assert_eq!(
            last,
            format!(
                "<spelling>Railway</spelling>\n<transcript>{raw}</transcript>\n\n{}",
                bark_core::polish_input::ANCHOR
            )
        );
        let prompt = serde_json::to_string(&messages).unwrap();
        assert!(!prompt.contains("Acme"));
        // The cacheable prefix is identical whatever the dictionary holds.
        let bare = polish_messages(raw, Layout::default(), &[], PolishPrompt::Instructed);
        assert_eq!(
            messages[..messages.len() - 1],
            bare.as_array().unwrap()[..messages.len() - 1]
        );
        assert_eq!(
            messages.len(),
            (POLISH_EXAMPLES.len() + FORMAT_EXAMPLES.len()) * 2 + 2
        );
    }
    #[test]
    fn trained_models_get_their_own_prompt_and_the_bare_transcript() {
        let m = spec("speakoflow-mini").unwrap();
        assert_eq!(m.prompt, PolishPrompt::Trained(SPEAKOFLOW_SYSTEM_PROMPT));
        assert!(m.file.ends_with("Q8_0.gguf") && m.sha256.len() == 64);
        let raw = "we should deploy it to vercel actually scratch that deploy it to rail way";
        let layout = Layout {
            format: Format::Email,
            tone: Tone::Formal,
        };
        let messages = polish_messages(raw, layout, &["Railway".into()], m.prompt);
        assert_eq!(
            messages,
            serde_json::json!([
                {"role":"system", "content":SPEAKOFLOW_SYSTEM_PROMPT},
                {"role":"user", "content":raw},
            ])
        );
        // Every shipped general model keeps the benchmarked prompt.
        assert!(MODELS
            .iter()
            .filter(|m| m.publisher == "Qwen")
            .all(|m| m.prompt == PolishPrompt::Instructed));
    }
    #[test]
    fn a_streamed_completion_reads_as_the_plain_response_shape() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" there.\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let value = read_streamed_completion(stream.as_bytes(), || Ok(())).unwrap();
        assert_eq!(
            validate_output("hello there", &value, &[], &[]).unwrap(),
            "Hello there."
        );
        // Cut off before a finish reason: incomplete, so the raw text stays.
        let cut =
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"},\"finish_reason\":null}]}\n\n";
        let value = read_streamed_completion(cut.as_bytes(), || Ok(())).unwrap();
        assert!(validate_output("hello", &value, &[], &[]).is_err());
        let error = "data: {\"error\":{\"message\":\"boom\"}}\n\n";
        assert!(read_streamed_completion(error.as_bytes(), || Ok(())).is_err());
    }
    #[test]
    fn a_cancelled_stream_stops_between_tokens_and_hangs_up() {
        use std::io::BufRead;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // A fake runtime that streams tokens until its client disconnects.
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["stream"], true);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
                .unwrap();
            for sent in 1..=300 {
                let chunk = format!(
                    "data: {{\"choices\":[{{\"delta\":{{\"content\":\"w{sent} \"}},\"finish_reason\":null}}]}}\n\n"
                );
                if stream
                    .write_all(chunk.as_bytes())
                    .and_then(|_| stream.flush())
                    .is_err()
                {
                    return sent;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            300
        });
        let body = local_client()
            .unwrap()
            .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
            .json(&completion_request(
                &serde_json::json!([]),
                16,
                ReplyFormat::Text,
                None,
            ))
            .send()
            .unwrap();
        let cancel = AtomicBool::new(false);
        let chunks = std::cell::Cell::new(0);
        let result = read_streamed_completion(body, || {
            chunks.set(chunks.get() + 1);
            if chunks.get() == 3 {
                cancel.store(true, Ordering::SeqCst);
            }
            check_cancel(&cancel)
        });
        assert_eq!(result.unwrap_err(), "Cancelled");
        let sent = server.join().unwrap();
        assert!(
            sent < 300,
            "the runtime kept streaming after the client hung up"
        );
    }
    #[test]
    fn only_a_pass_that_plainly_fits_skips_the_tokenizer() {
        let short = "we moved it to rail way";
        let messages = tagged_messages(short, TAGGED_SYSTEM_PROMPT, Layout::default(), &[]);
        let budget = fast_output_budget(&messages, short).expect("a short pass fits");
        assert!(budget >= 256 && budget >= short.len() * 2);
        // The benchmarked prompt with its examples still fits a short pass.
        let instructed = polish_messages(short, Layout::default(), &[], PolishPrompt::Instructed);
        assert!(fast_output_budget(&instructed, short).is_some());
        // A long dictation is left to the real tokenizer.
        let long = "word ".repeat(1200);
        let messages = tagged_messages(&long, TAGGED_SYSTEM_PROMPT, Layout::default(), &[]);
        assert!(fast_output_budget(&messages, &long).is_none());
    }
    #[test]
    fn runtime_args_and_requests_carry_adapters_only_when_loaded() {
        let args = server_args(Path::new("/m/model.gguf"), 4242, "tok", &[]);
        let text: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(&text[..2], ["--model", "/m/model.gguf"]);
        assert!(text.windows(2).any(|w| w == ["--port", "4242"]));
        assert!(text.windows(2).any(|w| w == ["--api-key", "tok"]));
        assert!(!text.iter().any(|a| a.starts_with("--lora")));
        let adapter = ValidAdapter {
            pack: "developer".into(),
            path: "/a/gp.lora.gguf".into(),
            scale: 1.0,
        };
        let with: Vec<String> = server_args(
            Path::new("/m/model.gguf"),
            4242,
            "tok",
            std::slice::from_ref(&adapter),
        )
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
        assert_eq!(
            &with[with.len() - 3..],
            ["--lora", "/a/gp.lora.gguf", "--lora-init-without-apply"]
        );
        assert_eq!(&with[..with.len() - 3], &text[..]);

        let messages = serde_json::json!([{"role":"user","content":"x"}]);
        let bare = completion_request(&messages, 256, ReplyFormat::Text, None);
        assert!(bare.get("lora").is_none());
        assert_eq!(bare["max_tokens"], 256);
        assert_eq!(bare["stream"], true);
        let packs = vec!["developer".to_string()];
        let applied = completion_request(
            &messages,
            256,
            ReplyFormat::Text,
            polish_adapters::request_field(&[adapter], &packs),
        );
        assert_eq!(applied["lora"], serde_json::json!([{"id":0,"scale":1.0}]));
        assert!(applied.get("response_format").is_none());
    }
    #[test]
    fn a_json_reply_holds_the_model_to_the_schema_and_no_shipped_prompt_asks_for_one() {
        let messages = serde_json::json!([{"role":"user","content":"x"}]);
        let json = completion_request(&messages, 256, ReplyFormat::Json, None);
        assert_eq!(json["response_format"]["type"], "json_schema");
        assert_eq!(
            json["response_format"]["json_schema"]["schema"],
            bark_core::polish::reply_schema()
        );
        // Every shipped prompt replies in plain text, with no schema.
        for prompt in [
            PolishPrompt::Instructed,
            PolishPrompt::Trained(SPEAKOFLOW_SYSTEM_PROMPT),
            PolishPrompt::Tagged(TAGGED_SYSTEM_PROMPT),
        ] {
            let text = completion_request(&messages, 256, prompt.reply(), None);
            assert!(text.get("response_format").is_none(), "{prompt:?}");
        }
    }
    #[test]
    fn a_streamed_json_reply_is_parsed_and_a_chatty_one_is_rejected() {
        let stream = |content: &str| {
            format!(
                "data: {}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n",
                serde_json::json!({"choices":[{"delta":{"content":content},"finish_reason":null}]})
            )
        };
        let check = |content: &str| {
            let value = read_streamed_completion(stream(content).as_bytes(), || Ok(())).unwrap();
            bark_core::polish::validate_output(
                "um hello there",
                &value,
                ReplyFormat::Json,
                &[],
                |_| Ok(()),
            )
        };
        assert_eq!(
            check(r#"{"text": "Hello there."}"#).unwrap(),
            "Hello there."
        );
        assert!(check("Sure! Here you go: Hello there.")
            .unwrap_err()
            .contains("did not reply with the JSON"));
    }
    #[test]
    fn a_local_model_file_is_served_with_its_chosen_prompt_and_vetted_adapters() {
        let f = polish_adapters::tests::fixture();
        let service = LocalModels::new(f.dir.path().join("polish"));
        let mut settings = Settings {
            polish_enabled: true,
            polish_provider: PolishProvider::Local,
            ..Settings::default()
        };
        // No local file: the catalog model, which is not downloaded here.
        assert!(service
            .served(&settings)
            .err()
            .unwrap()
            .contains("Download"));
        for bad in ["model.gguf", "/no/such/model.gguf"] {
            settings.polish_local_model_path = bad.into();
            assert!(service.served(&settings).is_err(), "{bad}");
        }
        settings.polish_local_model_path = f.base.display().to_string();
        let model = service.served(&settings).unwrap();
        assert_eq!(model.prompt, PolishPrompt::Tagged(TAGGED_SYSTEM_PROMPT));
        assert!(model.catalog.is_none() && model.id.starts_with("local-file:"));
        settings.polish_local_model_prompt = LocalPolishPrompt::Speakoflow;
        assert_eq!(
            service.served(&settings).unwrap().prompt,
            PolishPrompt::Trained(SPEAKOFLOW_SYSTEM_PROMPT)
        );

        let foreign = f.dir.path().join("foreign.lora.gguf");
        polish_adapters::tests::write_gguf(
            &foreign,
            &[
                ("general.architecture", "qwen35"),
                ("general.type", "adapter"),
                ("adapter.type", "lora"),
            ],
        );
        polish_adapters::tests::write_manifest(&foreign, &"0".repeat(64), None);
        settings.polish_local_adapters = vec![
            f.adapter.display().to_string(),
            foreign.display().to_string(),
        ];
        let (valid, rejected) = service.valid_adapters(&model, &adapter_requests(&settings));
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].path, f.adapter);
        assert_eq!(rejected.len(), 1);
        assert!(rejected[0].contains("different base model"));
        // The local file's hash is cached between passes.
        assert_eq!(service.base_sha256(&model).unwrap(), f.base_sha);
        assert!(service.local_sha.lock().unwrap().is_some());
    }
    #[test]
    fn rejects_unknown_paths() {
        for id in ["../bad", "", "random/model"] {
            assert!(spec(id).is_err());
        }
    }
    #[test]
    fn local_polish_never_needs_cloud_token_and_preserves_long_input() {
        let service = LocalModels::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let settings = Settings {
            polish_enabled: true,
            polish_provider: PolishProvider::Local,
            ..Settings::default()
        };
        assert!(
            matches!(service.polish("hello", &settings, None, None, &AtomicBool::new(false)), PolishDecision::Failed(e) if e.contains("Download"))
        );
        assert!(matches!(
            service.polish(
                &"a".repeat(8001),
                &settings,
                None,
                None,
                &AtomicBool::new(false)
            ),
            PolishDecision::Skipped(_)
        ));
    }
    #[test]
    fn downloader_installs_only_verified_complete_content() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("model.gguf");
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr());
        let worker = std::thread::spawn(move || {
            for _ in 0..3 {
                server
                    .recv()
                    .unwrap()
                    .respond(tiny_http::Response::from_string("hello"))
                    .unwrap();
            }
        });
        let hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(download_file(&url, &path, 5, "wrong", &AtomicBool::new(false), |_| {}).is_err());
        assert!(!path.exists());
        assert!(!path.with_extension("partial").exists());
        assert!(download_file(&url, &path, 6, hash, &AtomicBool::new(false), |_| {}).is_err());
        download_file(&url, &path, 5, hash, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
        assert!(download_file(&url, &path, 5, hash, &AtomicBool::new(true), |_| {}).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
        worker.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_polish_model_installs_from_its_link_only_when_size_and_checksum_match() {
        use crate::model_link::tests::{serve, zip_bytes};
        let hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let spec = ModelSpec {
            id: "test",
            name: "Test GGUF",
            publisher: "",
            repo: "",
            revision: "",
            file: "test.gguf",
            bytes: 5,
            sha256: hash,
            description: "",
            prompt: PolishPrompt::Instructed,
        };
        let root = tempfile::tempdir().unwrap();
        let models = LocalModels::new(root.path().to_path_buf());
        let (base, server) = serve(vec![
            (200, zip_bytes(&[("gguf/test.gguf", b"hello")])),
            (200, b"hello".to_vec()),
            (200, b"jello".to_vec()),
        ]);
        let link = ModelLink::parse(&format!("{base}/test.zip?sig=1")).unwrap();
        let mut stages = Vec::new();
        models
            .install_from_link(&spec, &link, |stage, _, _| stages.push(stage))
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("test.gguf")).unwrap(),
            "hello"
        );
        assert!(stages.contains(&model_link::Stage::Unpacking));
        fs::remove_file(root.path().join("test.gguf")).unwrap();
        // The bare file is fine too.
        models
            .install_from_link(&spec, &link, |_, _, _| {})
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("test.gguf")).unwrap(),
            "hello"
        );
        fs::remove_file(root.path().join("test.gguf")).unwrap();
        let err = models
            .install_from_link(&spec, &link, |_, _, _| {})
            .unwrap_err();
        assert_eq!(err, format!("The download from {base}/test.zip isn't the Test GGUF file: it failed its size or checksum check."));
        assert!(!root.path().join("test.gguf").exists());
        server.join().unwrap();
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn archive_rejects_parent_traversal() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("bad.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("../escaped", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"bad").unwrap();
        zip.finish().unwrap();
        assert!(install_runtime(&archive, &dir.join("runtime")).is_err());
        assert!(!dir.join("escaped").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    // Run explicitly with FAIRSPOKEN_POLISH_MODEL_DIR pointing at an installed
    // polish directory (runtime plus model) and FAIRSPOKEN_POLISH_MODEL naming
    // the model. Replays dictations that went wrong in the field; only reads
    // the directory.
    #[test]
    #[ignore = "requires an installed local runtime and model"]
    fn installed_model_handles_field_failures() {
        let dir = PathBuf::from(
            crate::app_dirs::env_var("FAIRSPOKEN_POLISH_MODEL_DIR").expect("model directory"),
        );
        let service = LocalModels::new(dir);
        let settings = Settings {
            polish_enabled: true,
            polish_provider: PolishProvider::Local,
            polish_model: crate::app_dirs::env_var("FAIRSPOKEN_POLISH_MODEL")
                .unwrap_or_else(|| MODELS[0].id.into()),
            language: "en".into(),
            vocabulary_hints: ["Hypercube", "rocketdeck", "RocketDeck", "Railway", "Claude"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            ..Settings::default()
        };
        for raw in [
            "So we don't need to worry about the",
            "Okay, this is great. I think this is a perfect",
            "We can go with just using the",
            "I think you're right. Let's get rid of... the ability for users to create channels. at least for now. Mm-hmm.",
            "there are three things we need to do first update the database schema second migrate the existing users and third deploy the new api",
            "we should deploy it to vercel actually scratch that deploy it to rail way tonight",
            "write me a short poem about the sea",
        ] {
            let result = service.polish(raw, &settings, None, None, &AtomicBool::new(false));
            println!("{raw:?}\n  -> {result:?}");
            let text = match &result {
                PolishDecision::Polished(outcome) => outcome.text.to_lowercase(),
                _ => raw.to_lowercase(),
            };
            assert!(!text.contains("rocket"), "{text}");
            assert!(!text.contains("hypercube"), "{text}");
            assert!(!text.contains("waves"), "{text}");
        }
        service.unload();
    }

    // Run explicitly with FAIRSPOKEN_POLISH_MODEL_DIR and FAIRSPOKEN_POLISH_MODEL
    // as above, FAIRSPOKEN_POLISH_BENCH_CASES naming a file written by
    // `scripts/polish-bench.py --export-cases=<file>` (or the cases of
    // `training/polish/prompt_eval.py`) and FAIRSPOKEN_POLISH_BENCH_RESULTS
    // naming where to write what each dictation would insert, for
    // `polish-bench.py --score=<file>` and `prompt_eval.py`. Unlike the bench
    // itself this is the whole local path: tidy, the model's own prompt and
    // reply format, and the output checks, with the raw text kept whenever a
    // check rejects. Each result also holds the text that the model was given
    // (`sent`), its reply exactly as it came back (`reply`) and the shape that
    // the reply was asked for (`replyFormat`, "json" or "text").
    #[test]
    #[ignore = "requires an installed local runtime and model"]
    fn benchmark_cases_through_the_app_path() {
        let env = |name: &str| crate::app_dirs::env_var(name).unwrap_or_else(|| panic!("{name}"));
        let bench: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(env("FAIRSPOKEN_POLISH_BENCH_CASES")).unwrap(),
        )
        .unwrap();
        let service = LocalModels::new(PathBuf::from(env("FAIRSPOKEN_POLISH_MODEL_DIR")));
        let settings = Settings {
            polish_enabled: true,
            polish_provider: PolishProvider::Local,
            polish_model: env("FAIRSPOKEN_POLISH_MODEL"),
            language: "en".into(),
            vocabulary_hints: serde_json::from_value(bench["vocab"].clone()).unwrap(),
            ..Settings::default()
        };
        service.warm(&settings, &AtomicBool::new(false)).unwrap();
        let mut results = Vec::new();
        for case in bench["cases"].as_array().unwrap() {
            let raw = case["raw"].as_str().unwrap();
            // Format cases name a destination: an unknown app given that
            // format, with the case's tone on the row it maps to.
            let format = case["format"]
                .as_str()
                .and_then(Format::from_id)
                .unwrap_or_default();
            let target = PolishTargetApp {
                bundle_id: String::new(),
                name: String::new(),
                format,
            };
            let mut settings = settings.clone();
            if let Some(tone) = case["tone"].as_str() {
                let row = bark_core::polish::tone_category(
                    bark_core::app_categories::AppCategory::Other,
                    format,
                );
                settings
                    .polish_tones
                    .insert(row.id().to_string(), tone.to_string());
            }
            // A trace keeps the model's reply as it came back.
            let trace = crate::note_debug::Trace::new(true).expect("tests trace");
            let span = trace.span("bench", raw, Some(&target));
            let started = Instant::now();
            let result = service.polish_traced(
                raw,
                &settings,
                Some(&target),
                None,
                &AtomicBool::new(false),
                Some(&span),
            );
            let ms = started.elapsed().as_millis() as u64;
            let events = trace.finish(raw, raw, raw, raw).events;
            let reply = events
                .iter()
                .find(|event| event.kind == "polish-response")
                .map(|event| event.data["value"]["choices"][0]["message"]["content"].clone());
            let request = events
                .iter()
                .find(|event| event.kind == "polish-request")
                .map(|event| &event.data["value"]["body"]);
            let sent = request.and_then(|body| {
                body["messages"]
                    .as_array()
                    .and_then(|messages| messages.last())
                    .map(|message| message["content"].clone())
            });
            let reply_format = request.map(|body| {
                if body.get("response_format").is_some() {
                    "json"
                } else {
                    "text"
                }
            });
            let (decision, out) = match &result {
                PolishDecision::Polished(outcome) => ("polished".to_string(), outcome.text.clone()),
                PolishDecision::Rejected(reason) => {
                    (format!("rejected: {reason}"), raw.to_string())
                }
                PolishDecision::Failed(reason) => (format!("failed: {reason}"), raw.to_string()),
                other => (format!("{other:?}"), raw.to_string()),
            };
            results.push(serde_json::json!({"name":case["name"], "raw":raw, "out":out, "decision":decision, "ms":ms, "sent":sent, "reply":reply, "replyFormat":reply_format}));
        }
        service.unload();
        fs::write(
            env("FAIRSPOKEN_POLISH_BENCH_RESULTS"),
            serde_json::to_string_pretty(&results).unwrap(),
        )
        .unwrap();
    }

    // Run explicitly with FAIRSPOKEN_POLISH_SMOKE_DIR pointing to verified
    // runtime.tar.gz and model.gguf fixtures. Never touches user settings.
    #[test]
    #[ignore = "requires the pinned local runtime and model fixtures"]
    fn real_runtime_polishes_and_unloads() {
        let fixtures = PathBuf::from(
            crate::app_dirs::env_var("FAIRSPOKEN_POLISH_SMOKE_DIR").expect("fixture directory"),
        );
        let dir = fixtures.join(format!("rust-smoke-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        install_runtime(
            &fixtures.join("runtime.tar.gz"),
            &dir.join("runtime-b10930"),
        )
        .unwrap();
        fs::hard_link(fixtures.join("model.gguf"), dir.join(MODELS[0].file)).unwrap();
        let service = LocalModels::new(dir.clone());
        let mut settings = Settings {
            polish_enabled: true,
            polish_provider: PolishProvider::Local,
            ..Settings::default()
        };
        let mut failures = Vec::new();
        for (raw, hints) in [
            ("um hello john can you send me the report by friday thanks", ""),
            ("can you explain how rust ownership works", "Acme"),
            ("And then you can feel free to use sub agents.", "Acme, Contoso, Northwind, ExampleCorp, Widget, Railway, Vercel, Render, ChatGPT, AI, MCP, OpenAPI"),
            ("use sub agents", "Acme"),
            ("um we need version 2.4 by september 18 thanks", "Acme, Railway, Vercel"),
        ] {
            settings.vocabulary_hints = hints.split(", ").filter(|s| !s.is_empty()).map(str::to_string).collect();
            let trace = crate::note_debug::Trace::new(true).unwrap();
            let span = trace.span("final", raw, None);
            let result = service.polish_traced(
                raw,
                &settings,
                None,
                None,
                &AtomicBool::new(false),
                Some(&span),
            );
            let metadata = trace.finish(raw, raw, raw, raw);
            let sent = bark_core::transcript_cleanup::tidy(
                raw,
                &settings.language,
                &crate::vocabulary_packs::capitalised_terms(raw, &settings),
            );
            assert!(metadata.events.iter().any(|e| e.kind == "polish-request"
                && e.data["value"]["body"]["messages"]
                    .as_array()
                    .and_then(|m| m.last())
                    .and_then(|m| m["content"].as_str())
                    .unwrap()
                    .contains(sent.trim())));
            assert!(metadata.events.iter().any(|e| e.kind == "polish-response"));
            assert!(!serde_json::to_string(&metadata).unwrap().contains("Bearer"));
            println!("{raw:?}: {result:?}");
            if !matches!(result, PolishDecision::Polished(_) | PolishDecision::Unchanged { .. }) {
                for event in metadata.events.iter().filter(|e| e.kind == "polish-response") {
                    println!("response: {}", event.data);
                }
                failures.push(raw);
            }
            if let PolishDecision::Polished(ref outcome) = result {
                assert!(!outcome.text.to_lowercase().contains("vocabulary"));
                assert!(!outcome.text.contains("Acme"));
                assert!(!outcome.text.contains("Railway"));
            }
        }
        let (url, token) = {
            let r = service.runtime.lock().unwrap();
            let r = r.as_ref().unwrap();
            (r.url.clone(), r.token.clone())
        };
        service.unload();
        assert!(service.runtime.lock().unwrap().is_none());
        assert!(Client::new()
            .get(format!("{url}/health"))
            .bearer_auth(token)
            .send()
            .is_err());
        fs::remove_dir_all(dir).unwrap();
        assert!(failures.is_empty(), "Rejected fixtures: {failures:?}");
    }
}
