//! Problem reports anyone can send: one text file with everything needed to diagnose a crash
//! or a bug (versions, hardware, settings, recent logs) and nothing personal (no chats, no Me
//! page, no souls, the home folder replaced by ~). Saved to the Desktop and copied to the
//! clipboard so it can be pasted straight into a message.
use crate::{engine, hardware::Hardware, models};
use std::{fmt::Write as _, path::PathBuf};

/// The whole report. `crash` is the panic message and backtrace when Twyn crashed.
pub fn text(crash: Option<&str>) -> String {
    let mut r = String::new();
    let now = chrono::Local::now();
    let hw = Hardware::detect();
    let _ = writeln!(
        r,
        "TWYN PROBLEM REPORT · paste all of this to the Twyn developer"
    );
    let _ = writeln!(r, "When:     {}", now.format("%Y-%m-%d %H:%M:%S %:z"));
    let _ = writeln!(
        r,
        "Twyn:     {} (build {})",
        env!("CARGO_PKG_VERSION"),
        build_id()
    );
    let _ = writeln!(
        r,
        "System:   {} · {}",
        crate::local::os_name(),
        std::env::consts::ARCH
    );
    let _ = writeln!(r, "Hardware: {}", hw.summary());
    let _ = writeln!(r, "CPU:      {}", hw.cpu);
    if let Some(g) = &hw.gpu {
        let _ = writeln!(r, "GPU:      {}", g.name.as_deref().unwrap_or(g.vendor));
    }
    let _ = writeln!(r, "Budget:   {:.1} GB for models", hw.model_budget_gb());
    let _ = writeln!(
        r,
        "Engine:   llama.cpp {} ({})",
        engine::release(),
        if engine::uses_gpu(&hw) {
            "GPU build"
        } else {
            "CPU build"
        }
    );
    let _ = writeln!(r, "Settings: {}", settings());
    let installed: Vec<String> = models::installed()
        .iter()
        .map(|m| {
            format!(
                "{} ({:.2} GB)",
                m.name,
                m.bytes as f64 / crate::hardware::GB
            )
        })
        .collect();
    let _ = writeln!(
        r,
        "Models:   {}",
        if installed.is_empty() {
            "none".into()
        } else {
            installed.join(", ")
        }
    );
    let _ = writeln!(
        r,
        "Data:     {}",
        private(&engine::data_dir().display().to_string())
    );
    if let Some(c) = crash {
        let _ = writeln!(r, "\n--- crash ---\n{}", private(c));
    }
    for log in ["twyn.log", "engine.log"] {
        let _ = writeln!(
            r,
            "\n--- {log} (last 120 lines) ---\n{}",
            private(&tail(log, 120))
        );
    }
    let _ = writeln!(
        r,
        "\n(Not included: your chats, your Me page, or your twyns' souls.)"
    );
    r
}

/// Save the report to the Desktop (or Twyn's folder) and copy it. Returns where it went and
/// whether the copy worked.
pub fn send(crash: Option<&str>) -> (PathBuf, bool) {
    let text = text(crash);
    let name = format!(
        "twyn-report-{}.txt",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    );
    let dir = dirs::desktop_dir()
        .filter(|d| d.is_dir())
        .unwrap_or_else(engine::data_dir);
    let path = dir.join(name);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&path, &text);
    (path, copy(&text))
}

/// Non-personal settings, read straight from the database.
fn settings() -> String {
    let Ok(db) = rusqlite::Connection::open(engine::data_dir().join("chats.sqlite3")) else {
        return "no database yet".into();
    };
    let get = |k: &str| -> String {
        db.query_row("SELECT v FROM kv WHERE k=?", [k], |r| r.get(0))
            .unwrap_or_else(|_| "-".into())
    };
    let chats: i64 = db
        .query_row("SELECT count(*) FROM chat", [], |r| r.get(0))
        .unwrap_or(0);
    format!(
        "model {}, theme {}, onboarded {}, measured reading speed {} tok/s, {chats} chats",
        get("model"),
        get("theme"),
        get("intro_seen"),
        get("prompt_tps")
    )
}

fn tail(log: &str, n: usize) -> String {
    let text = std::fs::read_to_string(engine::data_dir().join(log)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return "(empty)".into();
    }
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The user's home folder (and with it their account name) replaced by ~.
fn private(s: &str) -> String {
    match dirs::home_dir() {
        Some(h) if !h.as_os_str().is_empty() => s.replace(&h.display().to_string(), "~"),
        _ => s.to_string(),
    }
}

/// Identifies the exact build: the start of this program's SHA-256.
fn build_id() -> String {
    use sha2::{Digest, Sha256};
    std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| format!("{:x}", Sha256::digest(&b))[..12].to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// Best effort: put the report on the clipboard with the system's own tool.
fn copy(text: &str) -> bool {
    use std::io::Write;
    let tools: &[(&str, &[&str])] = if cfg!(windows) {
        &[("clip", &[])]
    } else if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["-ib"]),
        ]
    };
    for (bin, args) in tools {
        let Ok(mut child) = std::process::Command::new(bin)
            .args(*args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            continue;
        };
        let wrote = child
            .stdin
            .take()
            .is_some_and(|mut i| i.write_all(text.as_bytes()).is_ok());
        if wrote && child.wait().is_ok_and(|s| s.success()) {
            return true;
        }
    }
    false
}

/// A new GitHub issue for feedback, with the version filled in.
pub fn feedback_url() -> String {
    let version = crate::changelog::VERSION;
    let title = format!("Twyn {version} feedback");
    let body = format!(
        "What broke, or what you'd like to see:\n\n\n\n--\nTwyn {version} on {}\n(Please leave out anything private.)",
        std::env::consts::OS
    );
    format!(
        "https://github.com/{}/issues/new?title={}&body={}",
        crate::update::REPO,
        percent(&title),
        percent(&body)
    )
}

fn percent(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// When Twyn itself crashes: save and copy a report, then `tell` the user where it is and
/// what to do (each app tells in its own way). Crashes in background tasks are only
/// recorded, since Twyn keeps running.
pub fn install_crash_handler(tell: fn(&std::path::Path, bool)) {
    std::panic::set_hook(Box::new(move |info| {
        let crash = format!("{info}\n\n{}", std::backtrace::Backtrace::force_capture());
        crate::log_error(&anyhow::anyhow!("crash: {info}"));
        if std::thread::current().name() != Some("main") {
            return;
        }
        let (path, copied) = send(Some(&crash));
        tell(&path, copied);
    }));
}

/// Tell the user where the report is and how to send it, then wait so the window stays open.
pub fn explain(what: &str, path: &std::path::Path, copied: bool) {
    eprintln!("\n{what}\n");
    eprintln!("A problem report was saved to:\n  {}\n", path.display());
    if copied {
        eprintln!("It's also copied, so you can paste it straight into a message.");
    }
    eprintln!(
        "Please send it to github.com/realvitali/twyn-desktop/issues. It contains no chats or personal notes.\n"
    );
    eprintln!("Press Enter to close.");
    let _ = std::io::stdin().read_line(&mut String::new());
}

#[test]
fn reports_hide_the_home_folder() {
    let home = dirs::home_dir().unwrap().display().to_string();
    assert!(!private(&format!("{home}/x")).contains(&home));
    let r = text(Some("boom"));
    assert!(r.contains("--- crash ---") && r.contains("boom") && r.contains("Hardware:"));
}
