//! Verified, resumable downloads for the engine and models.
use anyhow::{Error, Result, anyhow, bail};
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path, time::Duration};
use tokio::{io::AsyncWriteExt, sync::mpsc::UnboundedSender};

/// How far along a stage of setup is: "Downloading the model", 40 of 100.
#[derive(Debug, Clone)]
pub struct Step {
    pub stage: &'static str,
    pub done: u64,
    pub total: u64,
}
pub type Progress = UnboundedSender<Step>;

/// Download `url` to `dest`, resuming a partial file, and accept it only if the SHA-256 matches.
pub async fn fetch(
    http: &Client,
    url: &str,
    sha256: &str,
    dest: &Path,
    stage: &'static str,
    progress: &Progress,
) -> Result<()> {
    crate::lockdown::online(transfer(http, url, sha256, dest, stage, progress)).await?
}

async fn transfer(
    http: &Client,
    url: &str,
    sha256: &str,
    dest: &Path,
    stage: &'static str,
    progress: &Progress,
) -> Result<()> {
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let part = dest.with_extension("part");
    let mut hasher = Sha256::new();
    let mut have = 0u64;
    if let Ok(mut f) = std::fs::File::open(&part) {
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            have += n as u64;
        }
    }
    let mut req = http.get(url).timeout(Duration::from_secs(24 * 3600));
    if have > 0 {
        req = req.header("Range", format!("bytes={have}-"));
    }
    crate::lockdown::require_online()?;
    // People see the message; the address and the cause go to twyn.log.
    let failed = |cause: Error, message: &str| {
        crate::log_error(&cause.context(format!("Can't download {url}")));
        anyhow!("{message}")
    };
    let unreachable = |e: reqwest::Error| {
        let message = "Couldn't reach the download. Check your internet connection.";
        failed(e.into(), message)
    };
    let mut reply = req.send().await.map_err(unreachable)?;
    if have > 0 && reply.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        // A stale .part can be longer than the file the server has: ask again from the start.
        have = 0;
        hasher = Sha256::new();
        crate::lockdown::require_online()?;
        reply = http
            .get(url)
            .timeout(Duration::from_secs(24 * 3600))
            .send()
            .await
            .map_err(unreachable)?;
    } else if have > 0 && reply.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        // Server ignored the resume request: start over.
        have = 0;
        hasher = Sha256::new();
    }
    if !reply.status().is_success() {
        let status = reply.status();
        let message = format!(
            "The download server answered with an error ({}). Try again in a few minutes.",
            status.as_u16()
        );
        return Err(failed(anyhow!("HTTP {status}"), &message));
    }
    let total = have + reply.content_length().unwrap_or(0);
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(have > 0)
        .truncate(have == 0)
        .open(&part)
        .await?;
    let mut done = have;
    let interrupted = |e: reqwest::Error| {
        let message = "The download was interrupted. It will pick up where it stopped.";
        failed(e.into(), message)
    };
    while let Some(chunk) = reply.chunk().await.map_err(interrupted)? {
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        let _ = progress.send(Step { stage, done, total });
    }
    file.flush().await?;
    drop(file);
    let got = format!("{:x}", hasher.finalize());
    if !got.eq_ignore_ascii_case(sha256) {
        let _ = tokio::fs::remove_file(&part).await;
        bail!("Downloaded file failed its integrity check; it will be downloaded again");
    }
    tokio::fs::rename(&part, dest).await?;
    Ok(())
}

#[tokio::test]
async fn failures_read_plainly() {
    let home = std::env::temp_dir().join(format!("twyn-download-{}", std::process::id()));
    crate::engine::TEST_HOME.with(|h| *h.borrow_mut() = Some(home.clone()));
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/model.gguf", server.local_addr().unwrap());
    let http = Client::builder().no_proxy().build().unwrap();
    let (progress, _steps) = tokio::sync::mpsc::unbounded_channel();
    let dest = home.join("model.gguf");
    let get = || fetch(&http, &url, "", &dest, "test", &progress);
    let answer = async {
        let (mut client, _) = server.accept().await.unwrap();
        // Closing with the request unread can reset the connection before the answer arrives.
        let _ = tokio::io::AsyncReadExt::read(&mut client, &mut [0; 4096]).await;
        let reply = b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        client.write_all(reply).await.unwrap();
    };
    let (busy, _) = tokio::join!(get(), answer);
    drop(server);
    let offline = get().await;
    for (result, says) in [(busy, "(503)"), (offline, "Check your internet")] {
        let shown = format!("{:#}", result.unwrap_err());
        assert!(shown.contains(says), "{shown}");
        assert!(!shown.contains("127.0.0.1"), "{shown}");
    }
    let log = std::fs::read_to_string(home.join("twyn.log")).unwrap();
    assert_eq!(
        log.matches(&format!("Can't download {url}")).count(),
        2,
        "{log}"
    );
    crate::engine::TEST_HOME.with(|h| *h.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&home);
}
