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
    /// Whether the server is on this computer, rather than somewhere on the network.
    pub local: bool,
    /// How many tokens it holds at once, when the server says; a safe default otherwise.
    pub context: u32,
    /// Loaded in memory right now: the one the user chose to keep running.
    pub loaded: bool,
    /// Loaded entirely on the graphics card, so it answers at full speed.
    pub on_gpu: bool,
}

/// Whether a server address belongs to this computer: only one of its own addresses can be
/// claimed for a local socket. (A Tailscale address of this machine counts; another's doesn't.)
fn is_local(url: &str) -> bool {
    let host = url
        .split("://")
        .last()
        .unwrap_or(url)
        .rsplit_once(':')
        .map_or(url, |(h, _)| h)
        .trim_matches(['[', ']']);
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || std::net::UdpSocket::bind((ip, 0)).is_ok())
}

#[test]
fn local_addresses() {
    assert!(is_local("http://127.0.0.1:5000"));
    assert!(is_local("http://localhost:11434"));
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
        .map(|(url, _)| url.clone())
        .collect()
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
pub async fn answers(http: &Client, url: &str) -> bool {
    http.get(format!("{url}/v1/models"))
        .timeout(Duration::from_millis(1000))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

/// Whether something accepts connections at `url` right now (a server, or a waker that
/// will start one). Quick: gives up within 1.5 s.
pub async fn knock(url: &str) -> bool {
    let Some(addr) = url.split("://").nth(1).map(|a| a.trim_end_matches('/')) else {
        return false;
    };
    matches!(
        tokio::time::timeout(
            Duration::from_millis(1500),
            tokio::net::TcpStream::connect(addr)
        )
        .await,
        Ok(Ok(_))
    )
}

pub fn found() -> Vec<Found> {
    FOUND.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn get(id: &str) -> Option<Found> {
    found().into_iter().find(|f| f.id == id)
}

/// Where to look: the usual local addresses, plus TabbyAPI's own config if it has one.
fn candidates() -> Vec<(String, &'static str)> {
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
    for ip in if_addrs::get_if_addrs().unwrap_or_default() {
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
        let host = host.trim_start_matches("http://").trim_end_matches('/');
        out.push((format!("http://{host}"), "Ollama"));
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
    out.retain(|(url, _)| seen.insert(url.clone()));
    out
}

/// Look for running servers and the chat models they offer. Quick: each check gives up
/// within a second. Models that run in someone else's cloud are skipped, since Twyn keeps
/// conversations on this computer.
pub async fn detect(http: &Client) -> Vec<Found> {
    // All checks run at once; each gives up within a second.
    let checks: Vec<_> = candidates()
        .into_iter()
        .map(|(url, app)| {
            let http = http.clone();
            tokio::spawn(async move {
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
        })
        .collect();
    let mut replies = vec![];
    for c in checks {
        replies.push(c.await.ok().flatten());
    }
    let mut out = vec![];
    for (url, app, v, running) in replies.into_iter().flatten() {
        for m in v["data"].as_array().into_iter().flatten() {
            let Some(name) = m["id"].as_str() else {
                continue;
            };
            let low = name.to_lowercase();
            if low.contains("embed") || low.contains("cloud") || low.contains("rerank") {
                continue;
            }
            let id = format!("{}:{name}", app.to_lowercase().replace(' ', ""));
            if out.iter().any(|f: &Found| f.id == id) {
                continue;
            }
            out.push(Found {
                id,
                api_model: name.to_string(),
                url: url.clone(),
                app,
                bytes: m["meta"]["size"].as_u64().unwrap_or(0),
                local: is_local(&url),
                context: ["max_model_len", "context_length"]
                    .iter()
                    .find_map(|k| m[k].as_u64())
                    .or(m["meta"]["n_ctx"].as_u64())
                    .map_or(4_096, |c| c.min(u32::MAX as u64) as u32),
                loaded: running.iter().any(|(n, _)| n == name),
                on_gpu: running.iter().any(|(n, gpu)| n == name && *gpu),
            });
        }
    }
    *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = out.clone();
    out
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
    let name = |m: &Value, k: &str| m[k].as_str().map(String::from);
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
                "Already running on this computer through {}. Ready right now with no download, \
                 at the speed you tuned it for, and shared with your other apps instead of loaded twice.",
                f.app
            )
        } else {
            format!(
                "Served by {} on another computer ({}). Ready with no download, but your messages \
                 and Me page travel over your network to it.",
                f.app,
                f.url.split("://").last().unwrap_or(&f.url)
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
