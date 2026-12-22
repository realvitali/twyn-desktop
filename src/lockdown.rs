//! Shared by the desktop, terminal and one-shot commands, including already running copies.
//! A marker is independent of SQLite availability, migrations and chat resets. Only a
//! definite absence means off; even a dangling link or an unreadable marker means on.
use anyhow::{Result, ensure};
use std::{
    fs,
    io::ErrorKind,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

static FAILED_ENABLE: AtomicBool = AtomicBool::new(false);
static INTERRUPT: tokio::sync::Notify = tokio::sync::Notify::const_new();

fn marker() -> std::path::PathBuf {
    crate::engine::data_dir().join("lockdown")
}

pub fn enabled() -> bool {
    FAILED_ENABLE.load(Ordering::SeqCst)
        || !matches!(fs::symlink_metadata(marker()), Err(e) if e.kind() == ErrorKind::NotFound)
}

pub fn set(on: bool) -> Result<()> {
    let path = marker();
    let root = path.parent().unwrap();
    if on {
        // Keep this process offline if persistence fails. Never truncate an existing file.
        FAILED_ENABLE.store(true, Ordering::SeqCst);
        INTERRUPT.notify_waiters();
        fs::create_dir_all(root)?;
        match fs::File::create_new(&path) {
            Ok(file) => file.sync_all()?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                ensure!(
                    fs::symlink_metadata(&path)?.is_file(),
                    "Invalid Lockdown marker"
                );
            }
            Err(e) => return Err(e.into()),
        }
    } else if let Err(e) = fs::remove_file(&path)
        && e.kind() != ErrorKind::NotFound
    {
        return Err(e.into());
    }
    #[cfg(unix)]
    if on {
        fs::File::open(root)?.sync_all()?;
    }
    FAILED_ENABLE.store(false, Ordering::SeqCst);
    Ok(())
}

/// Deny arbitrary paths too: they may address network mounts or change the policy itself.
pub fn allows_tool(name: &str) -> bool {
    name == "remember" || !enabled()
}

pub fn model_allowed(id: &str) -> bool {
    !enabled()
        || if crate::servers::app_of(id).is_some() {
            // Eligible for discovery only. Preparation and inference verify
            // the actual loopback address and provider's loaded model.
            id.split_once(':')
                .is_some_and(|(_, name)| crate::servers::local_model_name(name))
        } else {
            crate::models::installed().iter().any(|m| m.name == id)
        }
}

pub fn require_online() -> Result<()> {
    ensure!(
        !enabled(),
        "Lockdown is on. This action is unavailable offline."
    );
    Ok(())
}

/// Check before polling any work, then drop pending requests (including response bodies)
/// and kill-on-drop commands when another process enables Lockdown.
pub async fn online<F: Future>(work: F) -> Result<F::Output> {
    // Subscribe before checking so a local toggle can't race the first poll.
    let interrupt = INTERRUPT.notified();
    tokio::pin!(interrupt);
    require_online()?;
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            _ = &mut interrupt => anyhow::bail!("Lockdown interrupted this action."),
            _ = tokio::time::sleep(Duration::from_millis(100)) => require_online()?,
            out = &mut work => return Ok(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine, local, servers, tools};

    #[tokio::test]
    async fn policy_is_live_and_fails_closed() -> Result<()> {
        let home = std::env::temp_dir().join(format!("twyn-policy-{}", std::process::id()));
        fs::create_dir(&home)?;
        engine::TEST_HOME.with(|h| *h.borrow_mut() = Some(home.clone()));
        assert!(!enabled());
        // Simulate another process enabling Lockdown during a stalled transfer.
        let pending = online(async {
            fs::write(marker(), b"invalid").unwrap();
            std::future::pending::<()>().await
        });
        assert!(
            tokio::time::timeout(Duration::from_secs(2), pending)
                .await?
                .is_err()
        );
        assert!(enabled());
        assert!(online(async { panic!("must not start") }).await.is_err());
        for name in [
            "run_command",
            "read_file",
            "write_file",
            "schedule",
            "fetch_url",
            "web_search",
            "future_tool",
        ] {
            assert!(!allows_tool(name));
            assert!(
                tools::check(name, &serde_json::Value::Null)
                    .unwrap_err()
                    .contains("Lockdown")
            );
        }
        assert!(allows_tool("remember"));
        assert!(
            tools::specs()
                .as_array()
                .unwrap()
                .iter()
                .all(|tool| tool["function"]["name"] == "remember")
        );
        let mut db = rusqlite::Connection::open_in_memory()?;
        crate::routines::init(&db)?;
        let proposal = crate::routines::Proposal {
            when: "* * * * *".into(),
            action: "report".into(),
            message: "Summary".into(),
        };
        assert!(proposal.save(&db, 0).is_err());
        assert!(
            !crate::routines::Ticker::default()
                .tick(&mut db, None)
                .await?
        );
        assert!(model_allowed("ollama:chat"));
        assert!(!model_allowed("ollama:chat:cloud"));
        assert!(!model_allowed("uninstalled"));
        fs::create_dir(home.join("models"))?;
        fs::write(home.join("models/local.gguf"), b"fixture")?;
        assert!(model_allowed("local"));
        let http = local::client()?;
        let (progress, _) = tokio::sync::mpsc::unbounded_channel();
        let dest = home.join("download/blocked");
        let error = crate::download::fetch(&http, "invalid:", "", &dest, "test", &progress)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Lockdown"));
        assert!(!dest.parent().unwrap().exists());
        let output = tools::call(
            &http,
            "write_file",
            &serde_json::json!({
                "path": home.join("blocked.txt"), "content":"blocked"
            }),
            &|_| {},
        )
        .await;
        assert!(output.contains("Lockdown"));
        assert!(!home.join("blocked.txt").exists());
        assert!(
            servers::model_io("http://192.0.2.1:5000", async {
                panic!("network request started")
            })
            .await
            .is_err()
        );
        assert!(servers::model_io("http://127.0.0.1:5001", async { true }).await?);
        // Never ask the model to invent current news from an earlier discussion.
        for prompt in [
            "Latest Mars rover news with citations",
            "What's the latest news on the Mars rover?",
        ] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let at = engine::Server::external(
                "http://127.0.0.1:0",
                "chat",
                "ollama:chat",
                "Ollama",
                4096,
            )
            .endpoint();
            let history = local::context(&[(prompt.into(), "Earlier news [5]".into())], prompt);
            local::agent(http.clone(), at, history, &tx).await?;
            assert!(matches!(rx.try_recv(), Ok(local::Update::Clear)));
            assert!(
                matches!(rx.try_recv(),Ok(local::Update::Text(t)) if t.contains("disabled") && !t.contains('['))
            );
            assert!(rx.try_recv().is_err());
        }
        for url in ["http://127.0.0.1:0", "http://192.0.2.1:0"] {
            let at =
                engine::Server::external(url, "chat", "ollama:chat", "Ollama", 4096).endpoint();
            let (tx, _) = tokio::sync::mpsc::unbounded_channel();
            let err = local::skill_reply(&http, &at, "hi", "", &tx)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("Lockdown"));
        }
        set(false)?;
        assert!(!enabled());
        fs::create_dir(marker())?;
        assert!(enabled());
        fs::remove_dir_all(home)?;
        Ok(())
    }
}
