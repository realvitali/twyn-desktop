//! Talk to Twyn from a plain terminal or a script: `twyn ask "question"`, or one question per
//! line on stdin as a single conversation. Same engine, model and agent as the app.
use crate::{
    engine, local,
    local::{Endpoint, Update},
    models,
};
use anyhow::{Context, Result};
use std::io::{BufRead, Write};

const HELP: &str = "usage: twyn ask [--yes] [--model ID] [--verbose] [QUESTION]
  Without QUESTION, reads one question per line from stdin as one conversation.
  --yes      approve every command and file write (no sudo password)
  --model    use this installed model instead of the one chosen in the app
  --verbose  also print what is sent to and received from the model";

pub async fn ask(args: &[String]) -> Result<()> {
    let mut yes = false;
    let mut verbose = false;
    let mut model = None;
    let mut words = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--yes" => yes = true,
            "--verbose" => verbose = true,
            "--model" => model = it.next().cloned(),
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            _ => words.push(a.clone()),
        }
    }
    let http = local::client()?;
    let hw = crate::hardware::Hardware::detect();
    let (tx, mut progress) = tokio::sync::mpsc::unbounded_channel::<crate::download::Step>();
    tokio::spawn(async move {
        let mut last = "";
        while let Some(s) = progress.recv().await {
            if s.stage != last {
                eprintln!("… {}", s.stage);
                last = s.stage;
            }
        }
    });
    // The model chosen in the app, unless one is named here; else the first one installed.
    let db = crate::store::open().ok();
    if let Some(db) = &db {
        crate::servers::remember(crate::store::known_servers(db));
    }
    let id = model
        .or_else(|| db.as_ref().and_then(|db| crate::store::get(db, "model")))
        .or_else(|| models::installed().first().map(|m| m.name.clone()))
        .context("No model set up yet. Open Twyn once to choose one.")?;
    let hints = db.as_ref().map_or(
        engine::Hints {
            prompt_tps: 40.0,
            wake_secs: 60.0,
        },
        |db| crate::store::hints(db, &id),
    );
    let server = engine::prepare(&http, &hw, &id, hints, &tx).await?.server;
    let at = server.endpoint();
    eprintln!(
        "… ready: {} on {} · {}{}",
        server.model,
        hw.summary(),
        engine::describe(&server.variant),
        if server.drafting {
            " · drafting ahead"
        } else {
            ""
        }
    );
    let questions: Vec<String> = if words.is_empty() {
        std::io::stdin()
            .lock()
            .lines()
            .map_while(Result::ok)
            .collect()
    } else {
        vec![words.join(" ")]
    };
    let mut history: Vec<(String, String)> = vec![];
    // The same long-conversation memory as the app: recent turns word for word, older ones
    // folded into a running summary.
    let mut memory = local::Memory {
        context: at.context,
        summary: String::new(),
    };
    let mut covered = 0;
    for q in questions.into_iter().filter(|q| !q.trim().is_empty()) {
        println!("\nyou   {q}");
        let start = std::time::Instant::now();
        let reply = turn(&http, &at, &history, &memory, &q, yes, verbose).await?;
        println!("      ({:.1}s)", start.elapsed().as_secs_f32());
        if local::personal(&q) {
            for fact in local::learn(&http, &at, &q).await.unwrap_or_default() {
                println!("      ✎ learned: {fact}");
                let _ = crate::persona::remember(&fact);
            }
        }
        history.push((q, reply));
        let start = local::window_start(&history, &memory, "");
        if start > covered {
            match local::compact(&http, &at, &memory.summary, &history[covered..start]).await {
                Ok(summary) => {
                    if verbose {
                        println!(
                            "      ✎ folded {} older turns into the summary",
                            start - covered
                        );
                    }
                    memory.summary = summary;
                    covered = start;
                }
                Err(e) => eprintln!("      (couldn't summarize older turns: {e})"),
            }
        }
    }
    Ok(())
}

/// One question through the agent, printed as it happens. Returns the reply as the app saves it.
async fn turn(
    http: &reqwest::Client,
    at: &Endpoint,
    history: &[(String, String)],
    memory: &local::Memory,
    q: &str,
    yes: bool,
    verbose: bool,
) -> Result<String> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let msgs = local::context_with(history, q, memory);
    let task = tokio::spawn({
        let (h, a) = (http.clone(), at.clone());
        async move { local::agent(h, a, msgs, &tx).await }
    });
    let mut text = String::new();
    let mut out = std::io::stdout();
    print!("twyn  ");
    while let Some(u) = rx.recv().await {
        match u {
            Update::Text(t) => {
                text += &t;
                print!("{}", printable(&t));
            }
            Update::Clear => {
                if !text.is_empty() {
                    println!("\n      [reply discarded]");
                    print!("      ");
                }
                text.clear();
            }
            Update::Step(s) => {
                println!("\n      {}", printable(&s));
                print!("      ");
                text += &format!("\n{s}\n");
            }
            Update::Log(l) if verbose => println!("\n      · {l}"),
            Update::Stats(t) if verbose => println!(
                "\n      · read {} tokens in {:.1}s, wrote {} at {:.1}/s",
                t["prompt_n"],
                t["prompt_ms"].as_f64().unwrap_or(0.0) / 1000.0,
                t["predicted_n"],
                t["predicted_per_second"].as_f64().unwrap_or(0.0)
            ),
            Update::Ask { label, reply, .. } => {
                println!(
                    "\n      ? {label} → {}",
                    if yes { "approved" } else { "declined" }
                );
                let _ = reply.send(yes.then(String::new));
            }
            Update::Routine(p, reply) => {
                let ok = if yes {
                    match crate::routines::save_now(&p) {
                        Ok(()) => true,
                        Err(e) => {
                            eprintln!("\n      (couldn't save the routine: {e})");
                            false
                        }
                    }
                } else {
                    false
                };
                println!(
                    "\n      ? routine {p:?} → {}",
                    if ok { "approved" } else { "declined" }
                );
                let _ = reply.send(ok);
            }
            _ => {}
        }
        let _ = out.flush();
    }
    println!();
    task.await??;
    Ok(text.trim().to_string())
}

/// Text safe to print to a terminal: web pages and command output can carry control codes
/// that would move the cursor or change the terminal. (The full-screen app strips them too.)
fn printable(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect()
}

#[test]
fn strips_terminal_codes() {
    assert_eq!(printable("ok\u{1b}[2Jdone\n"), "ok[2Jdone\n");
}
