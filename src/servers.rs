//! Model servers the user already runs on this computer (TabbyAPI, Ollama, LM Studio). Twyn
//! can use their models directly: no second download, no second copy in memory, and formats
//! Twyn's own engine can't run (like EXL3 on TabbyAPI) at their full speed.
use crate::models::CatalogModel;
use reqwest::Client;
use serde_json::Value;
use std::{sync::Mutex, time::Duration};

/// A model served by another app on this computer.
#[derive(Debug, Clone)]
pub struct Found {
    /// Twyn's id for it, like "tabbyapi:qwen4-35b-a3b-exl3".
    pub id: String,
    /// The name the server knows it by.
    pub api_model: String,
    pub url: String,
    /// The app serving it, like "TabbyAPI".
    pub app: &'static str,
    /// Size on disk when the server reports it.
    pub bytes: u64,
    /// Only loopback qualifies, even for an address assigned to this machine.
    pub local: bool,
    /// How many tokens it holds at once, when the server says; a safe default otherwise.
    pub context: u32,
    /// Loaded in memory right now: the one the user chose to keep running.
    pub loaded: bool,
    /// Loaded entirely on the graphics card, so it answers at full speed.
    pub on_gpu: bool,
}

// Only bare HTTP(S) origins. Use the HTTP client's parser for classification and display.
fn origin(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| url.origin().ascii_serialization())
}

fn is_local(raw: &str) -> bool {
    origin(raw)
        .and_then(|s| reqwest::Url::parse(&s).ok())
        .is_some_and(|url| {
            let host = url.host_str().unwrap_or_default();
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

pub const DISCLOSURE: &str = "Allow discovery and model requests to this network address until Twyn closes? It may receive chat history, summaries, your Me profile and saved facts, personality, system details, tool definitions, arguments and results (including file contents), and routine reports and measurements, even in the background. HTTP is unencrypted. The server may store or forward data.";

// Discovery history is never authorization. Only explicit choices in this process count.
static NETWORK: Mutex<Vec<String>> = Mutex::new(Vec::new());
static APPROVED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn pending() -> Vec<String> {
    if crate::lockdown::enabled() {
        return vec![];
    }
    let addresses = NETWORK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    addresses.into_iter().filter(|s| !allowed(s)).collect()
}

pub fn approve(url: &str) -> anyhow::Result<()> {
    crate::lockdown::require_online()?;
    let addresses = NETWORK.lock().unwrap_or_else(|e| e.into_inner());
    anyhow::ensure!(
        addresses.iter().any(|s| s == url),
        "Review this address again in Models."
    );
    let mut approved = APPROVED.lock().unwrap_or_else(|e| e.into_inner());
    if !approved.iter().any(|s| s == url) {
        approved.push(url.into());
    }
    Ok(())
}

pub(crate) fn forget() {
    NETWORK.lock().unwrap_or_else(|e| e.into_inner()).clear();
    APPROVED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    FOUND.lock().unwrap_or_else(|e| e.into_inner()).clear();
    remember(vec![]);
}

pub(crate) fn allowed(url: &str) -> bool {
    is_local(url)
        || (!crate::lockdown::enabled() && APPROVED.lock().is_ok_and(|a| approved_origin(url, &a)))
}

/// Only for model requests made with the proxy-free, no-redirect client.
pub(crate) async fn model_io<F: Future>(url: &str, work: F) -> anyhow::Result<F::Output> {
    if is_local(url) {
        Ok(work.await)
    } else {
        require_allowed(url)?;
        crate::lockdown::online(work).await
    }
}

pub(crate) fn local_model_name(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    !name.is_empty() && !name.contains("cloud") && !name.contains("://")
}

fn remote_model(m: &Value) -> bool {
    [
        "remote_host",
        "remote_model",
        "remote",
        "cloud",
        "is_remote",
        "is_cloud",
    ]
    .iter()
    .any(|key| {
        let value = &m[key];
        !value.is_null() && value != false && value != ""
    }) || ["type", "source", "provider", "owned_by"]
        .iter()
        .any(|key| {
            m[key].as_str().is_some_and(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "cloud" | "remote" | "ollama.com" | "ollama-cloud"
                )
            })
        })
}

#[derive(Debug)]
pub struct LocalModelUnavailable;

impl std::fmt::Display for LocalModelUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lockdown couldn't verify this model is running locally. Load a local model to continue.")
    }
}

impl std::error::Error for LocalModelUnavailable {}

/// Recheck the selected model before sharing chat content. A local port alone
/// isn't evidence of a loaded model, and a server can change after discovery.
pub(crate) async fn verify_offline(url: &str, name: &str) -> anyhow::Result<()> {
    let found = found()
        .into_iter()
        .find(|f| f.url == url && f.api_model == name && f.local && f.loaded);
    if let Some(f) = found
        && confirm_local(url, &f.id, f.app).await.is_some()
    {
        return Ok(());
    }
    Err(LocalModelUnavailable.into())
}

fn approved_origin(url: &str, approvals: &[String]) -> bool {
    origin(url).as_deref() == Some(url) && approvals.iter().any(|s| s == url)
}

#[test]
fn approval_is_bound_to_exact_origin() {
    let approved = ["https://example.org:5000".to_owned()];
    assert!(approved_origin("https://example.org:5000", &approved));
    assert!(!approved_origin("https://example.org:5000", &[]));
    for other in [
        "http://example.org:5000",
        "https://example.org:5001",
        "https://example.org.evil:5000",
        "https://example.org:5000/v1",
    ] {
        assert!(!approved_origin(other, &approved));
    }
}

pub(crate) fn require_allowed(url: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        allowed(url),
        "Review the network server in Models before using it."
    );
    Ok(())
}

/// The terminal's TabbyAPI status request follows the same rules as discovery.
pub async fn parameters(url: &str, id: &str) -> Option<Value> {
    require_allowed(url).ok()?;
    let v: Value = crate::local::direct_client()
        .ok()?
        .get(format!("{url}/v1/model"))
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    (v["id"] == id).then(|| v["parameters"].clone())
}

#[test]
fn local_addresses() {
    assert!(is_local("http://127.0.0.1:5000"));
    assert!(is_local("http://localhost:11434"));
    assert!(is_local("http://[::1]:5000"));
    assert!(!is_local("http://0.0.0.0:5000"));
    assert!(!is_local("http://100.64.0.1:5000"));
    assert!(!allowed("http://localhost@example.org:5000"));
    assert!(!allowed("http://localhost.example.org"));
    assert!(!allowed("http://127.0.0.1/path"));
    assert!(!allowed("file://localhost"));
    assert!(!allowed("https://203.0.113.9:5000"));
    assert!(!is_local("http://203.0.113.9:5000"));
}

static FOUND: Mutex<Vec<Found>> = Mutex::new(Vec::new());

/// Addresses where the user's models were reached before (saved by the apps), checked
/// first. A server behind a waker (a proxy that starts the model on demand) is only
/// reachable this way once its own settings point somewhere private.
static KNOWN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Tell detection which (address, app) pairs worked before.
pub fn remember(known: Vec<(String, String)>) {
    *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = known;
}

/// Remembered addresses for one app.
pub fn known_for(app: &str) -> Vec<String> {
    KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, a)| a == app)
        .filter_map(|(url, _)| origin(url))
        .filter(|url| allowed(url))
        .collect()
}

pub fn saved_for_review(app: &str) -> Option<String> {
    if crate::lockdown::enabled() {
        return None;
    }
    KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, a)| a == app)
        .filter_map(|(url, _)| origin(url))
        .find(|s| !allowed(s))
}

// A server saved under a LAN or shared address may also listen on loopback.
// Preserve the port, never the network host. Don't reinterpret HTTPS, public
// servers, hostnames or privileged ports as local plaintext services.
fn local_alternative(saved: &str) -> Option<String> {
    let url = reqwest::Url::parse(&origin(saved)?).ok()?;
    let port = url.port()?;
    if url.scheme() != "http" || port < 1024 {
        return None;
    }
    let host = url.host_str()?.trim_matches(['[', ']']);
    let local = match host.parse::<std::net::IpAddr>().ok()? {
        std::net::IpAddr::V4(ip)
            if ip.is_private()
                || ip.is_unspecified()
                || matches!(ip.octets(), [100, 64..=127, _, _]) =>
        {
            "127.0.0.1"
        }
        std::net::IpAddr::V6(ip) if ip.is_unique_local() || ip.is_unspecified() => "[::1]",
        _ => return None,
    };
    Some(format!("http://{local}:{port}"))
}

/// Only try the saved app's port for the selected model. Require both the model
/// list and the app-specific status endpoint to identify it before using it.
pub(crate) async fn reconnect_local(id: &str) -> Option<Found> {
    if std::env::var_os("TWYN_OLLAMA_ONLY").is_some() {
        return None;
    }
    let app = app_of(id)?;
    let saved = saved_for_review(app).and_then(|s| local_alternative(&s));
    let mut candidates = saved.into_iter().collect::<Vec<_>>();
    // TabbyAPI installations with a wake proxy on 5000 often use 5001
    // for the actual model. Only check it for a selected TabbyAPI model.
    if app == "TabbyAPI" && !candidates.iter().any(|s| s == "http://127.0.0.1:5001") {
        candidates.push("http://127.0.0.1:5001".into());
    }
    for url in candidates {
        if let Some(found) = confirm_local(&url, id, app).await {
            return cache_local(found);
        }
    }
    None
}

fn cache_local(found: Found) -> Option<Found> {
    if !found.local || !found.loaded {
        return None;
    }
    let mut models = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    models.retain(|f| f.id != found.id);
    models.push(found.clone());
    Some(found)
}

/// Explicit, user-entered port. Never accept a hostname, URL, or redirect.
pub async fn check_local_port(id: &str, port: u16) -> anyhow::Result<Found> {
    anyhow::ensure!(
        port >= 1024 && std::env::var_os("TWYN_OLLAMA_ONLY").is_none(),
        "Choose a local model port from 1024 to 65535."
    );
    let app = app_of(id).ok_or_else(|| anyhow::anyhow!("Select a server model first."))?;
    let url = format!("http://127.0.0.1:{port}");
    confirm_local(&url, id, app).await.and_then(cache_local)
        .ok_or_else(|| anyhow::anyhow!("Couldn't verify the selected model on port {port}. Check that {app} is running with that model loaded."))
}

#[derive(Debug)]
pub struct ReviewServer(pub &'static str, pub String);

impl std::fmt::Display for ReviewServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "I couldn’t find the selected model locally. If {} is your {} server, review it in Models to allow it for this session. Otherwise start the local server and try again.",
            self.1, self.0
        )
    }
}

impl std::error::Error for ReviewServer {}

async fn confirm_local(url: &str, id: &str, app: &'static str) -> Option<Found> {
    if !is_local(url) || app_of(id) != Some(app) {
        return None;
    }
    let name = id.split_once(':')?.1;
    let http = crate::local::direct_client().ok()?;
    model_io(url, async {
        let v: Value = http
            .get(format!("{url}/v1/models"))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        let model = v["data"].as_array()?.iter().find(|m| m["id"] == name)?;
        let loaded = running(&http, url, app).await;
        let found = listed_model(url, app, model, &loaded)?;
        (found.loaded && found.id == id).then_some(found)
    })
    .await
    .ok()
    .flatten()
}

#[test]
fn local_recovery_preserves_only_private_http_ports() {
    for host in ["192.168.1.4", "10.1.2.3", "100.88.1.2", "0.0.0.0"] {
        assert_eq!(
            local_alternative(&format!("http://{host}:5001")).as_deref(),
            Some("http://127.0.0.1:5001")
        );
    }
    assert_eq!(
        local_alternative("http://[fd00::1]:8123").as_deref(),
        Some("http://[::1]:8123")
    );
    for address in [
        "https://10.0.0.1:5001",
        "http://example.org:5001",
        "http://203.0.113.42:5001",
        "http://10.0.0.1:22",
        "http://10.0.0.1:5001/path",
        "http://user@10.0.0.1:5001",
    ] {
        assert!(local_alternative(address).is_none(), "{address}");
    }
}

#[tokio::test]
async fn local_recovery_requires_matching_model_and_provider_status() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![];
            while !request.ends_with(b"\r\n\r\n") {
                assert_ne!(stream.read_buf(&mut request).await.unwrap(), 0);
            }
            let body = match String::from_utf8(request)
                .unwrap()
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .as_slice()
            {
                ["GET", "/v1/models"] => {
                    r#"{"data":[{"id":"custom","context_length":16384},{"id":"other"},{"id":"hosted"},{"id":"alias","cloud":true}]}"#
                }
                ["GET", "/v1/model"] => r#"{"id":"custom"}"#,
                ["GET", "/api/ps"] => {
                    r#"{"models":[{"name":"custom"},{"name":"hosted","remote_host":"https://example.invalid"},{"name":"alias"}]}"#
                }
                ["GET", "/api/v0/models"] => r#"{"data":[{"id":"custom","state":"loaded"}]}"#,
                _ => panic!("Unexpected recovery request"),
            };
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    for prefix in ["tabbyapi", "ollama", "lmstudio"] {
        let id = format!("{prefix}:custom");
        let app = app_of(&id).unwrap();
        let found = confirm_local(&url, &id, app).await.unwrap();
        assert!(found.local && found.loaded);
        assert_eq!(found.context, 16384);
        assert!(
            confirm_local(&url, &format!("{prefix}:other"), app)
                .await
                .is_none()
        );
        assert!(
            confirm_local(&url, &format!("{prefix}:absent"), app)
                .await
                .is_none()
        );
    }
    for id in ["ollama:hosted", "ollama:alias"] {
        assert!(confirm_local(&url, id, "Ollama").await.is_none());
    }
    server.abort();
}

/// The app behind a served model's id ("tabbyapi:…" → TabbyAPI), if it is one.
pub fn app_of(id: &str) -> Option<&'static str> {
    let prefix = id.split_once(':')?.0;
    ["TabbyAPI", "Ollama", "LM Studio"]
        .into_iter()
        .find(|app| app.to_lowercase().replace(' ', "") == prefix)
}

/// A served model that isn't answering right now.
#[derive(Debug)]
pub struct Asleep(pub &'static str);

impl std::fmt::Display for Asleep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} isn't answering", self.0)
    }
}

impl std::error::Error for Asleep {}

/// Whether the model server at `url` answers right now (a waker holding the request while
/// it starts the model doesn't count). Quick: gives up within a second.
pub async fn answers(_http: &Client, url: &str) -> bool {
    if !allowed(url) {
        return false;
    }
    let Ok(http) = crate::local::direct_client() else {
        return false;
    };
    model_io(
        url,
        http.get(format!("{url}/v1/models"))
            .timeout(Duration::from_millis(1000))
            .send(),
    )
    .await
    .is_ok_and(|reply| reply.is_ok_and(|r| r.status().is_success()))
}

/// Whether something accepts connections at `url` right now (a server, or a waker that
/// will start one). Quick: gives up within 1.5 s.
pub async fn knock(url: &str) -> bool {
    if !allowed(url) {
        return false;
    }
    let Some(addr) = url.split("://").nth(1).map(|a| a.trim_end_matches('/')) else {
        return false;
    };
    let addr = addr
        .strip_prefix("localhost:")
        .map_or_else(|| addr.to_owned(), |port| format!("127.0.0.1:{port}"));
    matches!(
        model_io(
            url,
            tokio::time::timeout(
                Duration::from_millis(1500),
                tokio::net::TcpStream::connect(addr)
            )
        )
        .await,
        Ok(Ok(Ok(_)))
    )
}

pub fn found() -> Vec<Found> {
    let mut models = FOUND.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if crate::lockdown::enabled() {
        models.retain(|f| f.local && f.loaded && local_model_name(&f.api_model));
    }
    models
}

pub fn get(id: &str) -> Option<Found> {
    found().into_iter().find(|f| f.id == id)
}

/// Where to look: the usual local addresses, plus TabbyAPI's own config if it has one.
fn candidates() -> Vec<(String, &'static str)> {
    // Allow scripts to restrict discovery to a single loopback Ollama server.
    if std::env::var_os("TWYN_OLLAMA_ONLY").is_some() {
        return std::env::var("OLLAMA_HOST")
            .ok()
            .and_then(|host| origin(&format!("http://{host}")))
            .filter(|url| is_local(url))
            .map(|url| (url, "Ollama"))
            .into_iter()
            .collect();
    }
    // Addresses that worked before come first, so a model keeps the address it was set up with.
    let mut out: Vec<(String, &'static str)> = KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter_map(|(url, app)| {
            Some((
                url.clone(),
                app_of(&format!("{}:", app.to_lowercase().replace(' ', "")))?,
            ))
        })
        .collect();
    out.extend([
        ("http://127.0.0.1:5000".to_string(), "TabbyAPI"),
        ("http://127.0.0.1:11434".to_string(), "Ollama"),
        ("http://127.0.0.1:1234".to_string(), "LM Studio"),
    ]);
    // The same apps on this computer's other addresses (a server or a waker in front of one
    // may listen only on, say, a Tailscale address).
    for ip in (!crate::lockdown::enabled())
        .then(if_addrs::get_if_addrs)
        .and_then(Result::ok)
        .unwrap_or_default()
    {
        if ip.is_loopback() || !ip.ip().is_ipv4() {
            continue;
        }
        let ip = ip.ip();
        out.extend([
            (format!("http://{ip}:5000"), "TabbyAPI"),
            (format!("http://{ip}:11434"), "Ollama"),
            (format!("http://{ip}:1234"), "LM Studio"),
        ]);
    }
    if let Ok(host) = std::env::var("OLLAMA_HOST") {
        let url = if host.contains("://") {
            host
        } else {
            format!("http://{host}")
        };
        out.push((url, "Ollama"));
    }
    // TabbyAPI may listen on another address (for example a Tailscale IP).
    let config = dirs::home_dir()
        .unwrap_or_default()
        .join("tabbyAPI/config.yml");
    if let Ok(text) = std::fs::read_to_string(config) {
        let field = |name: &str| {
            text.lines()
                .find_map(|l| l.trim().strip_prefix(&format!("{name}:")))
                .map(|v| v.trim().trim_matches(['"', '\'']).to_string())
        };
        if let (Some(host), Some(port)) = (field("host"), field("port")) {
            let host = if host == "0.0.0.0" {
                "127.0.0.1".into()
            } else {
                host
            };
            out.push((format!("http://{host}:{port}"), "TabbyAPI"));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.into_iter()
        .filter_map(|(url, app)| Some((origin(&url)?, app)))
        .filter(|(url, _)| seen.insert(url.clone()))
        .collect()
}

/// Look for running servers and the chat models they offer. Quick: each check gives up
/// within a second. Only loopback and explicitly approved origins are probed.
pub async fn detect(_http: &Client) -> Vec<Found> {
    // All checks run at once; each gives up within a second.
    let Ok(http) = crate::local::direct_client() else {
        return vec![];
    };
    let all = candidates();
    *NETWORK.lock().unwrap_or_else(|e| e.into_inner()) = all
        .iter()
        .filter(|(url, _)| !is_local(url))
        .map(|(url, _)| url.clone())
        .collect();
    let checks: Vec<_> = all
        .into_iter()
        .filter(|(url, _)| allowed(url))
        .map(|(url, app)| {
            let http = http.clone();
            tokio::spawn(async move {
                model_io(&url.clone(), async move {
                    let reply = http
                        .get(format!("{url}/v1/models"))
                        .timeout(Duration::from_millis(900))
                        .send()
                        .await
                        .ok()?;
                    let v: Value = reply.error_for_status().ok()?.json().await.ok()?;
                    let running = running(&http, &url, app).await;
                    Some((url, app, v, running))
                })
                .await
            })
        })
        .collect();
    let mut replies = vec![];
    for c in checks {
        replies.push(c.await.ok().and_then(Result::ok).flatten());
    }
    let mut out = vec![];
    for (url, app, v, running) in replies.into_iter().flatten() {
        for m in v["data"].as_array().into_iter().flatten() {
            let Some(model) = listed_model(&url, app, m, &running) else {
                continue;
            };
            if !out.iter().any(|f: &Found| f.id == model.id) {
                out.push(model);
            }
        }
    }
    if crate::lockdown::enabled() {
        out.retain(|f| f.local && f.loaded);
    }
    *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = out.clone();
    out
}

fn listed_model(
    url: &str,
    app: &'static str,
    m: &Value,
    running: &[(String, bool)],
) -> Option<Found> {
    let name = m["id"].as_str()?;
    let low = name.to_lowercase();
    if !local_model_name(name) || remote_model(m) || low.contains("embed") || low.contains("rerank")
    {
        return None;
    }
    Some(Found {
        id: format!("{}:{name}", app.to_lowercase().replace(' ', "")),
        api_model: name.to_string(),
        url: url.to_string(),
        app,
        bytes: m["meta"]["size"].as_u64().unwrap_or(0),
        local: is_local(url),
        context: ["max_model_len", "context_length"]
            .iter()
            .find_map(|k| m[k].as_u64())
            .or(m["meta"]["n_ctx"].as_u64())
            .map_or(4_096, |c| c.min(u32::MAX as u64) as u32),
        loaded: running.iter().any(|(n, _)| n == name),
        on_gpu: running.iter().any(|(n, gpu)| n == name && *gpu),
    })
}

/// The model the user already runs that Twyn should suggest first: the biggest one, which
/// on a machine like this is usually the one they chose to keep loaded.
pub fn best() -> Option<Found> {
    found()
        .into_iter()
        .max_by_key(|f| (f.loaded && f.on_gpu, f.loaded, f.bytes))
}

/// The models a server has loaded right now, and whether each sits entirely on the graphics
/// card. Each app reports it its own way; an app that can't say reports nothing loaded.
async fn running(http: &Client, url: &str, app: &str) -> Vec<(String, bool)> {
    if !allowed(url) {
        return vec![];
    }
    let get = |path: &str| {
        http.get(format!("{url}{path}"))
            .timeout(Duration::from_millis(900))
            .send()
    };
    let json =
        |r: reqwest::Response| async move { r.error_for_status().ok()?.json::<Value>().await.ok() };
    let Ok(reply) = get(match app {
        "TabbyAPI" => "/v1/model",
        "Ollama" => "/api/ps",
        _ => "/api/v0/models",
    })
    .await
    else {
        return vec![];
    };
    let Some(v) = json(reply).await else {
        return vec![];
    };
    running_from(app, &v)
}

fn running_from(app: &str, v: &Value) -> Vec<(String, bool)> {
    let name = |m: &Value, k: &str| {
        m[k].as_str()
            .filter(|n| local_model_name(n) && !remote_model(m))
            .map(String::from)
    };
    match app {
        // TabbyAPI runs ExLlama models, which live on the graphics card.
        "TabbyAPI" => name(v, "id").map(|id| (id, true)).into_iter().collect(),
        "Ollama" => v["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let size = m["size"].as_u64().unwrap_or(0);
                let vram = m["size_vram"].as_u64().unwrap_or(0);
                Some((name(m, "name")?, size > 0 && vram * 10 >= size * 9))
            })
            .collect(),
        // LM Studio says what's loaded, not where.
        _ => v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["state"] == "loaded")
            .filter_map(|m| Some((name(m, "id")?, false)))
            .collect(),
    }
}

#[test]
fn reads_what_each_app_has_loaded() {
    use serde_json::json;
    assert_eq!(
        running_from("TabbyAPI", &json!({"id": "qwen4-35b-a3b-exl3"})),
        vec![("qwen4-35b-a3b-exl3".to_string(), true)]
    );
    // Mostly in system memory: loaded, but not at full speed.
    let ps = json!({"models": [
        {"name": "gemma:26b", "size": 24_000, "size_vram": 800},
        {"name": "qwen:4b", "size": 3_000, "size_vram": 3_000}
    ]});
    assert_eq!(
        running_from("Ollama", &ps),
        vec![
            ("gemma:26b".to_string(), false),
            ("qwen:4b".to_string(), true)
        ]
    );
    let lms = json!({"data": [{"id": "a", "state": "loaded"}, {"id": "b", "state": "not-loaded"}]});
    assert_eq!(
        running_from("LM Studio", &lms),
        vec![("a".to_string(), false)]
    );
}

/// How a found model is shown among Twyn's own choices.
pub fn as_choice(f: &Found) -> CatalogModel {
    CatalogModel {
        id: f.id.clone(),
        label: format!("{} · {}", f.api_model, f.app),
        title: "The Resident".into(),
        blurb: if f.local {
            format!(
                "{} via loopback ({}). This app receives chat, profile, tool and routine data and may forward it.",
                f.app, f.url
            )
        } else {
            format!(
                "{} via network ({}). Chat, profile, tool and routine data may be sent here.",
                f.app, f.url
            )
        },
        shape: "icosahedron".into(),
        color: "#9fe0ff".into(),
        bytes: f.bytes,
        sources: format!("Served by {}. Handiness: Twyn's own tool tests.", f.app),
        ..Default::default()
    }
}

#[test]
fn served_ids_name_their_app() {
    assert_eq!(app_of("tabbyapi:qwen4-35b"), Some("TabbyAPI"));
    assert_eq!(app_of("lmstudio:qwen3"), Some("LM Studio"));
    assert_eq!(app_of("qwen3.5-4b"), None);
    assert_eq!(app_of("someone:else"), None);
}
