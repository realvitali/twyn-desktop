//! The actions Twyn can take on the user's computer.
use reqwest::Client;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

fn spec(name: &str, desc: &str, props: &[(&str, &str)]) -> Value {
    let properties: serde_json::Map<_, _> = props
        .iter()
        .map(|(k, d)| (k.to_string(), json!({"type":"string","description":d})))
        .collect();
    let required: Vec<_> = props.iter().map(|(k, _)| *k).collect();
    json!({"type":"function","function":{"name":name,"description":desc,
        "parameters":{"type":"object","properties":properties,"required":required}}})
}

struct Tool {
    name: &'static str,
    desc: &'static str,
    params: &'static [(&'static str, &'static str)],
    /// Changes the computer, so the user approves it first.
    approval: bool,
}

/// Few, clearly separated tools: small models pick wrongly when tools overlap.
const TOOLS: &[Tool] = &[
    Tool {
        name: "schedule",
        desc: "Propose a recurring local task. Requires user approval. Never use shell for scheduling.",
        params: &[
            (
                "when",
                "Five-field local cron e.g. 0 9 * * * or */15 * * * *, or disk_below_gb:5 or ram_below_mb:500",
            ),
            (
                "action",
                "reminder, system_check (free RAM and disk), or report (local AI health summary)",
            ),
            ("message", "Short reminder or title, never commands"),
        ],
        approval: true,
    },
    Tool {
        name: "run_command",
        desc: "Run a command in this computer's shell and return its output. Use it to check, install, update, remove, clean up or fix anything: disk, memory, processes, network, wifi, services, packages.",
        params: &[("command", "The shell command")],
        approval: true,
    },
    Tool {
        name: "read_file",
        desc: "Read a text file, or list a folder's contents.",
        params: &[("path", "File or folder path, ~ allowed")],
        approval: false,
    },
    Tool {
        name: "write_file",
        desc: "Create or overwrite a text file.",
        params: &[
            ("path", "File path, ~ allowed"),
            ("content", "Full file text"),
        ],
        approval: true,
    },
    Tool {
        name: "web_search",
        desc: "Search the internet for news, prices, recent facts or anything you don't know.",
        params: &[("query", "Search words")],
        approval: false,
    },
    Tool {
        name: "remember",
        desc: "Save something the user told you about themselves (name, interests, preferences) to their private profile on this computer.",
        params: &[(
            "fact",
            "One short fact, like \"name: Sam\" or \"about me: loves hiking\" or \"has a dog named Rex\"",
        )],
        approval: false,
    },
    Tool {
        name: "fetch_url",
        desc: "Download a web page and return its text.",
        params: &[("url", "Full http(s) URL")],
        approval: false,
    },
];

pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn specs() -> Value {
    TOOLS
        .iter()
        .map(|t| spec(t.name, t.desc, t.params))
        .collect()
}

pub fn is_tool(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

/// Whether to ask the user first. Some tools always ask; reading also asks for private places
/// (hidden folders, keys, app data); and once a task has read the user's files, anything that
/// sends data to the internet asks too, so nothing read can leave without them seeing it.
pub fn needs_approval(name: &str, args: &Value, read_files: bool) -> bool {
    TOOLS.iter().any(|t| t.name == name && t.approval)
        || (name == "read_file" && private(&expand(arg(args, "path"))))
        || (read_files && matches!(name, "fetch_url" | "web_search"))
}

/// Places that commonly hold secrets: hidden files and folders (.ssh, .env, app settings),
/// key and password-vault files, and Windows app data.
pub fn private(path: &std::path::Path) -> bool {
    const KEY_FILES: &[&str] = &["pem", "key", "p12", "pfx", "kdbx", "keychain", "gpg", "asc"];
    path.components().any(|c| {
        let part = c.as_os_str().to_string_lossy();
        (part.starts_with('.') && part != "." && part != "..")
            || part.eq_ignore_ascii_case("AppData")
            || part.eq_ignore_ascii_case("Keychains")
    }) || path
        .extension()
        .is_some_and(|e| KEY_FILES.iter().any(|k| e.eq_ignore_ascii_case(k)))
}

#[test]
fn private_places_ask_first() {
    let home = dirs::home_dir().unwrap_or_default();
    for p in [
        ".ssh/id_ed25519",
        "project/.env",
        ".config/app/settings",
        "backup/vault.kdbx",
        "certs/server.pem",
    ] {
        assert!(private(&home.join(p)), "{p}");
    }
    for p in ["Documents/notes.txt", "Downloads", "photos/cat.jpg"] {
        assert!(!private(&home.join(p)), "{p}");
    }
    let none = serde_json::json!({});
    assert!(!needs_approval("fetch_url", &none, false));
    assert!(needs_approval("fetch_url", &none, true));
    assert!(needs_approval(
        "read_file",
        &serde_json::json!({"path": "~/.ssh/id_rsa"}),
        false
    ));
}

pub fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args[key].as_str().unwrap_or("").trim()
}

/// Explain a malformed call in words a small model can fix on its next try.
pub fn check(name: &str, args: &Value) -> Result<(), String> {
    if args.get(crate::local::CUT_OFF).is_some() {
        return Err(format!(
            "Your {name} call was cut off before it finished, so nothing ran. \
             Try again with less in one call (for a long file, write it in parts)."
        ));
    }
    let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
        let names: Vec<_> = TOOLS.iter().map(|t| t.name).collect();
        return Err(format!(
            "There is no tool called {name}. Use one of: {}.",
            names.join(", ")
        ));
    };
    for (key, _) in tool.params {
        if args[*key]
            .as_str()
            .is_none_or(|v| v.trim().is_empty() && *key != "content")
        {
            let example: serde_json::Map<_, _> = tool
                .params
                .iter()
                .map(|(k, _)| (k.to_string(), json!("...")))
                .collect();
            return Err(format!(
                "{name} needs \"{key}\" as plain text, like {}.",
                Value::Object(example)
            ));
        }
    }
    Ok(())
}

pub fn label(name: &str, args: &Value) -> String {
    match name {
        "run_command" => format!("Run: {}", arg(args, "command")),
        "read_file" => format!("Read {}", arg(args, "path")),
        "write_file" => format!(
            "Write {} ({} bytes)",
            arg(args, "path"),
            arg(args, "content").len()
        ),
        "web_search" => format!("Searched: {}", arg(args, "query")),
        "fetch_url" => format!("Opened {}", arg(args, "url")),
        "remember" => format!("Remembered: {}", arg(args, "fact")),
        other => format!("Tried unknown tool {other}"),
    }
}

/// What sort of thing a tool does, so a window can show it without reading the step text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Web,
    Page,
    Read,
    Write,
    Command,
    Memory,
    Routine,
    Other,
}

impl ToolKind {
    pub fn of(name: &str) -> Self {
        match name {
            "web_search" => Self::Web,
            "fetch_url" => Self::Page,
            "read_file" => Self::Read,
            "write_file" => Self::Write,
            "run_command" => Self::Command,
            "remember" => Self::Memory,
            "schedule" => Self::Routine,
            _ => Self::Other,
        }
    }
}

/// What a tool works on, short and in terms a person recognises: the site, the file's name,
/// or the search words. Commands and remembered facts stay unnamed (they can be long or private).
pub fn target(name: &str, args: &Value) -> String {
    match ToolKind::of(name) {
        ToolKind::Web => short(arg(args, "query"), 40),
        ToolKind::Page => host(arg(args, "url")),
        ToolKind::Read | ToolKind::Write => {
            let path = expand(arg(args, "path"));
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            short(&name, 40)
        }
        ToolKind::Command => "a command".into(),
        ToolKind::Memory | ToolKind::Routine | ToolKind::Other => String::new(),
    }
}

/// A site's name from its address, without "www.". Addresses without a scheme count as https.
pub fn host(url: &str) -> String {
    let parsed =
        reqwest::Url::parse(url).or_else(|_| reqwest::Url::parse(&format!("https://{url}")));
    match parsed.as_ref().ok().and_then(|u| u.host_str()) {
        Some(h) => h.trim_start_matches("www.").to_string(),
        None => short(url, 40),
    }
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

#[test]
fn targets_are_short_and_recognisable() {
    assert_eq!(host("https://www.example.org/a/b?c=1"), "example.org");
    assert_eq!(host("docs.rs/tokio"), "docs.rs");
    assert_eq!(
        target("read_file", &json!({"path": "/tmp/notes/todo.txt"})),
        "todo.txt"
    );
    assert_eq!(
        target("run_command", &json!({"command": "df -h"})),
        "a command"
    );
    assert_eq!(target("remember", &json!({"fact": "likes tea"})), "");
    assert_eq!(ToolKind::of("schedule"), ToolKind::Routine);
}

pub fn expand(p: &str) -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    match p {
        "" | "~" => home,
        _ if p.starts_with("~/") => home.join(&p[2..]),
        _ if p.starts_with('/') => PathBuf::from(p),
        _ => home.join(p),
    }
}

/// Keep tool output small enough for a 4k context on tiny models.
fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max * 2 / 3).collect();
    let tail: String = {
        let v: Vec<char> = s.chars().collect();
        v[v.len() - max / 3..].iter().collect()
    };
    format!("{head}\n…[cut]…\n{tail}")
}

const LIMIT: usize = 2000;

/// Run a tool and return text for the model. Failures are reported as text so the model can react.
/// What a tool is doing right now, for the live animations.
#[derive(Debug, Clone)]
pub enum Activity {
    /// Contacting a site.
    Visit { url: String },
    /// Text read from a site.
    Read {
        url: String,
        title: String,
        text: String,
    },
}
pub type Report = dyn Fn(Activity) + Send + Sync;

pub async fn call(
    http: &Client,
    name: &str,
    args: &Value,
    sudo_password: Option<&str>,
    report: &Report,
) -> String {
    if let Err(e) = check(name, args) {
        return format!("Error: {e}");
    }
    let out = match name {
        "run_command" => shell(arg(args, "command"), sudo_password, 300).await,
        "read_file" => read_path(arg(args, "path")),
        "write_file" => write_file(arg(args, "path"), args["content"].as_str().unwrap_or("")),
        "web_search" => web_search(http, arg(args, "query"), report).await,
        "fetch_url" => fetch_url(http, arg(args, "url"), report).await,
        "remember" => crate::persona::remember(arg(args, "fact"))
            .map(|()| "Saved to the user's profile.".into())
            .map_err(|e| e.to_string()),
        _ => unreachable!("checked above"),
    };
    match out {
        Ok(s) if s.trim().is_empty() => "(done, no output)".into(),
        Ok(s) => clip(&s, LIMIT),
        Err(e) => format!("Error: {}", clip(&e, 600)),
    }
}

/// Small models often "read" a folder; treat that as listing it.
fn read_path(p: &str) -> Result<String, String> {
    if expand(p).is_dir() {
        list_dir(p)
    } else {
        read_file(p)
    }
}

/// One line for the chat's action trail: what came back, in plain words.
pub fn summary(name: &str, out: &str) -> String {
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    // Tables start with a header ("Filesystem Size Used…"); the first row says more.
    let header =
        |l: &str| !l.contains(|c: char| c.is_ascii_digit()) && l.split_whitespace().count() > 2;
    let first = match lines.as_slice() {
        [h, row, ..] if header(h) => *row,
        [l, ..] => *l,
        [] => "",
    };
    if name == "web_search" && !out.starts_with("Error") {
        let titles: Vec<&str> = out
            .lines()
            .filter_map(|l| {
                l.strip_prefix('[')
                    .and_then(|l| l.split_once("] "))
                    .map(|(_, t)| t)
            })
            .collect();
        return format!("{} source(s): {}", titles.len(), titles.join(" · "));
    }
    first.to_string()
}

#[cfg(not(windows))]
pub fn askpass_path() -> PathBuf {
    crate::engine::data_dir().join("askpass")
}

/// The shell commands run in, for the model to write commands for.
pub const SHELL: &str = if cfg!(windows) { "PowerShell" } else { "bash" };

/// On Windows: PowerShell, without a window of its own and without progress bars.
#[cfg(windows)]
fn command(cmd: &str, _sudo_password: Option<&str>) -> Command {
    let mut c = Command::new("powershell");
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &format!(
            "$ProgressPreference='SilentlyContinue'; & {{\n{cmd}\n}} 2>&1 | Out-String -Width 200"
        ),
    ])
    .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

/// Elsewhere: bash, detached from the terminal so nothing can grab the keyboard.
/// `sudo` gets the password through an askpass helper, or fails fast when there is none.
#[cfg(not(windows))]
fn command(cmd: &str, sudo_password: Option<&str>) -> Command {
    let script = format!(
        "__p=\"${{TWYN_SUDO_PW-}}\"; unset TWYN_SUDO_PW\n\
         sudo() {{ if [ -n \"$__p\" ]; then TWYN_SUDO_PW=\"$__p\" SUDO_ASKPASS=\"{}\" command sudo -A \"$@\"; else command sudo -n \"$@\"; fi; }}\n\
         {{\n{cmd}\n}} 2>&1",
        askpass_path().display()
    );
    let mut c = Command::new("bash");
    c.arg("-c")
        .arg(script)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("TERM", "dumb")
        .env("PAGER", "cat")
        .env("SYSTEMD_PAGER", "");
    // Only commands that actually call sudo see the password.
    if let Some(p) = sudo_password.filter(|_| uses_sudo(cmd)) {
        c.env("TWYN_SUDO_PW", p);
    }
    #[cfg(unix)]
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    c
}

/// Whether a command line actually calls `sudo`, so the password goes only where it's needed.
#[cfg(not(windows))]
fn uses_sudo(cmd: &str) -> bool {
    cmd.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .any(|w| w == "sudo")
}

async fn shell(cmd: &str, sudo_password: Option<&str>, secs: u64) -> Result<String, String> {
    if cmd.is_empty() {
        return Err("Empty command".into());
    }
    let mut c = command(cmd, sudo_password);
    c.current_dir(dirs::home_dir().unwrap_or_default())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().unwrap();
    let mut buf = Vec::new();
    let read = async {
        // Read at most 1 MB, then drain the rest so the command never blocks on a full pipe.
        let mut chunk = [0u8; 8192];
        loop {
            match stdout.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) if buf.len() < 1_000_000 => buf.extend_from_slice(&chunk[..n]),
                Ok(_) => {}
            }
        }
        child.wait().await
    };
    match tokio::time::timeout(Duration::from_secs(secs), read).await {
        Ok(Ok(status)) => {
            let text = String::from_utf8_lossy(&buf).to_string();
            let code = status.code().unwrap_or(-1);
            Ok(if code == 0 {
                text
            } else {
                format!("{text}\n[exit code {code}]")
            })
        }
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!(
            "Timed out after {secs}s. Output so far:\n{}",
            String::from_utf8_lossy(&buf)
        )),
    }
}

fn list_dir(p: &str) -> Result<String, String> {
    let dir = expand(p);
    let mut rows: Vec<(bool, String, u64)> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| {
            let m = e.metadata().ok();
            (
                m.as_ref().is_some_and(|m| m.is_dir()),
                e.file_name().to_string_lossy().to_string(),
                m.map_or(0, |m| m.len()),
            )
        })
        .collect();
    rows.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    let total = rows.len();
    let mut out = format!("{} ({total} items)\n", dir.display());
    for (is_dir, name, size) in rows.into_iter().take(150) {
        if is_dir {
            out += &format!("{name}/\n");
        } else {
            out += &format!("{name}  {}\n", human(size));
        }
    }
    Ok(out)
}

fn human(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if v < 1024.0 {
            return format!("{v:.0} {unit}");
        }
        v /= 1024.0;
    }
    format!("{v:.1} TB")
}

fn read_file(p: &str) -> Result<String, String> {
    use std::io::Read;
    let path = expand(p);
    let mut f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = Vec::new();
    f.by_ref()
        .take(256 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.iter().take(4096).any(|b| *b == 0) {
        return Err(format!("{} is not a text file", path.display()));
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn write_file(p: &str, content: &str) -> Result<String, String> {
    let path = expand(p);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(format!(
        "Saved {} ({} bytes)",
        path.display(),
        content.len()
    ))
}

async fn get_text(http: &Client, url: &str) -> Result<String, String> {
    let mut r = http
        .get(url)
        .header(
            "User-Agent",
            concat!("Twyn/", env!("CARGO_PKG_VERSION"), " (+https://twyn.chat)"),
        )
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > 2_000_000 {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&body).to_string())
}

fn enc(q: &str) -> String {
    q.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// One search hit, from whichever provider answered.
struct Hit {
    title: String,
    url: String,
    text: String,
}

/// Works with zero setup: Wikipedia article intros plus DuckDuckGo instant answers (good for
/// facts, weak for news). A SearXNG server (for example one on a DeCloud homelab) gives full web search.
async fn web_search(http: &Client, q: &str, report: &Report) -> Result<String, String> {
    if q.is_empty() {
        return Err("Empty search".into());
    }
    let mut hits = vec![];
    let mut engine = "";
    // Asking about a website? Its own page is the best source.
    if let Some(site) = domain_in(q) {
        let url = format!("https://{site}");
        report(Activity::Visit { url: url.clone() });
        if let Ok(page) = get_text(http, &url).await {
            let (_, text) = readable(&page, &url);
            if !text.is_empty() {
                found(
                    &mut hits,
                    report,
                    Hit {
                        title: format!("{site} (the website itself)"),
                        url,
                        text: text.chars().take(900).collect(),
                    },
                );
            }
        }
    }
    if let Ok(base) = std::env::var("TWYN_SEARXNG") {
        report(Activity::Visit { url: base.clone() });
        let url = format!(
            "{}/search?format=json&q={}",
            base.trim_end_matches('/'),
            enc(q)
        );
        let v: Value =
            serde_json::from_str(&get_text(http, &url).await?).map_err(|e| e.to_string())?;
        for r in v["results"].as_array().into_iter().flatten().take(5) {
            found(
                &mut hits,
                report,
                Hit {
                    title: s(&r["title"]),
                    url: s(&r["url"]),
                    text: s(&r["content"]),
                },
            );
        }
        engine = "SearXNG";
    } else if let Some(found_hits) = exa(http, q, report).await {
        for h in found_hits {
            found(&mut hits, report, h);
        }
        engine = "Exa web search";
    }
    if hits.is_empty() {
        engine = "Wikipedia + DuckDuckGo answers (web search unavailable)";
        let ddg = format!(
            "https://api.duckduckgo.com/?format=json&no_html=1&skip_disambig=1&q={}",
            enc(q)
        );
        report(Activity::Visit {
            url: "https://duckduckgo.com".into(),
        });
        if let Ok(Ok(v)) = get_text(http, &ddg)
            .await
            .map(|t| serde_json::from_str::<Value>(&t))
        {
            let text = excerpt(
                [s(&v["Answer"]), s(&v["AbstractText"])].join(" ").trim(),
                q,
                700,
            );
            if !text.is_empty() {
                found(
                    &mut hits,
                    report,
                    Hit {
                        title: s(&v["Heading"]),
                        url: s(&v["AbstractURL"]),
                        text,
                    },
                );
            }
        }
        // Article intros, not keyword snippets, so the model has real content to answer from.
        let wiki = format!(
            "https://en.wikipedia.org/w/api.php?action=query&format=json&formatversion=2&generator=search&gsrlimit=3\
             &prop=extracts|info&exintro=1&explaintext=1&inprop=url&gsrsearch={}",
            enc(&topic(q))
        );
        report(Activity::Visit {
            url: "https://en.wikipedia.org".into(),
        });
        if let Ok(Ok(v)) = get_text(http, &wiki)
            .await
            .map(|t| serde_json::from_str::<Value>(&t))
        {
            let mut pages: Vec<&Value> = v["query"]["pages"]
                .as_array()
                .into_iter()
                .flatten()
                .collect();
            pages.sort_by_key(|p| p["index"].as_i64().unwrap_or(99));
            for p in pages {
                found(
                    &mut hits,
                    report,
                    Hit {
                        title: s(&p["title"]),
                        url: s(&p["fullurl"]),
                        text: excerpt(&s(&p["extract"]), q, 700),
                    },
                );
            }
        }
    }
    if hits.is_empty() {
        return Err(format!(
            "No results from {engine}. Try different words, or fetch_url a specific site."
        ));
    }
    let mut out = format!("{} sources via {engine}:\n", hits.len());
    for (n, h) in hits.iter().enumerate() {
        out += &format!(
            "[{}] {}\n    {}\n    {}\n",
            n + 1,
            h.title,
            h.url,
            h.text.trim()
        );
    }
    out += "Answer only from these sources, and name the one you used. \
            If they don't answer the question, search again with more specific words \
            (full names, the country) instead of guessing.";
    Ok(out)
}

/// Exa's public search endpoint: a real web index that needs no account, a common default
/// for local AI apps. It has a free rate limit; set EXA_API_KEY for more. None = unavailable
/// (offline, rate limited), so the caller falls back.
const EXA_URL: &str = "https://mcp.exa.ai/mcp";

async fn exa(http: &Client, q: &str, report: &Report) -> Option<Vec<Hit>> {
    report(Activity::Visit {
        url: "https://exa.ai".into(),
    });
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "web_search_exa", "arguments": {"query": q, "numResults": 4}}});
    let mut req = http
        .post(EXA_URL)
        .header("Accept", "application/json, text/event-stream")
        .timeout(Duration::from_secs(20))
        .json(&body);
    if let Ok(key) = std::env::var("EXA_API_KEY") {
        req = req.header("x-api-key", key);
    }
    let reply = req.send().await.ok()?;
    if !reply.status().is_success() {
        crate::log_error(&anyhow::anyhow!("Exa search: HTTP {}", reply.status()));
        return None;
    }
    let raw = reply.text().await.ok()?;
    // Streamable HTTP: the JSON-RPC reply may come as a server-sent event.
    let json = raw
        .lines()
        .find_map(|l| l.strip_prefix("data:"))
        .unwrap_or(&raw);
    let v: Value = serde_json::from_str(json.trim()).ok()?;
    let text = v["result"]["content"][0]["text"].as_str()?;
    let hits: Vec<Hit> = text
        .split("\n---\n")
        .filter_map(|block| {
            let field = |name: &str| {
                block
                    .lines()
                    .find_map(|l| l.strip_prefix(name))
                    .map(|v| v.trim().to_string())
            };
            let body = block
                .split_once("Highlights:")
                .or_else(|| block.split_once("Text:"))?
                .1;
            let body: String = body
                .lines()
                .map(|l| l.trim_start_matches('#').trim())
                .filter(|l| !l.is_empty() && *l != "...")
                .collect::<Vec<_>>()
                .join(" ");
            let mut title = field("Title:")?;
            if let Some(date) = field("Published:").filter(|d| d.len() >= 10 && d != "N/A") {
                title += &format!(" ({})", &date[..10]);
            }
            Some(Hit {
                title,
                url: field("URL:")?,
                text: excerpt(&body, q, 600),
            })
        })
        .collect();
    (!hits.is_empty()).then_some(hits)
}

#[tokio::test]
#[ignore]
async fn live_exa() {
    let hits = exa(
        &Client::new(),
        "what is the tallest building in the world",
        &|_| {},
    )
    .await
    .expect("Exa answered");
    for h in &hits {
        println!("{} | {}\n  {}\n", h.title, h.url, h.text);
    }
}

/// The part of a page that answers the question: its opening sentence, then the sentences
/// sharing the most words with the query, preferring ones about the present ("current",
/// "as of", this year). Kept in page order, within `max` characters, to spare the small context.
fn excerpt(text: &str, query: &str, max: usize) -> String {
    let words: Vec<String> = topic(query)
        .split_whitespace()
        .filter(|w| w.len() > 2)
        .map(str::to_lowercase)
        .collect();
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    let year = crate::local::civil(days).0;
    let recent: Vec<String> = (year - 1..=year).map(|y| y.to_string()).collect();
    let sentences = sentences(text);
    let score = |t: &str| {
        let low = t.to_lowercase();
        let hits = words.iter().filter(|w| low.contains(w.as_str())).count();
        let now = ["current", "incumbent", "as of", "presently"]
            .iter()
            .any(|k| low.contains(k))
            || recent.iter().any(|y| low.contains(y.as_str()));
        hits * 2 + if now { 3 } else { 0 }
    };
    let mut order: Vec<usize> = (1..sentences.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(score(sentences[i])));
    let mut keep = vec![0];
    let mut used = sentences.first().map_or(0, |t| t.len());
    for i in order {
        if used + sentences[i].len() <= max {
            used += sentences[i].len() + 1;
            keep.push(i);
        }
    }
    keep.sort();
    let out: Vec<&str> = keep
        .iter()
        .filter_map(|&i| sentences.get(i).copied())
        .collect();
    let out = out.join(" ");
    if out.len() > max {
        out.chars().take(max).collect::<String>() + "…"
    } else {
        out
    }
}

/// Split prose into sentences, without breaking at initials like "George W. Bush".
fn sentences(text: &str) -> Vec<&str> {
    let mut out = vec![];
    for para in text.lines() {
        let mut start = 0;
        let b = para.as_bytes();
        for (i, _) in para.match_indices(". ") {
            let word = para[start..i].rsplit(' ').next().unwrap_or("");
            let initial = word.len() == 1 && word.chars().all(|c| c.is_uppercase());
            let next_upper = b.get(i + 2).is_some_and(u8::is_ascii_uppercase);
            if !initial && next_upper {
                out.push(para[start..=i].trim());
                start = i + 2;
            }
        }
        out.push(para[start..].trim());
    }
    out.retain(|t| !t.is_empty());
    out
}

#[test]
fn splits_sentences() {
    assert_eq!(
        sentences("Bush is George W. Bush. He served.\nNew para."),
        ["Bush is George W. Bush.", "He served.", "New para."]
    );
}

#[test]
fn excerpt_prefers_the_present() {
    let page = "Skyscrapers are buildings with many floors. The first was built in 1885. \
                Steel frames made them possible. Many cities have one. \
                The current tallest building is in Dubai.";
    let got = excerpt(page, "what is the tallest building right now", 90);
    assert!(got.starts_with("Skyscrapers are buildings with many floors."));
    assert!(got.contains("current tallest building"), "{got}");
}

/// A web address mentioned in the text, like "twyn.chat" or "https://example.com/page".
/// Only common web endings count, so file names like notes.txt are not mistaken for sites.
pub fn domain_in(text: &str) -> Option<String> {
    const TLDS: &[&str] = &[
        "com", "org", "net", "io", "ai", "app", "chat", "dev", "co", "gov", "edu", "xyz", "me",
        "tv", "us", "uk", "de", "fr", "ca", "au", "info", "biz", "site", "online", "tech", "gg",
        "so", "to",
    ];
    text.split_whitespace().find_map(|w| {
        let w = w.trim_matches(|c: char| {
            !c.is_alphanumeric() && c != '.' && c != '-' && c != '/' && c != ':'
        });
        let host = w
            .split("://")
            .last()?
            .split('/')
            .next()?
            .trim_end_matches('.')
            .to_lowercase();
        let (name, tld) = host.rsplit_once('.')?;
        let ok = !name.is_empty()
            && TLDS.contains(&tld)
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
        ok.then_some(host)
    })
}

/// Encyclopedia search matches every word, so drop question and filler words:
/// "was Marie Curie a chemist" becomes "Marie Curie chemist".
fn topic(q: &str) -> String {
    const FILLER: &[&str] = &[
        "a",
        "an",
        "the",
        "is",
        "was",
        "were",
        "are",
        "be",
        "did",
        "does",
        "do",
        "who",
        "what",
        "when",
        "where",
        "why",
        "how",
        "which",
        "of",
        "about",
        "tell",
        "me",
        "facts",
        "fact",
        "info",
        "information",
        "check",
        "verify",
        "true",
        "really",
        "please",
        "search",
        "find",
        "look",
        "up",
        "on",
        "for",
        "and",
    ];
    let kept: Vec<&str> = q
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .filter(|w| !w.is_empty() && !FILLER.contains(&w.to_lowercase().as_str()))
        .collect();
    if kept.is_empty() {
        q.to_string()
    } else {
        kept.join(" ")
    }
}

/// Keep a search hit and show it in the live animation.
/// Add a source, once. The same page from two engines keeps whichever text is fuller.
fn found(hits: &mut Vec<Hit>, report: &Report, hit: Hit) {
    if let Some(have) = hits
        .iter_mut()
        .find(|h| h.url == hit.url || h.title == hit.title)
    {
        if hit.text.len() > have.text.len() {
            have.text = hit.text;
        }
        return;
    }
    report(Activity::Read {
        url: hit.url.clone(),
        title: hit.title.clone(),
        text: hit.text.clone(),
    });
    hits.push(hit);
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

async fn fetch_url(http: &Client, url: &str, report: &Report) -> Result<String, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("URL must start with http:// or https://".into());
    }
    report(Activity::Visit { url: url.into() });
    let (title, text) = readable(&get_text(http, url).await?, url);
    report(Activity::Read {
        url: url.into(),
        title: title.clone(),
        text: text.clone(),
    });
    Ok(format!("{title}\n{text}"))
}

/// What a person would read on the page: the main article via Readability (the engine behind
/// Firefox's Reader View), without menus, ads and footers. Small models have little room, so
/// it's capped. Pages Readability can't parse fall back to all of their text.
const PAGE_CHARS: usize = 2500;

fn readable(html: &str, url: &str) -> (String, String) {
    let cfg = dom_smoothie::Config {
        text_mode: dom_smoothie::TextMode::Formatted,
        ..Default::default()
    };
    let (title, text) = dom_smoothie::Readability::new(html, Some(url), Some(cfg))
        .and_then(|mut r| r.parse())
        .map(|a| (a.title, a.text_content.to_string()))
        .unwrap_or_else(|_| (String::new(), strip_tags(html)));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = match text.char_indices().nth(PAGE_CHARS) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    };
    (title, text)
}

/// Rough HTML to text: drop scripts, styles and tags, decode common entities, squeeze whitespace.
pub fn strip_tags(html: &str) -> String {
    // ASCII-only lowercasing keeps every byte where it is, so positions found in `lower` are
    // valid in `html`. Full Unicode lowercasing changes lengths (the Kelvin sign shrinks,
    // "İ" grows), which made this loop slice the wrong text or never finish.
    let lower = html.to_ascii_lowercase();
    let mut text = String::with_capacity(html.len() / 3);
    let mut i = 0;
    while i < html.len() {
        let rest = &lower[i..];
        if rest.starts_with("<script") || rest.starts_with("<style") || rest.starts_with("<!--") {
            let end = if rest.starts_with("<!--") {
                "-->"
            } else if rest.starts_with("<script") {
                "</script>"
            } else {
                "</style>"
            };
            i += rest.find(end).map_or(rest.len(), |p| p + end.len());
            text.push(' ');
        } else if rest.starts_with('<') {
            i += rest.find('>').map_or(rest.len(), |p| p + 1);
            text.push(' ');
        } else {
            let next = rest.find('<').unwrap_or(rest.len());
            text.push_str(&html[i..i + next]);
            i += next;
        }
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_html() {
        let t = strip_tags(
            "<html><style>a{}</style><p>Hi &amp; <b>bye</b></p><script>x()</script></html>",
        );
        assert_eq!(t, "Hi & bye");
    }

    #[test]
    fn strips_html_with_letters_that_change_length_when_lowercased() {
        // Kelvin sign, Turkish dotted I and capital sharp S lowercase to a different length.
        let t = strip_tags(
            "<P>\u{212A}elvin \u{130}stanbul STRA\u{1E9E}E</P><SCRIPT>x()</SCRIPT> <b>end</b>",
        );
        assert_eq!(t, "\u{212A}elvin \u{130}stanbul STRA\u{1E9E}E end");
    }

    #[tokio::test]
    async fn shell_reports_exit_code_and_sudo_fails_fast() {
        let out = shell("echo hi; exit 3", None, 10).await.unwrap();
        assert!(out.contains("hi") && out.contains("exit code 3"));
        let out = shell("sudo -k true", None, 10).await.unwrap();
        assert!(!out.contains("Timed out"));
    }

    #[test]
    fn malformed_calls_get_fixable_errors() {
        assert!(
            check("run_command", &json!({"command": {"type": "string"}}))
                .unwrap_err()
                .contains("\"command\"")
        );
        assert!(
            check("list_files", &json!({}))
                .unwrap_err()
                .contains("read_file")
        );
        assert!(check("write_file", &json!({"path": "a.txt", "content": ""})).is_ok());
        assert_eq!(specs().as_array().unwrap().len(), TOOLS.len());
    }

    #[test]
    fn finds_web_addresses_not_files() {
        assert_eq!(
            domain_in("what is twyn.chat?").as_deref(),
            Some("twyn.chat")
        );
        assert_eq!(
            domain_in("open https://Example.com/page").as_deref(),
            Some("example.com")
        );
        assert_eq!(domain_in("read ~/notes.txt"), None);
        assert_eq!(domain_in("hello there"), None);
    }

    #[test]
    fn search_topic_drops_filler() {
        assert_eq!(topic("was Marie Curie a chemist?"), "Marie Curie chemist");
        assert_eq!(topic("Marie Curie facts"), "Marie Curie");
        assert_eq!(topic("what is"), "what is");
    }

    #[test]
    fn clips_long_output() {
        let s = "x".repeat(5000);
        assert!(clip(&s, 300).chars().count() < 320);
    }
}

/// Live check of keyless search quality: `cargo test -- --ignored live_search --nocapture`
#[tokio::test]
#[ignore]
async fn live_search() {
    let http = Client::new();
    for q in [
        "tallest building in the world",
        "Marie Curie facts",
        "was Marie Curie a chemist",
        "twyn.chat",
    ] {
        let out = call(&http, "web_search", &json!({"query": q}), None, &|_| {}).await;
        println!("== {q}\n{out}\n-- trail: {}\n", summary("web_search", &out));
        assert!(!out.starts_with("Error"));
    }
}

#[test]
fn summary_skips_table_headers() {
    let df =
        "Filesystem      Size  Used Avail Use% Mounted on\n/dev/sda3        63G   14G   46G  23% /";
    assert!(summary("run_command", df).starts_with("/dev/sda3"));
    assert_eq!(summary("run_command", "Saved notes.txt"), "Saved notes.txt");
}
