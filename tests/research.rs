use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use twyn::{abilities, local, research::Depth};

// Run with an isolated search provider and preferences. Neither the model
// nor the search engine needs a network connection beyond loopback.
#[tokio::test]
async fn research_requests() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    if std::env::var_os("TWYN_TEST_RESEARCH_CHILD").is_none() {
        let server = tokio::spawn(async move {
            let mut searches = 0;
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = stream.read(&mut buf).await.unwrap();
                    assert_ne!(n, 0);
                    request.extend_from_slice(&buf[..n]);
                    let header = String::from_utf8_lossy(&request);
                    if let Some((head, body)) = header.split_once("\r\n\r\n") {
                        let size = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length: "))
                            .and_then(|n| n.parse().ok())
                            .unwrap_or(0usize);
                        if body.len() >= size {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&request);
                if request.contains("intent-fixture") {
                    let body = if request.starts_with("GET /search?") {
                        if request.contains("failure") {
                            "invalid json".to_owned()
                        } else if request.contains("empty-hit") {
                            json!({"results":[{}]}).to_string()
                        } else {
                            json!({"results":[{"title":"Example","url":"https://source.example/article","content":"sample"}]}).to_string()
                        }
                    } else {
                        let delta = if request.contains("Answer my original request naturally") {
                            json!({"content":"Here are the instructions."})
                        } else if request.contains("tiny-batch") {
                            if request.contains("No calls from that batch ran") {
                                json!({"content":"Which file do you mean?"})
                            } else {
                                json!({"tool_calls":[
                                    {"index":0,"id":"a","function":{"name":"run_command","arguments":"{\"command\":\"fixture-only\"}"}},
                                    {"index":1,"id":"b","function":{"name":"run_command","arguments":"{\"command\":\"other-fixture\"}"}}
                                ]})
                            }
                        } else if request.contains("compound") {
                            assert!(request.contains("\"name\":\"run_command\""));
                            json!({"content":"Which GPU and RAM details would you like?"})
                        } else if request.contains("\"role\":\"tool\"") {
                            json!({"content":"sample"})
                        } else if request.contains("unsupported") {
                            json!({"content":"An invented answer."})
                        } else if request.contains("blank-draft") {
                            json!({"content":"   "})
                        } else if request.contains("pasted") {
                            json!({"content":r#"{"name":"web_search","arguments":{"query":"sample"}}"#})
                        } else if request.contains("structured") {
                            json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"run_command","arguments":"{\"command\":\"fixture-only\"}"}}]})
                        } else {
                            let query = if request.contains("failure") {
                                "intent-fixture-failure"
                            } else if request.contains("empty-hit") {
                                "intent-fixture-empty-hit"
                            } else {
                                "intent-fixture"
                            };
                            json!({"tool_calls":[{"index":0,"id":"s","function":{"name":"web_search","arguments":json!({"query":query}).to_string()}}]})
                        };
                        format!(
                            "data: {}\n\ndata: [DONE]\n\n",
                            json!({"choices":[{"delta":delta}]})
                        )
                    };
                    stream.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                    continue;
                }
                let body = if request.starts_with("GET /search?") {
                    searches += 1;
                    // The first deep round returns only snippets. The model
                    // requests a fourth query before a page can be opened.
                    let link = if (3..=5).contains(&searches) {
                        "http://source.example/article"
                    } else {
                        "https://source.example/article"
                    };
                    json!({"results":[{"title":"Example","url":link,"content":"sample"}]})
                        .to_string()
                } else {
                    let delta = if request.contains("Answer my original request naturally") {
                        assert!(request.contains("Declined:"));
                        assert!(!request.contains("\"tools\":[{"));
                        json!({"content":"You declined to open the page, so I only have the search snippets."})
                    } else if request.contains("3 searches attempted") {
                        assert!(request.contains("focused new queries"));
                        json!({"tool_calls":[{"index":0,"id":"gap","function":{"name":"web_search","arguments":"{\"query\":\"sample alternative evidence\"}"}}]})
                    } else if request.contains("\"role\":\"tool\"") {
                        json!({"content":"sample"})
                    } else {
                        json!({"tool_calls":[{"index":0,"id":"s","function":{"name":"web_search","arguments":"{\"query\":\"sample\"}"}}]})
                    };
                    format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"delta":delta}]})
                    )
                };
                stream.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                if request.contains("Answer my original request naturally") {
                    assert!(matches!(searches, 2 | 6));
                } else if request.contains("\"role\":\"tool\"") {
                    assert!(matches!(searches, 1 | 5));
                }
                if searches == 6 && request.contains("Answer my original request naturally") {
                    return searches;
                }
            }
        });
        let root = std::env::temp_dir().join(format!(
            "twyn-research-{}-{}",
            std::process::id(),
            twyn::now()
        ));
        std::fs::create_dir(&root).unwrap();
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "research_requests"])
            .env("TWYN_SEARXNG", &url)
            .env("TWYN_TEST_RESEARCH_CHILD", "1")
            .env("TWYN_HOME", &root)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // This deadline covers process startup and every sequential scenario,
        // including repeated model turns and all six depth-test searches.
        let status = tokio::time::timeout(std::time::Duration::from_secs(60), child.wait())
            .await
            .expect("research fixture exceeded 60s across all scenarios")
            .expect("wait for isolated research fixture");
        assert!(status.success(), "research fixture exited with {status}");
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), server)
                .await
                .unwrap()
                .unwrap(),
            6
        );
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    assert!(
        twyn::engine::data_dir()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("twyn-research-")
    );
    let db = twyn::store::open().unwrap();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let fixture = |question: &str| run_fixture(http.clone(), question.to_owned());
    abilities::set(&db, "fetch_url", abilities::Mode::Ask).unwrap();
    twyn::research::save(&db, Depth::Quick).unwrap();
    let (answer, asks, starts) = fixture("Find my file tiny-batch intent-fixture").await;
    assert_eq!((asks, starts), (0, 0));
    assert_eq!(answer, "Which file do you mean?");
    for question in [
        "How can I check my RAM?",
        "Show me how to check my GPU",
        "Please don’t check my disk",
        "What does `uptime` mean?",
        "Say 'check my GPU'",
    ] {
        let (answer, asks, starts) =
            fixture(&format!("{question} structured intent-fixture")).await;
        assert_eq!((asks, starts), (0, 0), "{question}");
        assert!(answer.contains("instructions"), "{answer}");
    }
    let (answer, asks, starts) = fixture("Check my GPU and RAM (compound intent-fixture)").await;
    assert_eq!((asks, starts), (0, 0));
    assert!(answer.contains("GPU and RAM"), "{answer}");
    for question in [
        "Who won the 2024 intent-fixture unsupported?",
        "Please research intent-fixture pasted",
        "Fact check intent-fixture blank-draft",
        "Look up intent-fixture structured",
    ] {
        let (answer, asks, starts) = fixture(question).await;
        assert_eq!((asks, starts), (0, 0));
        assert!(
            answer.contains("source") && !answer.contains("invented"),
            "{answer}"
        );
    }
    let (answer, asks, starts) = fixture("Research intent-fixture").await;
    assert_eq!((asks, starts), (0, 1));
    assert_eq!(answer, "sample");
    let (answer, asks, starts) = fixture("Research intent-fixture failure").await;
    assert_eq!((asks, starts), (0, 1));
    assert!(answer.contains("failed") && answer.contains("source"));
    let (answer, asks, starts) = fixture("Research intent-fixture empty-hit").await;
    assert_eq!((asks, starts), (0, 1));
    assert!(answer.contains("no usable results") && answer.contains("source"));
    for mode in [abilities::Mode::Ask, abilities::Mode::Off] {
        abilities::set(&db, "web_search", mode).unwrap();
        let (answer, asks, starts) = fixture("Research intent-fixture").await;
        assert_eq!(
            (asks, starts),
            (usize::from(mode == abilities::Mode::Ask), 0)
        );
        assert!(answer.contains("source"), "{answer}");
    }
    abilities::set(&db, "web_search", abilities::Mode::Automatic).unwrap();
    for depth in [Depth::Quick, Depth::Standard, Depth::Deep] {
        twyn::research::save(&db, depth).unwrap();
        let endpoint = local::Endpoint {
            url: std::env::var("TWYN_SEARXNG").unwrap(),
            key: String::new(),
            model: "test".into(),
            context: 8192,
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let client = http.clone();
        let agent = tokio::spawn(async move {
            let messages = vec![json!({"role":"user","content":"sample"})];
            local::agent(client, endpoint, messages, &tx).await
        });
        let (mut queries, mut approvals) = (0, 0);
        while let Some(event) = rx.recv().await {
            match event {
                local::Update::Activity(twyn::tools::Activity::Visit { .. }) => queries += 1,
                local::Update::Ask { reply, label, .. } => {
                    assert!(label.contains("source.example"));
                    approvals += 1;
                    reply.send(false).unwrap();
                }
                _ => {}
            }
        }
        agent.await.unwrap().unwrap();
        assert_eq!(queries, if depth == Depth::Deep { 4 } else { 1 });
        assert_eq!(approvals, usize::from(depth != Depth::Quick));
    }
}

async fn run_fixture(http: reqwest::Client, question: String) -> (String, usize, usize) {
    let endpoint = local::Endpoint {
        url: std::env::var("TWYN_SEARXNG").unwrap(),
        key: String::new(),
        model: if question.contains("tiny-batch") {
            "qwen3-1.7b"
        } else {
            "test"
        }
        .into(),
        context: 8192,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let messages = vec![json!({"role":"user","content":question})];
    let agent = tokio::spawn(async move { local::agent(http, endpoint, messages, &tx).await });
    let (mut visible, mut asks, mut starts) = (String::new(), 0, 0);
    while let Some(event) = rx.recv().await {
        match event {
            local::Update::Text(s) => visible.push_str(&s),
            local::Update::Ask { reply, .. } => {
                asks += 1;
                reply.send(false).unwrap();
            }
            local::Update::Tool {
                phase: local::Phase::Start,
                ..
            } => starts += 1,
            _ => {}
        }
    }
    agent.await.unwrap().unwrap();
    (visible, asks, starts)
}
