//! The inference engine: the official llama.cpp server, downloaded once, verified, and run by Twyn.
use crate::{
    download::{self, Progress},
    hardware::Hardware,
};
use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::{Child, Command};

#[derive(Deserialize)]
struct Manifest {
    release: String,
    base_url: String,
    builds: HashMap<String, Build>,
}
#[derive(Deserialize)]
struct Build {
    file: String,
    sha256: String,
    /// NVIDIA's CUDA runtime, unpacked next to the engine.
    runtime: Option<File>,
    /// Oldest NVIDIA driver that runs this build.
    min_driver: Option<f64>,
}
#[derive(Deserialize)]
struct File {
    file: String,
    sha256: String,
}

fn manifest() -> Manifest {
    serde_json::from_str(include_str!("../engine.json")).expect("engine.json is valid")
}

// A test's own data folder, so tests running side by side never share files.
#[cfg(test)]
thread_local! {
    pub static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Everything Twyn keeps: chats, models, the engine, your twyns' souls and your ME page.
/// TWYN_HOME moves it (portable installs, tests).
pub fn data_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = TEST_HOME.with(|h| h.borrow().clone()) {
        return dir;
    }
    std::env::var_os("TWYN_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::data_local_dir().unwrap_or_default().join("twyn"))
}

/// The engines this machine can run, fastest first. NVIDIA cards get NVIDIA's own CUDA build
/// (much faster than the generic path), any other GPU gets Vulkan (Metal on Macs), and the CPU
/// build always comes last as the fallback.
pub fn variants(hw: &Hardware) -> Vec<String> {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    };
    let m = manifest();
    let key = |kind: &str| format!("{os}-{}-{kind}", std::env::consts::ARCH);
    let mut out = vec![];
    let nvidia = hw.gpu.as_ref().filter(|g| g.vendor == "NVIDIA");
    if let Some(driver) = nvidia.and_then(|g| g.driver) {
        for kind in ["cuda13", "cuda12"] {
            if let Some(b) = m.builds.get(&key(kind))
                && b.min_driver.is_none_or(|min| driver >= min)
            {
                out.push(key(kind));
            }
        }
    }
    let gpu = hw
        .gpu
        .as_ref()
        .and_then(|g| g.vram_gb)
        .is_some_and(|v| v >= 2.0)
        || hw.unified()
        || os == "macos";
    if gpu && m.builds.contains_key(&key("gpu")) {
        out.push(key("gpu"));
    }
    if m.builds.contains_key(&key("cpu")) {
        out.push(key("cpu"));
    }
    // For troubleshooting and comparisons: TWYN_ENGINE=cuda13|cuda12|gpu|cpu forces one.
    if let Ok(only) = std::env::var("TWYN_ENGINE") {
        out.retain(|v| v.ends_with(&format!("-{only}")));
    }
    out
}

pub fn release() -> String {
    manifest().release
}

pub fn uses_gpu(hw: &Hardware) -> bool {
    variants(hw).first().is_some_and(|v| !v.ends_with("-cpu"))
}

/// In plain words, how an engine runs: "NVIDIA CUDA", "GPU (Vulkan)", "Apple Metal", "CPU".
pub fn describe(variant: &str) -> &'static str {
    // A server another app runs is described by that app's name.
    if let Some(app) = ["TabbyAPI", "Ollama", "LM Studio"]
        .into_iter()
        .find(|a| *a == variant)
    {
        return app;
    }
    match variant.rsplit('-').next().unwrap_or("") {
        "cuda13" | "cuda12" => "NVIDIA CUDA",
        "gpu" if variant.starts_with("macos") => "Apple Metal",
        "gpu" => "GPU (Vulkan)",
        _ => "CPU",
    }
}

const SERVER: &str = if cfg!(windows) {
    "llama-server.exe"
} else {
    "llama-server"
};

/// Path to llama-server for one engine variant, downloading and unpacking it first if needed.
pub async fn ensure(http: &Client, key: &str, progress: &Progress) -> Result<PathBuf> {
    let m = manifest();
    let Some(build) = m.builds.get(key) else {
        bail!("No engine build for this computer ({key}) yet");
    };
    let dir = data_dir()
        .join("engine")
        .join(format!("{}-{key}", m.release));
    if let Some(bin) = find(&dir, SERVER) {
        return Ok(bin);
    }
    crate::lockdown::require_online()?;
    let tmp = dir.with_extension("unpacking");
    if tmp.try_exists()? {
        std::fs::remove_dir_all(&tmp)?;
    }
    std::fs::create_dir_all(tmp.parent().context("Missing engine directory")?)?;
    std::fs::create_dir(&tmp)?;
    let files = std::iter::once((&build.file, &build.sha256))
        .chain(build.runtime.as_ref().map(|r| (&r.file, &r.sha256)));
    let mut archives = vec![];
    for (file, sha) in files {
        let archive = data_dir().join("downloads").join(file);
        download::fetch(
            http,
            &format!("{}{file}", m.base_url),
            sha,
            &archive,
            "Downloading the AI engine",
            progress,
        )
        .await?;
        archives.push(archive);
    }
    let t = tmp.clone();
    let list = archives.clone();
    tokio::task::spawn_blocking(move || list.iter().try_for_each(|a| unpack(a, &t))).await??;
    // The CUDA runtime must sit next to the engine for it to be found.
    if let Some(bin) = find(&tmp, SERVER)
        && let Some(bin_dir) = bin.parent()
    {
        for lib in std::fs::read_dir(&tmp).into_iter().flatten().flatten() {
            let p = lib.path();
            if p.is_file() && p.parent() != Some(bin_dir) {
                let _ = std::fs::rename(&p, bin_dir.join(lib.file_name()));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&tmp, &dir)?;
    for a in archives {
        let _ = std::fs::remove_file(a);
    }
    find(&dir, SERVER).context("Engine download did not contain llama-server")
}

fn unpack(archive: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let file = std::fs::File::open(archive)?;
    if archive.extension().is_some_and(|e| e == "zip") {
        let mut zip = zip::ZipArchive::new(file)?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let path = entry
                .enclosed_name()
                .context("Invalid engine archive path")?;
            if path
                .components()
                .any(|p| !matches!(p, std::path::Component::Normal(_)))
                || entry.name()?.contains(['\\', ':'])
            {
                bail!("Invalid engine archive path");
            }
            if !entry.is_file() || entry.is_symlink() {
                continue;
            }
            // Only ordinary files in fresh staging directories. Never follow a link
            // left by an earlier archive, or inherit the archive's permission bits.
            let mut dest = to.to_owned();
            for part in path.parent().context("Empty archive path")?.components() {
                dest.push(part);
                match std::fs::create_dir(&dest) {
                    Ok(()) => (),
                    Err(e)
                        if e.kind() == std::io::ErrorKind::AlreadyExists
                            && dest.symlink_metadata()?.is_dir() => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let mut out = std::fs::File::create_new(to.join(&path))?;
            std::io::copy(&mut entry, &mut out)?;
            #[cfg(unix)]
            if path.file_name().is_some_and(|n| n == SERVER) {
                use std::os::unix::fs::PermissionsExt;
                out.set_permissions(std::fs::Permissions::from_mode(0o755))?;
            }
        }
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(to)?;
    }
    Ok(())
}

fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(found) = find(&p, name) {
                return Some(found);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

/// A running llama-server with one model loaded. Killed when dropped.
pub struct Server {
    _registration: Option<Registration>,
    /// None for a server the user already runs (TabbyAPI, Ollama…): Twyn only connects to it.
    child: Option<Child>,
    /// How many tokens the model can hold at once (its working memory for a task).
    pub context: u32,
    /// The model name to request from a server that has several.
    pub api_model: String,
    pub url: String,
    pub key: String,
    pub model: String,
    /// Which engine is running it, like "linux-x86_64-cuda13".
    pub variant: String,
    /// Whether a draft helper is speeding it up.
    pub drafting: bool,
}

// Only exact URL/key pairs issued at spawn time may bypass the network guard.
// Third-party servers can relay requests to the cloud even on loopback.
static MANAGED: std::sync::Mutex<Vec<[String; 3]>> = std::sync::Mutex::new(Vec::new());
struct Registration(String);

impl Registration {
    fn new(url: &str, key: &str, model: &str) -> Self {
        MANAGED
            .lock()
            .unwrap()
            .push([url.into(), key.into(), model.into()]);
        Self(key.into())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        MANAGED.lock().unwrap().retain(|[_, key, _]| key != &self.0);
    }
}

pub(crate) fn managed(at: &crate::local::Endpoint) -> bool {
    managed_model(at).is_some()
}

/// The model Twyn's own engine is running at this address.
pub(crate) fn managed_model(at: &crate::local::Endpoint) -> Option<String> {
    if !at.model.is_empty() {
        return None;
    }
    MANAGED
        .lock()
        .unwrap()
        .iter()
        .find(|[url, key, _]| url == &at.url && key == &at.key)
        .map(|[_, _, model]| model.clone())
}

#[test]
fn only_live_engine_credentials_are_trusted() {
    let mut at = crate::local::Endpoint {
        url: "http://127.0.0.1:11011".into(),
        key: "fixture".into(),
        model: String::new(),
        context: 4096,
    };
    assert!(!managed(&at));
    let registration = Registration::new(&at.url, &at.key, "lfm3-1.7b");
    assert!(managed(&at));
    assert_eq!(managed_model(&at).as_deref(), Some("lfm3-1.7b"));
    let original = at.clone();
    at.url.push_str("@example.invalid");
    assert!(!managed(&at));
    drop(registration);
    assert!(!managed(&original));
}

/// Context sizes Twyn uses, smallest first: standard sizes models are tested at.
const CONTEXT_STEPS: [u32; 7] = [4_096, 8_192, 16_384, 32_768, 65_536, 131_072, 262_144];

/// The longest context this machine can hold for a model: the memory left after loading it
/// (keeping a fifth spare for the user's own programs), divided by what each token of cache
/// costs, read from the model file itself. Never more than the model was trained for.
pub fn context_size(hw: &Hardware, model_path: &Path, model_bytes: u64, quantized: bool) -> u32 {
    let need = crate::models::needed_gb(model_bytes);
    let gpu = hw.gpu_memory_gb();
    let budget = hw.model_budget_gb().min(hw.available_for_model());
    // Same placement rules as the speed estimate: on the GPU if it fits, else spilling into
    // at most half the RAM next to a GPU, else system memory.
    let spare = if hw.unified() {
        budget * 0.85 - need
    } else if gpu > 0.0 && need <= gpu {
        gpu - need
    } else if gpu > 0.0 {
        gpu + budget * 0.5 - need
    } else {
        // The model budget already keeps memory back for the system and the user's programs.
        budget - need
    };
    let room = spare.max(0.0) * 0.8 * crate::hardware::GB;
    let shape = crate::gguf::shape(model_path);
    // About 1.06 bytes per value at 8-bit, 2 at full precision.
    let per_token = shape
        .as_ref()
        .map_or(120_000.0, |s| {
            s.bytes_per_token(if quantized { 1.0625 } else { 2.0 })
        })
        .max(1.0);
    let most = shape
        .map_or(32_768, |s| s.max_context)
        .min(*CONTEXT_STEPS.last().unwrap() as u64);
    // Avoid allocating a huge KV cache just because the weights are small.
    // Large chat histories are particularly expensive to prefill on a CPU.
    let most = if gpu == 0.0 { most.min(8192) } else { most };
    let fits = (room / per_token) as u64;
    CONTEXT_STEPS
        .iter()
        .copied()
        .filter(|&c| c as u64 <= fits.min(most))
        .max()
        // A model's memory estimate already includes room for the smallest context.
        .unwrap_or(CONTEXT_STEPS[0])
}

/// How to run the engine: on the GPU or not, and with 8-bit context memory or not.
#[derive(Clone, Copy)]
struct Mode {
    gpu: bool,
    quantized: bool,
}

/// A small helper model that drafts several words ahead for the big one to confirm in one
/// step. The answer is exactly the same, it just arrives sooner.
pub struct Draft {
    pub path: PathBuf,
    /// llama.cpp's --spec-type, like "draft-mtp".
    pub kind: String,
}

impl Server {
    /// Start on the GPU when there is one, falling back to CPU if the GPU can't take it
    /// (for example when games or other apps are using its memory).
    /// Start on the fastest engine that works here, falling back step by step: CUDA, then
    /// Vulkan, then the CPU (for example when games are using the GPU's memory). A draft
    /// helper is used when one is downloaded, and dropped if the engine can't use it.
    /// A model server already running on this computer. Twyn doesn't start or stop it.
    pub fn external(
        url: &str,
        api_model: &str,
        model: &str,
        variant: &str,
        context: u32,
    ) -> Server {
        Server {
            _registration: None,
            child: None,
            context,
            api_model: api_model.into(),
            url: url.trim_end_matches('/').into(),
            key: String::new(),
            model: model.into(),
            variant: variant.into(),
            drafting: false,
        }
    }

    pub fn endpoint(&self) -> crate::local::Endpoint {
        crate::local::Endpoint {
            url: self.url.clone(),
            key: self.key.clone(),
            model: self.api_model.clone(),
            // TWYN_CONTEXT caps it, for troubleshooting memory trouble or testing long chats.
            context: std::env::var("TWYN_CONTEXT")
                .ok()
                .and_then(|v| v.parse().ok())
                .map_or(self.context, |cap: u32| cap.min(self.context)),
        }
    }

    pub async fn start(
        http: &Client,
        model_path: &Path,
        model: &str,
        draft: Option<Draft>,
        hw: &Hardware,
        progress: &Progress,
    ) -> Result<Server> {
        let mut last = None;
        for variant in variants(hw) {
            let bin = match ensure(http, &variant, progress).await {
                Ok(b) => b,
                Err(e) => {
                    crate::log_error(&anyhow::anyhow!("engine {variant} unavailable: {e:#}"));
                    last = Some(e);
                    continue;
                }
            };
            let gpu = !variant.ends_with("-cpu");
            // Fullest setup first; drop the draft helper, then 8-bit context memory, if the
            // engine can't use them.
            let mut tries = vec![(true, true), (false, true), (true, false), (false, false)];
            if draft.is_none() {
                tries.retain(|(d, _)| !d);
            }
            for (with_draft, quantized) in tries {
                let d = draft.as_ref().filter(|_| with_draft);
                let mode = Mode { gpu, quantized };
                match Self::launch(&bin, model_path, model, d, hw, mode, progress).await {
                    Ok(mut s) => {
                        s.variant = variant.clone();
                        return Ok(s);
                    }
                    Err(e) => {
                        let e = e.context(format!(
                            "{variant}{}{} failed",
                            if with_draft { " with draft" } else { "" },
                            if quantized { " with 8-bit cache" } else { "" }
                        ));
                        crate::log_error(&e);
                        last = Some(e);
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("No engine can run on this computer")))
    }

    async fn launch(
        bin: &Path,
        model_path: &Path,
        model: &str,
        draft: Option<&Draft>,
        hw: &Hardware,
        Mode { gpu, quantized }: Mode,
        progress: &Progress,
    ) -> Result<Server> {
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        // Every part of a split model: its first part alone can be almost empty.
        let size = crate::models::size_on_disk(model_path);
        let mut current = hw.clone();
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        current.available_gb = Some(sys.available_memory() as f64 / crate::hardware::GB);
        if !gpu {
            current.gpu = None;
        }
        let size = size.saturating_add(
            draft
                .and_then(|d| d.path.metadata().ok())
                .map_or(0, |m| m.len()),
        );
        if !gpu || current.unified() {
            anyhow::ensure!(
                crate::models::needed_gb(size) <= current.available_for_model(),
                "There isn’t enough free memory to start this model safely. Close other apps or choose a smaller model."
            );
        }
        let context = context_size(&current, model_path, size, quantized);
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|e| anyhow::anyhow!("{e}"))?;
        let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let log = std::fs::File::create(data_dir().join("engine.log"))?;
        // Leave a core for the desktop on bigger machines; small ones need every core.
        let threads = if hw.cores > 4 { hw.cores - 1 } else { hw.cores }.max(1);
        let mut cmd = Command::new(bin);
        // llama.cpp accepts environment overrides including remote model sources.
        // A running engine may outlive an online -> offline transition.
        for (name, _) in std::env::vars_os() {
            if name
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("LLAMA_ARG_")
            {
                cmd.env_remove(name);
            }
        }
        cmd.env("HF_HUB_OFFLINE", "1");
        cmd.arg("--model")
            .arg(model_path)
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--api-key",
                &key,
            ])
            .args([
                "--ctx-size",
                &context.to_string(),
                "--parallel",
                "1",
                "--no-webui",
                "--reasoning",
                "off",
            ])
            .args(["--threads", &threads.to_string()])
            // On GPU, llama.cpp fits as many layers as free memory allows.
            .args(if gpu {
                vec![]
            } else {
                vec!["--n-gpu-layers", "0"]
            })
            // 8-bit context memory: about half the memory for practically the same quality.
            .args(if quantized {
                vec!["--cache-type-k", "q8_0", "--cache-type-v", "q8_0"]
            } else {
                vec![]
            })
            .args(match draft {
                Some(d) => vec![
                    "--spec-type".into(),
                    d.kind.clone(),
                    "--model-draft".into(),
                    d.path.display().to_string(),
                ],
                None => vec![],
            })
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .kill_on_drop(true);
        #[cfg(target_os = "linux")]
        die_with_twyn(&mut cmd);
        if let Some(dir) = bin.parent() {
            cmd.current_dir(dir);
        }
        let child = cmd.spawn().context("Couldn't start the AI engine")?;
        let url = format!("http://127.0.0.1:{port}");
        let mut server = Server {
            _registration: Some(Registration::new(&url, &key, model)),
            child: Some(child),
            context,
            api_model: String::new(),
            url,
            key,
            model: model.into(),
            variant: String::new(),
            drafting: draft.is_some(),
        };
        server.wait_ready(size, progress).await?;
        Ok(server)
    }

    /// Loading a model from a slow disk can take a while on old machines.
    /// Report loading progress from how much of the model is in memory, with a time-based
    /// estimate (assuming a slow disk) as the floor for when memory isn't a good signal (GPU).
    async fn wait_ready(&mut self, size: u64, progress: &Progress) -> Result<()> {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate};
        let http = crate::local::direct_client()?;
        let start = std::time::Instant::now();
        let pid = self.child.as_ref().and_then(|c| c.id()).map(Pid::from_u32);
        let mut sys = sysinfo::System::new();
        let expected_ms = (size / 120_000).max(1500); // ~120 MB/s
        for _ in 0..2400 {
            if let Some(pid) = pid {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    true,
                    ProcessRefreshKind::nothing().with_memory(),
                );
                let rss = sys.process(pid).map_or(0, |p| p.memory());
                let by_memory = rss as f64 / size.max(1) as f64;
                let by_time = start.elapsed().as_millis() as f64 / expected_ms as f64 * 0.9;
                let frac = by_memory.max(by_time).min(0.99);
                let _ = progress.send(crate::download::Step {
                    stage: "Loading the model",
                    done: (frac * 1000.0) as u64,
                    total: 1000,
                });
            }
            if !self.alive() {
                bail!(
                    "The AI engine stopped while loading. Details: {}",
                    log_tail()
                );
            }
            if let Ok(r) = http
                .get(format!("{}/health", self.url))
                .timeout(Duration::from_secs(2))
                .send()
                .await
                && r.status().is_success()
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        bail!("The AI engine took too long to load the model")
    }

    pub fn alive(&mut self) -> bool {
        match &mut self.child {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => true,
        }
    }
}

/// kill_on_drop only runs when Twyn closes normally. If Twyn itself is killed, have the
/// kernel stop the engine too. The signal follows the thread that spawns it, so only spawn
/// from the async runtime, whose threads last as long as Twyn.
#[cfg(target_os = "linux")]
fn die_with_twyn(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// The kernel ties the engine to the thread that spawned it, so ending a thread without
/// dropping the engine stands in for killing Twyn.
#[cfg(target_os = "linux")]
#[test]
fn engine_dies_with_twyn() {
    use std::os::unix::process::ExitStatusExt;
    let mut orphan = std::thread::spawn(|| {
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        die_with_twyn(&mut cmd);
        cmd.into_std().spawn().unwrap()
    })
    .join()
    .unwrap();
    assert_eq!(orphan.wait().unwrap().signal(), Some(libc::SIGKILL));
}

fn log_tail() -> String {
    let log = std::fs::read_to_string(data_dir().join("engine.log")).unwrap_or_default();
    log.lines()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Every manifest entry must be well formed, since users can't fix a bad download themselves.
#[test]
fn manifest_is_complete() {
    let m = manifest();
    for (key, b) in &m.builds {
        assert_eq!(b.sha256.len(), 64, "{key}");
        assert!(b.file.contains(&m.release), "{key}");
    }
    assert!(m.builds.contains_key("linux-x86_64-cpu"));
}

/// What context real model files get here and on a 4 GB laptop:
/// `TWYN_GGUF=a.gguf:b.gguf cargo test -- --ignored context_for_real_models --nocapture`
#[test]
#[ignore]
fn context_for_real_models() {
    let here = Hardware::detect();
    let potato = Hardware {
        ram_gb: 3.8,
        cores: 2,
        physical_cores: 2,
        ..Default::default()
    };
    for path in std::env::var("TWYN_GGUF")
        .unwrap_or_default()
        .split(':')
        .filter(|p| !p.is_empty())
    {
        let path = Path::new(path);
        let bytes = crate::models::size_on_disk(path);
        let shape = crate::gguf::shape(path);
        println!(
            "{:.1} GB  {:?}\n    here: {}  ·  4 GB laptop: {}",
            bytes as f64 / crate::hardware::GB,
            shape,
            context_size(&here, path, bytes, true),
            context_size(&potato, path, bytes, true)
        );
    }
}

/// What a model's last start-up measured on this computer, to keep estimates honest.
#[derive(Debug, Clone, Copy)]
pub struct Hints {
    /// Prompt reading speed, tokens a second.
    pub prompt_tps: f64,
    /// How long the model's server took to wake last time, in seconds.
    pub wake_secs: f64,
}

/// A model ready to chat, and what getting it ready measured.
pub struct Prepared {
    pub server: Server,
    pub prompt_tps: Option<f64>,
    /// Seconds its server took to wake, when it had to be woken.
    pub woke_in: Option<f64>,
}

/// Get the user's chosen model ready to chat. A model another app serves is connected to,
/// and woken first if its server is asleep behind a waker. Otherwise whatever is missing is
/// downloaded (only the chosen model, never a different one), the engine is started and
/// warmed up. A served model that can't be reached fails with `servers::Asleep`.
pub async fn prepare(
    http: &Client,
    hw: &Hardware,
    model_id: &str,
    hints: Hints,
    progress: &Progress,
) -> Result<Prepared> {
    use crate::{models, persona, servers};
    if let Some(app) = servers::app_of(model_id) {
        anyhow::ensure!(
            crate::lockdown::model_allowed(model_id),
            "Lockdown blocks cloud models."
        );
        servers::detect(http).await;
        let (f, woke_in) = if let Some(f) = servers::get(model_id) {
            (f, None)
        } else if let Some(f) = servers::reconnect_local(model_id).await {
            (f, None)
        } else {
            let elapsed = wake(http, app, hints.wake_secs, progress).await?;
            servers::detect(http).await;
            (
                servers::get(model_id).ok_or(servers::Asleep(app))?,
                Some(elapsed),
            )
        };
        servers::require_allowed(&f.url)?;
        anyhow::ensure!(
            !crate::lockdown::enabled() || (f.local && f.loaded),
            "Lockdown requires a loaded local model."
        );
        persona::set_active(&f.id);
        let server = Server::external(&f.url, &f.api_model, &f.id, f.app, f.context);
        return Ok(Prepared {
            server,
            prompt_tps: None,
            woke_in,
        });
    }
    let model = match models::installed().into_iter().find(|m| m.name == model_id) {
        Some(m) => m,
        None => {
            let pick = models::catalog()
                .into_iter()
                .find(|m| m.id == model_id)
                .with_context(|| {
                    format!(
                        "The model {model_id} isn't on this computer anymore. Choose one in Models."
                    )
                })?;
            models::download(http, &pick, progress).await?;
            models::installed()
                .into_iter()
                .find(|m| m.name == pick.id)
                .context("Downloaded model is missing")?
        }
    };
    persona::set_active(&model.name);
    models::ensure_draft(http, &model.name, progress).await;
    let draft = models::draft(&model.name);
    let server = Server::start(http, &model.path, &model.name, draft, hw, progress).await?;
    let at = server.endpoint();
    let prompt_tps = crate::local::warm_up(http, &at, hints.prompt_tps, progress).await;
    Ok(Prepared {
        server,
        prompt_tps,
        woke_in: None,
    })
}

/// Wake a served model's server through an address it was reached at before. Only an
/// address that accepts the connection counts (a waker holds it while the model loads);
/// progress is time against how long the last wake took, never past 95% until it answers.
/// Returns how long it took.
async fn wake(
    _http: &Client,
    app: &'static str,
    expected: f64,
    progress: &Progress,
) -> Result<f64> {
    let http = crate::local::direct_client()?;
    let stage = match app {
        "TabbyAPI" => "Waking TabbyAPI",
        "Ollama" => "Waking Ollama",
        _ => "Waking LM Studio",
    };
    for url in crate::servers::known_for(app) {
        if !crate::servers::knock(&url).await {
            continue;
        }
        let started = std::time::Instant::now();
        let answer = crate::servers::model_io(
            &url,
            http.get(format!("{url}/v1/models"))
                .timeout(Duration::from_secs(300))
                .send(),
        );
        tokio::pin!(answer);
        let total = (expected.max(5.0) * 1000.0) as u64;
        let reply = loop {
            tokio::select! {
                r = &mut answer => break r?,
                _ = tokio::time::sleep(Duration::from_millis(400)) => {
                    let done = (started.elapsed().as_millis() as u64).min(total * 95 / 100);
                    let _ = progress.send(download::Step { stage, done, total });
                }
            }
        };
        if reply.is_ok_and(|r| r.status().is_success()) {
            return Ok(started.elapsed().as_secs_f64());
        }
    }
    if let Some(url) = crate::servers::saved_for_review(app) {
        return Err(crate::servers::ReviewServer(app, url).into());
    }
    Err(crate::servers::Asleep(app).into())
}
