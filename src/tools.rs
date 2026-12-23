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
        desc: "Create or replace a text file in one call. Supply the entire final text; this never appends.",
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
        desc: "Save a lasting fact the user explicitly shared in this message (name, interests, preferences) to their private profile. Never save greetings, acknowledgments, questions or small talk.",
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
        .filter(|t| crate::abilities::enabled(t.name))
        .map(|t| {
            let mut spec = spec(t.name, t.desc, t.params);
            if t.name == "schedule" {
                // The engine keeps the model to these.
                spec["function"]["parameters"]["properties"]["action"]["enum"] =
                    json!(crate::routines::ACTIONS);
            }
            spec
        })
        .collect()
}

pub fn is_tool(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

mod permissions;
mod writes;
pub use permissions::{
    Explained, Risk, auto, auto_warning, explain, load_auto, permission_mode, save_auto,
    save_permission_mode,
};
pub(crate) use permissions::{automatic, diagnostic, removal_target, unattended_command};
pub(crate) use writes::{PreparedWrite, commit_write, prepare_write};

/// Default approval policy, before applying any explicit auto-mode exceptions.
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
    if !crate::lockdown::allows_tool(name) {
        return Err(format!("{name} is unavailable in Lockdown."));
    }
    if !crate::abilities::enabled(name) {
        return Err(format!(
            "{name} is off in Abilities. Do not use another tool to bypass this."
        ));
    }
    if args.get(crate::local::CUT_OFF).is_some() {
        return Err(format!(
            "Your {name} call was cut off before it finished, so nothing ran. \
             Only retry if the complete request fits in one call. Never split a file replacement."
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
            args["content"].as_str().unwrap_or_default().len()
        ),
        "web_search" => format!("Searched: {}", arg(args, "query")),
        "fetch_url" => format!("Opened {}", arg(args, "url")),
        "remember" => format!("Save to Me: {}", arg(args, "fact")),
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

/// Small models write "/home/username" or "/Users/you" for a home folder they were told.
/// A home that doesn't exist here becomes the real one, before anything is approved or run.
pub fn real_home(text: &str, home: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((at, root)) = ["/home/", "/Users/"]
        .iter()
        .filter_map(|root| Some((rest.find(root)?, root)))
        .min()
    {
        let after = &rest[at + root.len()..];
        let end = after
            .find(|c: char| !c.is_alphanumeric() && !"._-<>$".contains(c))
            .unwrap_or(after.len());
        let end = at + root.len() + end;
        // "/mnt/home/x" is some other folder.
        let whole = !rest[..at].ends_with(|c: char| c.is_alphanumeric() || "._-~".contains(c));
        let guess = &rest[at..end];
        out.push_str(&rest[..at]);
        out.push_str(
            if whole && guess != *root && !std::path::Path::new(guess).exists() {
                home
            } else {
                guess
            },
        );
        rest = &rest[end..];
    }
    out + rest
}

#[test]
fn a_made_up_home_becomes_the_real_one() {
    for (said, meant) in [
        ("ls -1 /home/username/Pictures", "ls -1 /srv/sam/Pictures"),
        (
            "cat '/Users/<you>/a.txt' /home/your-name",
            "cat '/srv/sam/a.txt' /srv/sam",
        ),
        ("/mnt/home/username/a.txt", "/mnt/home/username/a.txt"),
        ("ls /home/ /tmp", "ls /home/ /tmp"),
    ] {
        assert_eq!(real_home(said, "/srv/sam"), meant);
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

pub async fn call(http: &Client, name: &str, args: &Value, report: &Report) -> String {
    outcome(http, name, args, report)
        .await
        .unwrap_or_else(|e| format!("Error: {e}"))
}

pub(crate) async fn outcome(
    http: &Client,
    name: &str,
    args: &Value,
    report: &Report,
) -> Result<String, String> {
    check(name, args)?;
    let out = crate::lockdown::online(async {
        match name {
            "run_command" => {
                let command = arg(args, "command");
                let removal = permissions::removal_target(command).map(expand);
                let existed = removal.as_ref().is_some_and(|p| p.symlink_metadata().is_ok());
                let output = shell(command, 300).await;
                match (output, removal) {
                    (Ok(_), Some(path)) if !existed || !absent(&path) => Err(
                        "The command exited successfully, but removal was not verified. Do not repeat it automatically.".into()
                    ),
                    (result, _) => result,
                }
            }
            "read_file" => read_path(arg(args, "path")),
            "write_file" => {
                let plan = prepare_write(args)?;
                if plan.requires_confirmation() {
                    return Err("Empty replacement requires interactive approval.".into());
                }
                commit_write(plan).await
            }
            "web_search" => web_search(http, arg(args, "query"), report).await,
            "fetch_url" => fetch_url(http, arg(args, "url"), report).await,
            // Like schedule, this needs the actual user request and runs in local::run_call.
            "remember" => Err("Cannot save memory without a user message.".into()),
            _ => Err("Unsupported direct tool call".into()),
        }
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    match out {
        Ok(s) if s.trim().is_empty() => Ok("(done, no output)".into()),
        Ok(s) => Ok(clip(&s, LIMIT)),
        Err(e) => Err(clip(&e, 600)),
    }
}

/// Downloads and the like. Small Linux setups have no list of these, so the plain name is used.
pub fn usual_folders() -> [(&'static str, PathBuf); 6] {
    let home = dirs::home_dir().unwrap_or_default();
    [
        ("Downloads", dirs::download_dir()),
        ("Documents", dirs::document_dir()),
        ("Desktop", dirs::desktop_dir()),
        ("Pictures", dirs::picture_dir()),
        ("Music", dirs::audio_dir()),
        ("Videos", dirs::video_dir()),
    ]
    .map(|(name, dir)| (name, dir.unwrap_or_else(|| home.join(name))))
}

/// Small models often "read" a folder; treat that as listing it.
fn read_path(p: &str) -> Result<String, String> {
    let mut path = expand(p);
    if !path.exists() {
        path = in_usual_folder(&path, &usual_folders()).unwrap_or(path);
    }
    let p = &path.to_string_lossy();
    if path.is_dir() {
        list_dir(p)
    } else {
        read_file(p)
    }
}

/// They also get the way there wrong: "/home/sam/files/downloads/a.txt" means Downloads/a.txt.
fn in_usual_folder(path: &std::path::Path, usual: &[(&str, PathBuf)]) -> Option<PathBuf> {
    let mut parts = path.components();
    while let Some(part) = parts.next() {
        let part = part.as_os_str().to_string_lossy();
        let part = part.trim_start_matches('~');
        let folder = usual
            .iter()
            .find(|(name, _)| part.eq_ignore_ascii_case(name));
        if let Some((_, dir)) = folder {
            return Some(dir.join(parts.as_path())).filter(|p| p.exists());
        }
    }
    None
}

#[test]
fn a_wrong_home_folder_still_finds_downloads() {
    let home = std::env::temp_dir().join(format!("twyn-usual-{}", std::process::id()));
    let downloads = home.join("Downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(downloads.join("a.txt"), "hi").unwrap();
    let usual = [
        ("Downloads", downloads.clone()),
        ("Music", home.join("Music")),
    ];
    let find = |p: &str| in_usual_folder(std::path::Path::new(p), &usual);
    assert_eq!(find("/home/user/downloads"), Some(downloads.join("")));
    assert_eq!(find("/home/sam/~Downloads"), Some(downloads.join("")));
    assert_eq!(
        find("/Users/me/Downloads/a.txt"),
        Some(downloads.join("a.txt"))
    );
    for missing in [
        "/home/user/Downloads/b.txt",
        "/home/user/Music",
        "/etc/a.txt",
    ] {
        assert_eq!(find(missing), None, "{missing}");
    }
    std::fs::remove_dir_all(home).unwrap();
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

/// The shell commands run in, for the model to write commands for.
pub const SHELL: &str = if cfg!(windows) { "PowerShell" } else { "bash" };

/// On Windows: PowerShell, without a window of its own and without progress bars.
#[cfg(windows)]
fn command(cmd: &str) -> Command {
    let mut c = Command::new("powershell");
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &format!(
            "$ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8;\n\
             & {{\n{cmd}\n}} 2>&1 | Out-String -Stream -Width 200\n\
             if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}\n\
             if ($Error.Count) {{ exit 1 }}"
        ),
    ])
    .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

/// Elsewhere: bash, detached from the terminal so nothing can grab the keyboard.
#[cfg(not(windows))]
fn command(cmd: &str) -> Command {
    let mut c = Command::new("bash");
    if diagnostic(cmd) && cmd.contains('|') {
        c.args(["-o", "pipefail"]);
    }
    c.env_remove("BASH_ENV").env_remove("ENV");
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"BASH_FUNC_") {
            c.env_remove(key);
        }
    }
    c.arg("-c")
        .arg(format!("{{\n{cmd}\n}} 2>&1"))
        .env_remove("SUDO_ASKPASS")
        .env_remove("TWYN_SUDO_PW")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("TERM", "dumb")
        .env("PAGER", "cat")
        .env("SYSTEMD_PAGER", "");
    #[cfg(unix)]
    unsafe {
        c.pre_exec(|| {
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    c
}

/// Never elevate a shell, a user-controlled executable, or arbitrary options.
/// Only the system authentication agent may prompt. No terminal fallback.
pub fn admin_request(cmd: &str) -> bool {
    cmd.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|w| matches!(w, "sudo" | "pkexec" | "doas" | "su" | "runas"))
}

fn disk_scan_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 400
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-+".contains(&c))
        && !path.split('/').any(|part| matches!(part, "." | ".."))
}

fn admin_command(cmd: &str) -> Result<Command, String> {
    let unsupported = "I didn't run this command. Only individual supported Linux administrator commands can be approved. Never enter your password in chat.";
    if !cfg!(target_os = "linux") || cmd.len() > 512 || cmd.chars().any(char::is_control) {
        return Err(unsupported.into());
    }
    let words: Vec<_> = cmd.split(' ').filter(|s| !s.is_empty()).collect();
    let program = match words.as_slice() {
        ["sudo", "id"] | ["sudo", "id", "-u"] => "/usr/bin/id",
        ["sudo", "du", "-xhd1" | "-xhd2" | "-xsh", path]
        | ["sudo", "du", "-xh", "--max-depth=1" | "--max-depth=2", path]
            if disk_scan_path(path) => "/usr/bin/du",
        ["sudo","du",..]=>return Err("I didn't run this scan. Use sudo du -xhd1 followed by one absolute folder path, without pipes or redirects.".into()),
        ["sudo", "journalctl", "--disk-usage"] => "/usr/bin/journalctl",
        ["sudo", "lsblk", "-f"] => "/usr/bin/lsblk",
        ["sudo", "systemctl", "--failed", "--no-pager"] => "/usr/bin/systemctl",
        ["sudo", "apt" | "apt-get", "update"] | ["sudo", "apt" | "apt-get", "-y", "update"] => {
            if words[1] == "apt" {
                "/usr/bin/apt"
            } else {
                "/usr/bin/apt-get"
            }
        }
        ["sudo", "apt" | "apt-get", "-y", "install", packages @ ..]
        | ["sudo", "apt" | "apt-get", "install", "-y", packages @ ..]
            if !packages.is_empty()
                && packages.iter().all(|s| {
                    s.starts_with(|c: char| c.is_ascii_alphanumeric())
                        && !s.ends_with(['-', '+'])
                        && s.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b".+-".contains(&b)
                        })
                }) =>
        {
            if words[1] == "apt" {
                "/usr/bin/apt"
            } else {
                "/usr/bin/apt-get"
            }
        }
        _ => return Err(unsupported.into()),
    };
    let mut c = Command::new("/usr/bin/pkexec");
    c.env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .args(["--disable-internal-agent", program])
        .args(&words[2..]);
    #[cfg(unix)]
    c.process_group(0);
    Ok(c)
}

pub(crate) fn check_admin(cmd: &str) -> Result<(), String> {
    admin_command(cmd)?;
    if !std::path::Path::new("/usr/bin/pkexec").is_file() {
        return Err("System authentication is unavailable. Nothing ran.".into());
    }
    Ok(())
}

// A shell often waits for another program. On cancellation, stop its private process
// group before kill_on_drop reaps the shell, so the foreground program stops too.
#[cfg(unix)]
struct CommandGroup(Option<u32>);

#[cfg(unix)]
impl Drop for CommandGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // Both execution paths create a private group with the child's PID.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
}

async fn shell(cmd: &str, secs: u64) -> Result<String, String> {
    crate::lockdown::require_online().map_err(|e| e.to_string())?;
    if cmd.is_empty() {
        return Err("Empty command".into());
    }
    let admin = admin_request(cmd);
    let mut c = if admin {
        admin_command(cmd)?
    } else {
        command(cmd)
    };
    c.current_dir(if admin {
        PathBuf::from("/")
    } else {
        dirs::home_dir().unwrap_or_default()
    })
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let mut group = CommandGroup(child.id());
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
        let status = child.wait().await;
        #[cfg(unix)]
        {
            group.0 = None;
        }
        status
    };
    match tokio::time::timeout(Duration::from_secs(secs), read).await {
        Ok(Ok(status)) => {
            let text = String::from_utf8_lossy(&buf).to_string();
            let code = status.code().unwrap_or(-1);
            if admin && matches!(code, 126 | 127) {
                return Err("System authorization cancelled or unavailable.".into());
            }
            if code == 0 {
                Ok(text)
            } else {
                Err(format!("[exit code {code}] {text}"))
            }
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

fn absent(path: &std::path::Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

async fn get_text(http: &Client, url: &str) -> Result<String, String> {
    crate::lockdown::require_online().map_err(|e| e.to_string())?;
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
    let mime = r
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !(mime.is_empty()
        || mime.starts_with("text/")
        || mime.ends_with("+xml")
        || mime.ends_with("+json")
        || matches!(mime.as_str(), "application/json" | "application/xml"))
    {
        return Err("Skipped a non-text download.".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > 2_000_000 {
            break;
        }
    }
    web_text(&body)
}

fn web_text(body: &[u8]) -> Result<String, String> {
    if body.starts_with(b"%PDF-") || body.iter().any(|b| matches!(b,0..=8|14..=31|127)) {
        return Err("Skipped binary content.".into());
    }
    Ok(String::from_utf8_lossy(body).into_owned())
}

#[test]
fn binary_downloads_are_not_page_reads() {
    assert!(web_text(b"%PDF-1.7\n").is_err());
    assert!(web_text(b"abc\0abc").is_err());
    assert!(web_text(b"abc\x1b[0m").is_err());
    assert_eq!(web_text(b"<p>Text</p>\n").unwrap(), "<p>Text</p>\n");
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
        let limit = if crate::research::current() == crate::research::Depth::Deep {
            10
        } else {
            5
        };
        for r in v["results"].as_array().into_iter().flatten().take(limit) {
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
    let limit = if crate::research::current() == crate::research::Depth::Deep {
        10
    } else {
        4
    };
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "web_search_exa", "arguments": {"query": q, "numResults": limit}}});
    let mut req = http
        .post(EXA_URL)
        .header("Accept", "application/json, text/event-stream")
        .timeout(Duration::from_secs(20))
        .json(&body);
    if let Ok(key) = std::env::var("EXA_API_KEY") {
        req = req.header("x-api-key", key);
    }
    let reply = crate::lockdown::online(req.send()).await.ok()?.ok()?;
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
pub(crate) fn excerpt(text: &str, query: &str, max: usize) -> String {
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
    if text.trim().is_empty() {
        return Err("Page had no readable content".into());
    }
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
    let limit = if crate::research::current() == crate::research::Depth::Deep {
        50_000
    } else {
        PAGE_CHARS
    };
    let text = match text.char_indices().nth(limit) {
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
    fn write_label_counts_the_exact_bytes() {
        let content = " é\n";
        let label = label("write_file", &json!({"path":"notes.txt","content":content}));
        assert!(label.ends_with("(4 bytes)"));
    }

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
        let out = shell("echo hi; exit 3", 10).await.unwrap_err();
        assert!(out.contains("hi") && out.contains("exit code 3"), "{out:?}");
        for cmd in [
            "sudo -k true",
            "sudo bash",
            "sudo id; echo hi",
            "sudo apt -y install -o",
            "sudo apt -y install ./x.deb",
            "sudo apt -y install a-",
            "sudo id\nid",
            "pkexec id",
        ] {
            assert!(shell(cmd, 10).await.is_err());
        }
        #[cfg(target_os = "linux")]
        {
            let c = admin_command("sudo apt -y install curl").unwrap();
            assert_eq!(c.as_std().get_program(), "/usr/bin/pkexec");
            assert!(c.as_std().get_args().eq([
                "--disable-internal-agent",
                "/usr/bin/apt",
                "-y",
                "install",
                "curl"
            ]));
            assert!(
                shell("grep NoNewPrivs /proc/self/status", 10)
                    .await
                    .unwrap()
                    .contains('1')
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn admin_diagnostics_are_direct_argv_only() {
        let c = admin_command("sudo du -xhd1 /var/lib").unwrap();
        assert_eq!(c.as_std().get_program(), "/usr/bin/pkexec");
        assert!(c.as_std().get_args().eq([
            "--disable-internal-agent",
            "/usr/bin/du",
            "-xhd1",
            "/var/lib"
        ]));
        for cmd in [
            "sudo du -xh --max-depth=1 /",
            "sudo journalctl --disk-usage",
            "sudo lsblk -f",
            "sudo systemctl --failed --no-pager",
        ] {
            assert!(admin_command(cmd).is_ok());
        }
        for cmd in [
            "sudo du -xhd1 /var | sort",
            "sudo du -xhd1 /tmp/../root",
            "sudo du -xhd1 /var/*",
            "sudo du -xhd1 /var;id",
            "sudo du --files0-from=/etc/passwd",
            "sudo journalctl --vacuum-size=1G",
            "sudo systemctl restart service",
        ] {
            assert!(admin_command(cmd).is_err());
        }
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
        let out = call(&http, "web_search", &json!({"query": q}), &|_| {}).await;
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
