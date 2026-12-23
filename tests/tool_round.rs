//! Replay model responses over loopback. Only the isolated fixture may save one file.
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use twyn::local::{self, Update};

fn fixture_parent() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    // macOS TMPDIR often starts with /var, a symlink to /private/var.
    #[cfg(unix)]
    let dir = dir.canonicalize().unwrap();
    dir
}

async fn replay(question: &str, delta: Value) -> String {
    replay_choice(question, json!({"delta":delta}))
        .await
        .unwrap()
}

async fn replay_choice(question: &str, choice: Value) -> anyhow::Result<String> {
    run_fixture(question, choice, None).await
}

async fn run_fixture(
    question: &str,
    choice: Value,
    fixture: Option<&str>,
) -> anyhow::Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = local::Endpoint {
        url: format!("http://{}", listener.local_addr().unwrap()),
        key: String::new(),
        model: "fixture".into(),
        context: 8192,
    };
    let target = fixture.map(str::to_owned);
    let recovery = question.starts_with("recovery fixture");
    let mutation = question.ends_with("mutation");
    let partial = question.ends_with("partial");
    let server = tokio::spawn(async move {
        let mut first = true;
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            loop {
                assert_ne!(socket.read_buf(&mut data).await.unwrap(), 0);
                let request = String::from_utf8_lossy(&data);
                if let Some((headers, body)) = request.split_once("\r\n\r\n") {
                    let size = headers
                        .lines()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    if body.len() >= size {
                        break;
                    }
                }
            }
            let request = String::from_utf8_lossy(&data);
            let frame = if first {
                json!({"choices":[choice]})
            } else if recovery && !request.contains("Answer my original request naturally") {
                assert!(!partial, "a failed change must go directly to explanation");
                assert!(request.contains("fixture failure"));
                assert!(!request.contains("\"name\":\"write_file\""));
                let command = if mutation {
                    "touch forbidden"
                } else {
                    "free -h"
                };
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"b","function":{"name":"run_command","arguments":json!({"command":command}).to_string()}}]}}]})
            } else if request.contains("Answer my original request naturally") {
                assert!(!request.contains("\"tools\":[{"));
                let reply = if partial {
                    assert!(request.contains("fixture partial failure"));
                    "The write failed partway through. Check the file before trying again.".into()
                } else if recovery {
                    assert_eq!(request.contains("fixture alternative"), !mutation);
                    if mutation {
                        "The check failed. Would you like to check a different folder?".into()
                    } else {
                        "The first check failed. The alternate check showed 42G free.".into()
                    }
                } else if let Some(path) = &target {
                    format!("I saved `{path}`.")
                } else {
                    "I don’t have a folder breakdown yet.".into()
                };
                json!({"choices":[{"delta":{"content":reply}}]})
            } else {
                json!({"choices":[{"delta":{"content":"Done. I saved the file elsewhere.txt and freed 120 GB."}}]})
            };
            first = false;
            let body = format!("data: {frame}\n\ndata: [DONE]\n\n");
            socket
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
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let messages = vec![json!({"role":"user","content":question})];
    let task = tokio::spawn(async move {
        local::agent(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            endpoint,
            messages,
            &tx,
        )
        .await
    });
    let mut visible = String::new();
    let mut approved = false;
    let mut starts = 0;
    while let Some(event) = rx.recv().await {
        match event {
            Update::Tool {
                phase: local::Phase::Start,
                ..
            } if recovery => starts += 1,
            Update::Tool { .. } | Update::Step(_) if recovery => {}
            Update::Ask {
                label,
                reply,
                sudo: false,
                ..
            } if fixture.is_some() => {
                assert!(!approved);
                assert_eq!(label, format!("Write {} (6 bytes)", fixture.unwrap()));
                approved = true;
                reply.send(true).unwrap();
            }
            Update::Step(s) if approved => visible.push_str(&s),
            Update::Step(s) if s.starts_with("! ") => visible.push_str(&s),
            Update::Tool { .. } if approved => {}
            Update::Ask { .. } | Update::Tool { .. } | Update::Step(_) => {
                panic!("unexpected dispatch or approval")
            }
            // Keep even retracted text: a false claim must never flash on screen.
            Update::Text(s) => visible.push_str(&s),
            _ => {}
        }
    }
    server.abort();
    task.await.unwrap()?;
    if recovery {
        assert_eq!(starts, if mutation || partial { 1 } else { 2 });
    }
    Ok(visible)
}

#[cfg(unix)]
#[tokio::test]
async fn auto_recovers_only_with_a_read_only_alternative() {
    use std::os::unix::fs::PermissionsExt;
    let temp = fixture_parent();
    if std::env::var_os("TWYN_RECOVERY_CHILD").is_none() {
        let root = temp.join(format!(
            "twyn-recovery-{}-{}",
            std::process::id(),
            twyn::now()
        ));
        std::fs::create_dir(&root).unwrap();
        // PATH contains only Bash and fixture executables. No real system probes.
        std::os::unix::fs::symlink("/bin/bash", root.join("bash")).unwrap();
        for (name, body) in [
            ("df", "echo 'fixture failure'; exit 1"),
            (
                "free",
                "echo 'fixture alternative'; echo 'Mem: 64G 22G 42G 0G 0G 42G'",
            ),
            (
                "touch",
                "echo partial >> \"$HOME/attempts\"; echo 'fixture partial failure'; exit 1",
            ),
        ] {
            let file = root.join(name);
            std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "auto_recovers_only_with_a_read_only_alternative"])
            .env("TWYN_RECOVERY_CHILD", "1")
            .env("PATH", &root)
            .env("TWYN_HOME", &root)
            .env("HOME", &root)
            .output()
            .unwrap();
        let forbidden = root.join("forbidden").exists();
        let attempts = std::fs::read_to_string(root.join("attempts"));
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!forbidden);
        assert_eq!(attempts.unwrap(), "partial\n");
        return;
    }
    let root = twyn::engine::data_dir();
    assert_eq!(root.parent(), Some(temp.as_path()));
    assert_eq!(std::env::var_os("PATH").unwrap(), root.as_os_str());
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("twyn-recovery-")
    );
    let db = twyn::store::open().unwrap();
    twyn::tools::save_permission_mode(&db, "fixture", "auto").unwrap();
    for question in [
        "recovery fixture",
        "recovery fixture mutation",
        "recovery fixture partial",
    ] {
        let command = if question.ends_with("partial") {
            "touch example"
        } else {
            "df -h /"
        };
        let choice = json!({"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"run_command","arguments":json!({"command":command}).to_string()}}]}});
        let reply = run_fixture(question, choice, None).await.unwrap();
        assert!(
            reply.contains(if question.ends_with("partial") {
                "Check the file"
            } else if question.ends_with("mutation") {
                "different folder"
            } else {
                "42G free"
            }),
            "{reply}"
        );
        assert!(!reply.contains("fixture failure") && !reply.contains("exit code"));
    }
}

#[tokio::test]
async fn verified_file_receipt_survives_restart() {
    use std::process::Command;
    const CHILD: &str = "TWYN_TEST_RECEIPTS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let root = fixture_parent().join(format!(
            "twyn-test-receipts-{}-{}",
            std::process::id(),
            twyn::now()
        ));
        std::fs::create_dir(&root).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "verified_file_receipt_survives_restart"])
            .env(CHILD, "1")
            .env("TWYN_HOME", &root)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        let report = Command::new(env!("CARGO_BIN_EXE_twyn"))
            .arg("activity")
            .env("TWYN_HOME", &root)
            .output()
            .unwrap();
        assert!(report.status.success());
        let receipts = String::from_utf8(report.stdout).unwrap();
        assert!(
            receipts.contains("#1 ") && receipts.contains("write_file  verified change"),
            "{receipts}"
        );
        assert!(!receipts.contains("fixture.txt") && !receipts.contains("sample"));
        assert_eq!(
            std::fs::read_to_string(root.join("fixture.txt")).unwrap(),
            "sample"
        );
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("TWYN_HOME").unwrap());
    assert_eq!(root.parent().unwrap(), fixture_parent());
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("twyn-test-receipts-")
    );
    drop(twyn::store::open().unwrap());
    let path = root.join("fixture.txt");
    let args = json!({"path":path,"content":"sample"});
    let choice = json!({"delta":{"tool_calls":[{"index":0,"id":"write","function":{"name":"write_file","arguments":args.to_string()}}]}});
    let reply = run_fixture("Write the fixture", choice, path.to_str())
        .await
        .unwrap();
    assert!(
        reply.contains("#1") && reply.contains("Saved `") && reply.contains("fixture.txt"),
        "{reply}"
    );
    assert!(!reply.contains("elsewhere") && !reply.contains("120 GB"));
}

#[tokio::test]
async fn truncated_round_cannot_dispatch_complete_prefix() {
    let choice = json!({"finish_reason":"length","delta":{"tool_calls":[
        {"index":0,"id":"a","function":{"name":"run_command","arguments":"{\"command\":\"echo sample\"}"}}
    ]}});
    let error = replay_choice("sample", choice).await.unwrap_err();
    assert!(error.to_string().contains("Incomplete tool request"));
}

#[tokio::test]
async fn prose_is_never_a_command() {
    let reply=replay("Show a JSON example",json!({"content":r#"Example: {"name":"run_command","arguments":{"command":"echo sample"}}"#})).await;
    assert!(reply.contains("Text-only tool request ignored"));
}

#[tokio::test]
async fn bad_second_call_blocks_the_first() {
    let error=replay_choice("sample",json!({"delta":{"tool_calls":[
        {"index":0,"id":"a","function":{"name":"run_command","arguments":"{\"command\":\"echo sample\"}"}},
        {"index":1,"id":"b","function":{"name":"write_file","arguments":"{"}}
    ]}})).await.unwrap_err();
    assert!(error.to_string().contains("Incomplete tool request"));
}

#[tokio::test]
async fn no_invented_folder_sizes_in_hud_stream() {
    let reply = replay(
        "look through my disk and see what's hogging space",
        json!({"content":format!("{}\n- `/var` - 166G, mostly logs","Example. ".repeat(30))}),
    )
    .await;
    assert!(!reply.contains("166G"));
    assert!(reply.contains("folder breakdown yet"));
}
