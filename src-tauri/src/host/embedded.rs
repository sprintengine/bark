//! The host that an app runs in its own process (PROTOCOL.md, "App
//! servers"). It serves the same routes with the same runtime as the
//! standalone `transcription-host`, with one worker, on `127.0.0.1`, and the
//! app becomes a client of it like of any other host.
//!
//! - It uses the app's model directory and model service, so a speech model
//!   that the app downloads is served without a restart, and the app's
//!   llama.cpp runtime manager, so that the app's format classifier and the
//!   host's polish model share one runtime.
//! - Its config file is the app's own, in the app's data directory.
//! - Sharing on (the default): it listens on `127.0.0.1:48173`, or on a free
//!   loopback port when another host has that one, with a token that the
//!   config file keeps and the pairing password that the person may set.
//! - Sharing off: it listens on a free loopback port, pairing is off, and
//!   its token is made anew at each start and kept in memory.
//!
//! Changing sharing replaces the listener and the token without touching the
//! worker, so the speech model stays loaded. The speech model is loaded only
//! by the host's worker.
//!
//! With sharing on, the app may also open the host to the person's other
//! devices on this computer's Tailscale address (`share_on`). That second
//! listener uses the same port and the same token or pairing password, and it
//! closes when sharing is turned off.

use super::config::{parse_polish_model_change, PersistedHostConfig};
use super::pairing::generate_token;
use super::*;
use crate::local_models::LocalModels;
use std::net::IpAddr;
use std::thread::JoinHandle;

pub use super::polish::PolishOverrides;

/// Where a sharing host listens when the port is free.
pub const SHARED_ADDR: &str = "127.0.0.1:48173";
const ANY_LOOPBACK_PORT: &str = "127.0.0.1:0";

/// What an app gives the host that it embeds.
pub struct EmbeddedOptions {
    /// The app's model service, whose model directory the worker serves
    /// from.
    pub models: ModelService,
    /// The app's llama.cpp runtime manager, shared with the polish model.
    pub local_models: Arc<LocalModels>,
    /// The host's config file in the app's data directory, never the
    /// standalone host's file.
    pub config_path: PathBuf,
    /// Whether other apps on this computer may use the host.
    pub sharing: bool,
}

/// A host running in this process. Dropping it shuts it down.
pub struct EmbeddedHost {
    runtime: Arc<HostRuntime>,
    listener: Mutex<Option<Listener>>,
    /// The second listener, on the address that other devices use.
    device: Mutex<Option<Listener>>,
}

struct Listener {
    server: Arc<Server>,
    accept: Option<JoinHandle<()>>,
    addr: SocketAddr,
    sharing: bool,
}

impl Listener {
    /// Stops accepting and closes the socket. Requests already being
    /// handled finish on their own threads.
    fn stop(mut self) {
        self.server.unblock();
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }
}

/// Starts the host: loads its config file, starts its worker (which loads
/// the speech model in the background) and its polish model, and listens as
/// `options.sharing` says.
pub fn start(options: EmbeddedOptions) -> Result<EmbeddedHost, String> {
    let persisted = load_persisted_config(&options.config_path)?;
    let mut config = HostRuntimeConfig::embedded();
    if let Some(persisted) = persisted.clone() {
        overlay_persisted_config(&mut config, persisted);
    }
    let saved = persisted.unwrap_or_else(|| PersistedHostConfig::seeded(config.clone()));
    // An unknown polish model in the app's own file is dropped, not fatal:
    // the app has to start.
    let polish_model =
        parse_polish_model_change(saved.polish_model.as_deref()).unwrap_or_else(|err| {
            eprintln!(
                "Ignoring polishModel in {}: {err}",
                options.config_path.display()
            );
            None
        });
    let metrics = Arc::new(Mutex::new(HostMetrics::new(&config)));
    let runtime = Arc::new(HostRuntime::start(
        options.models,
        config,
        metrics,
        options.config_path,
        PolishSetup {
            models: options.local_models,
            links: Default::default(),
            from_env: false,
            model: polish_model,
        },
    )?);
    let live = &runtime.live;
    live.set_name(
        resolve_host_name(None, saved.name.as_deref()),
        saved.name.clone(),
    );
    live.set_saved_model_links(saved.model_links.clone());
    live.set_saved_polish_model(polish_model.map(str::to_string));
    live.set_voice_activity_detection(saved.voice_activity_detection);
    super::cleanup_tagger::load_in_background(
        Arc::clone(live),
        super::cleanup_tagger::source(
            crate::app_dirs::env_var(super::cleanup_tagger::CLEANUP_TAGGER_ENV).as_deref(),
            saved.cleanup_tagger.as_deref(),
            &runtime.config_path,
        ),
    );
    live.set_saved_cleanup_tagger(saved.cleanup_tagger.clone());
    let (auth, _) = HostAuth::resolve(
        None,
        saved.token.clone(),
        None,
        saved.pairing_password.clone(),
    )?;
    live.set_auth(auth);

    let host = EmbeddedHost {
        runtime,
        listener: Mutex::new(None),
        device: Mutex::new(None),
    };
    host.set_sharing(options.sharing)?;
    host.runtime.polish.prepare_current();
    Ok(host)
}

/// This computer's Tailscale address: the first IPv4 address in
/// 100.64.0.0/10 on an interface, or none when Tailscale isn't connected.
pub fn tailnet_address() -> Option<IpAddr> {
    if_addrs::get_if_addrs()
        .ok()?
        .into_iter()
        .filter(|interface| !interface.is_loopback())
        .find_map(|interface| match interface.ip() {
            IpAddr::V4(ip) if crate::host_client::is_tailscale_cgnat(ip) => Some(IpAddr::V4(ip)),
            _ => None,
        })
}

/// Starts serving `server` on its own accept thread.
fn spawn_listener(
    runtime: &Arc<HostRuntime>,
    server: Server,
    sharing: bool,
) -> Result<Listener, String> {
    let addr = server
        .server_addr()
        .to_ip()
        .ok_or("The app's transcription host has no IP address")?;
    let server = Arc::new(server);
    let accept = {
        let server = Arc::clone(&server);
        let runtime = Arc::clone(runtime);
        let bind_addr = addr.to_string();
        thread::Builder::new()
            .name("transcription-host-embedded".to_string())
            .spawn(move || serve(&server, &runtime, &runtime.metrics, None, &bind_addr))
            .map_err(|err| format!("Failed to start the app's transcription host: {err}"))?
    };
    Ok(Listener {
        server,
        accept: Some(accept),
        addr,
        sharing,
    })
}

/// The auth for a sharing mode, from the current one, and whether the
/// config file has to be written because a token was made for it.
fn auth_for(sharing: bool, current: &HostAuth) -> Result<(HostAuth, bool), String> {
    if !sharing {
        return Ok((
            HostAuth {
                token: Some(generate_token()?),
                saved_token: current.saved_token.clone(),
                pairing_password: None,
                saved_pairing_password: current.saved_pairing_password.clone(),
                pairing_password_from_env: false,
            },
            false,
        ));
    }
    let (token, generated) = match &current.saved_token {
        Some(token) => (token.clone(), false),
        None => (generate_token()?, true),
    };
    Ok((
        HostAuth {
            token: Some(token.clone()),
            saved_token: Some(token),
            pairing_password: current.saved_pairing_password.clone(),
            saved_pairing_password: current.saved_pairing_password.clone(),
            pairing_password_from_env: false,
        },
        generated,
    ))
}

impl EmbeddedHost {
    /// `http://127.0.0.1:<port>`, where the host listens now.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr())
    }

    pub fn addr(&self) -> SocketAddr {
        lock_unpoisoned(&self.listener)
            .as_ref()
            .map(|listener| listener.addr)
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)))
    }

    /// The token that every request needs.
    pub fn token(&self) -> String {
        self.runtime.live.token().unwrap_or_default()
    }

    pub fn sharing(&self) -> bool {
        self.runtime.live.sharing()
    }

    /// Turns sharing on or off: a new listener and a new token (with sharing
    /// on, the saved one), and the old listener closed. The worker and its
    /// speech model are not touched. Requests with the old token are refused
    /// from now on, so the app reads `base_url` and `token` again.
    pub fn set_sharing(&self, on: bool) -> Result<(), String> {
        let mut listener = lock_unpoisoned(&self.listener);
        if listener
            .as_ref()
            .is_some_and(|listener| listener.sharing == on)
        {
            return Ok(());
        }
        let (auth, generated) = auth_for(on, &self.runtime.live.auth())?;
        let server = if on {
            listen(SHARED_ADDR).or_else(|_| listen(ANY_LOOPBACK_PORT))
        } else {
            listen(ANY_LOOPBACK_PORT)
        }
        .map_err(|err| format!("Failed to start the app's transcription host: {err}"))?;
        self.runtime.live.set_sharing(on);
        self.runtime.live.set_auth(auth);
        if generated {
            persist_live_config(&self.runtime.config_path, &self.runtime.live)
                .map_err(|err| format!("Failed to save the host token: {err}"))?;
        }
        let previous = listener.replace(spawn_listener(&self.runtime, server, on)?);
        if let Some(previous) = previous {
            previous.stop();
        }
        // The devices' listener follows the main one: closed with sharing
        // off, and gone from the old port with sharing on. The app opens it
        // again with `share_on`.
        if let Some(device) = lock_unpoisoned(&self.device).take() {
            device.stop();
        }
        Ok(())
    }

    /// Opens the host to other devices on `address` (this computer's
    /// Tailscale address), at the port and with the credentials that it has
    /// now, or closes that listener with none. It needs sharing on, because
    /// other devices use the saved token or the pairing password. Opening it
    /// on the address that it already has does nothing. On failure no
    /// devices' listener is left.
    pub fn share_on(&self, address: Option<IpAddr>) -> Result<(), String> {
        let main = lock_unpoisoned(&self.listener);
        let mut device = lock_unpoisoned(&self.device);
        let Some(address) = address else {
            if let Some(device) = device.take() {
                device.stop();
            }
            return Ok(());
        };
        let main = main
            .as_ref()
            .ok_or("The app's transcription host has stopped")?;
        if !main.sharing {
            return Err("Turn on sharing with other apps first.".to_string());
        }
        let wanted = SocketAddr::new(address, main.addr.port());
        if device.as_ref().is_some_and(|device| device.addr == wanted) {
            return Ok(());
        }
        if let Some(previous) = device.take() {
            previous.stop();
        }
        let server = listen(&wanted.to_string())
            .map_err(|err| format!("Couldn't listen on {wanted} for your other devices: {err}"))?;
        *device = Some(spawn_listener(&self.runtime, server, true)?);
        Ok(())
    }

    /// Where other devices reach the host (`http://100.101.102.103:48173`),
    /// while it listens for them.
    pub fn device_url(&self) -> Option<String> {
        lock_unpoisoned(&self.device)
            .as_ref()
            .map(|device| format!("http://{}", device.addr))
    }

    /// The polish options that the protocol does not carry, because they
    /// name files on this computer. A model file starts loading at once.
    pub fn set_polish_overrides(&self, overrides: PolishOverrides) {
        self.runtime.polish.set_overrides(overrides);
    }

    /// Stops listening and stops the polish runtime. The worker ends, and
    /// frees the speech model, once the requests still running finish.
    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for EmbeddedHost {
    fn drop(&mut self) {
        if let Some(device) = lock_unpoisoned(&self.device).take() {
            device.stop();
        }
        if let Some(listener) = lock_unpoisoned(&self.listener).take() {
            listener.stop();
        }
        self.runtime.polish.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_support::exchange;

    fn start_in(dir: &std::path::Path, sharing: bool) -> EmbeddedHost {
        start(EmbeddedOptions {
            models: ModelService::default(),
            local_models: Arc::new(LocalModels::new(dir.join("polish"))),
            config_path: dir.join("host-config.json"),
            sharing,
        })
        .expect("the embedded host starts")
    }

    fn get(host: &EmbeddedHost, path: &str, token: &str) -> (u16, String) {
        exchange(
            host.addr(),
            &format!(
                "GET {path} HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            ),
        )
    }

    #[test]
    fn sharing_off_listens_on_a_free_port_with_a_token_kept_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_in(dir.path(), false);
        assert!(host.addr().ip().is_loopback());
        assert_ne!(host.addr().port(), 0);
        assert!(host.base_url().starts_with("http://127.0.0.1:"));
        let token = host.token();
        assert_eq!(token.len(), 43);
        assert_eq!(get(&host, "/v1/health", &token).0, 200);
        assert_eq!(get(&host, "/v1/health", "wrong").0, 401);
        let (status, hello) = get(&host, "/v1/hello", "");
        assert_eq!(status, 200);
        assert!(hello.contains(r#""auth":"token""#), "{hello}");
        assert!(hello.contains(r#""protocol":2"#), "{hello}");
        // The token is not written anywhere.
        let saved =
            std::fs::read_to_string(dir.path().join("host-config.json")).unwrap_or_default();
        assert!(!saved.contains(&token));
        // A host updated with its app has no self-updater.
        assert_eq!(get(&host, "/v1/update", &token).0, 404);
        // Each start makes a new token.
        drop(host);
        let again = start_in(dir.path(), false);
        assert_ne!(again.token(), token);
    }

    #[test]
    fn sharing_on_keeps_its_token_and_switching_replaces_the_listener() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_in(dir.path(), true);
        let shared = host.token();
        let shared_addr = host.addr();
        assert_eq!(get(&host, "/v1/stats", &shared).0, 200);
        let saved = load_persisted_config(&dir.path().join("host-config.json"))
            .unwrap()
            .expect("the token is saved");
        assert_eq!(saved.token.as_deref(), Some(shared.as_str()));

        host.set_sharing(false).unwrap();
        assert!(!host.sharing());
        let private = host.token();
        assert_ne!(private, shared);
        assert_ne!(host.addr(), shared_addr);
        assert_eq!(get(&host, "/v1/stats", &private).0, 200);
        assert_eq!(get(&host, "/v1/stats", &shared).0, 401);
        // Pairing is off while sharing is off.
        let body = r#"{"pairingPassword":"123456"}"#;
        let (status, _) = exchange(
            host.addr(),
            &format!(
                "POST /v1/config HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {private}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert_eq!(status, 409);

        // Back on, the saved token is the token again.
        host.set_sharing(true).unwrap();
        assert_eq!(host.token(), shared);
        assert_eq!(get(&host, "/v1/health", &shared).0, 200);
        // Setting the same mode again changes nothing.
        let addr = host.addr();
        host.set_sharing(true).unwrap();
        assert_eq!(host.addr(), addr);
        host.shutdown();
    }

    fn get_at(addr: SocketAddr, path: &str, token: &str) -> (u16, String) {
        exchange(
            addr,
            &format!(
                "GET {path} HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            ),
        )
    }

    fn device_addr(host: &EmbeddedHost) -> SocketAddr {
        host.device_url()
            .expect("the devices' listener is open")
            .trim_start_matches("http://")
            .parse()
            .unwrap()
    }

    /// Whether nothing listens at `addr` within a couple of seconds. A
    /// stopped tiny_http server wakes its own accept thread and lets it go
    /// without waiting for it, so its socket closes a moment after `stop`
    /// returns.
    fn closes(addr: SocketAddr) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if std::net::TcpStream::connect(addr).is_err() {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// The devices' listener, tested on `::1` because a test machine has no
    /// Tailscale address.
    #[test]
    fn sharing_with_devices_adds_a_listener_with_the_same_token_that_closes_with_sharing() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_in(dir.path(), true);
        let token = host.token();
        let ipv6_loopback: IpAddr = "::1".parse().unwrap();
        host.share_on(Some(ipv6_loopback)).unwrap();
        let device = device_addr(&host);
        assert_eq!(device.port(), host.addr().port());
        assert_eq!(
            host.device_url().unwrap(),
            format!("http://[::1]:{}", device.port())
        );
        assert_eq!(get_at(device, "/v1/health", &token).0, 200);
        assert_eq!(get_at(device, "/v1/health", "wrong").0, 401);
        assert_eq!(get_at(device, "/v1/hello", "").0, 200);
        // The same address again keeps the listener.
        host.share_on(Some(ipv6_loopback)).unwrap();
        assert_eq!(device_addr(&host), device);

        // Sharing off closes it, and it can't open without sharing.
        host.set_sharing(false).unwrap();
        assert!(host.device_url().is_none());
        assert!(closes(device));
        assert!(host.share_on(Some(ipv6_loopback)).is_err());

        // Back on, it opens again at the main port, and none closes it.
        host.set_sharing(true).unwrap();
        host.share_on(Some(ipv6_loopback)).unwrap();
        let again = device_addr(&host);
        assert_eq!(again.port(), host.addr().port());
        assert_eq!(get_at(again, "/v1/health", &host.token()).0, 200);
        host.share_on(None).unwrap();
        assert!(host.device_url().is_none());
        assert!(closes(again));
        host.shutdown();
    }

    #[test]
    fn a_taken_port_on_the_devices_address_fails_and_leaves_no_listener() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_in(dir.path(), true);
        let other = std::net::TcpListener::bind(("::1", host.addr().port())).unwrap();
        let err = host.share_on(Some("::1".parse().unwrap())).unwrap_err();
        assert!(err.contains("other devices"), "{err}");
        assert!(host.device_url().is_none());
        drop(other);
        host.shutdown();
    }

    #[test]
    fn polish_overrides_reach_every_pass() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_in(dir.path(), false);
        assert!(!host.runtime.polish.available());
        // Without a model file nothing starts loading, and the prompt and
        // adapters wait for the next pass.
        host.set_polish_overrides(PolishOverrides {
            local_model_path: String::new(),
            local_model_prompt: crate::settings::LocalPolishPrompt::Instructed,
            local_adapters: vec!["/Users/dev/adapters/tone".to_string()],
        });
        let settings = host.runtime.polish.pass_settings();
        assert_eq!(
            settings.polish_local_model_prompt,
            crate::settings::LocalPolishPrompt::Instructed
        );
        assert_eq!(
            settings.polish_local_adapters,
            vec!["/Users/dev/adapters/tone"]
        );
        assert!(!host.runtime.polish.available());
        host.shutdown();
    }
}
