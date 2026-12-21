//! Where Twyn keeps things on this computer: chats, preferences, and each chat's memory of
//! its older part. Both apps share one database, so a chat started in one opens in the other.
use crate::{engine, local, log_error, now, persona, routines};
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use std::time::Duration;

/// One conversation. A turn is what the user said and the twyn's reply (an opening greeting
/// from the twyn has an empty question).
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    pub draft: String,
    pub updated: i64,
    pub turns: Vec<(String, String)>,
}

impl Chat {
    /// Nothing was ever said in it, so it isn't worth keeping.
    pub fn is_empty(&self) -> bool {
        self.turns.iter().all(|(q, _)| q.is_empty()) && self.draft.trim().is_empty()
    }
}

/// Everything Twyn keeps in its data folder, for factory reset to erase.
pub const TWYN_FILES: &[&str] = &[
    "chats.sqlite3",
    "chats.sqlite3-wal",
    "chats.sqlite3-shm",
    "chats.sqlite3-journal",
    "models",
    "engine",
    "downloads",
    "twyns",
    "ME.md",
    "twyn.log",
    "engine.log",
    "askpass",
    "updates",
];

/// Create Twyn's private data folder and open its database, bringing older databases up to
/// date.
pub fn open() -> Result<Connection> {
    let root = engine::data_dir();
    std::fs::create_dir_all(&root).context("Can't create Twyn's data folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        // Helper that hands sudo the password typed in Twyn, without it touching the terminal.
        let askpass = crate::tools::askpass_path();
        std::fs::write(&askpass, "#!/bin/sh\nprintf '%s\\n' \"$TWYN_SUDO_PW\"\n")?;
        std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700))?;
    }
    let db = Connection::open(root.join("chats.sqlite3"))?;
    // Both apps may have it open; wait briefly rather than fail when the other is writing.
    db.busy_timeout(Duration::from_secs(5))?;
    // Overwrite deleted rows so a removed chat can't be read back out of the file.
    db.execute_batch("PRAGMA secure_delete = ON;")?;
    migrate(&db)?;
    Ok(db)
}

/// Open the database again from a background task (it's already set up).
fn reopen() -> Result<Connection> {
    let db = Connection::open(engine::data_dir().join("chats.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(db)
}

fn migrate(db: &Connection) -> Result<()> {
    routines::init(db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat(id INTEGER PRIMARY KEY, title TEXT DEFAULT 'New chat', draft TEXT DEFAULT '', model TEXT DEFAULT '');
         CREATE TABLE IF NOT EXISTS turn(chat INTEGER, q TEXT, a TEXT);
         CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT);",
    )?;
    let has = |column: &str| -> Result<bool> {
        Ok(db
            .prepare("SELECT 1 FROM pragma_table_info('chat') WHERE name=?")?
            .exists([column])?)
    };
    // Older databases lack the activity time.
    if !has("updated")? {
        db.execute_batch("ALTER TABLE chat ADD COLUMN updated INTEGER DEFAULT 0")?;
    }
    // Long chats keep a running summary of their older part, and how many turns it covers.
    if !has("summary")? {
        db.execute_batch(
            "ALTER TABLE chat ADD COLUMN summary TEXT DEFAULT '';
             ALTER TABLE chat ADD COLUMN summary_upto INTEGER DEFAULT 0;",
        )?;
    }
    Ok(())
}

/// A saved preference.
pub fn get(db: &Connection, k: &str) -> Option<String> {
    db.query_row("SELECT v FROM kv WHERE k=?", [k], |r| r.get(0))
        .ok()
}

pub fn set(db: &Connection, k: &str, v: &str) -> Result<()> {
    db.execute("INSERT OR REPLACE INTO kv VALUES(?, ?)", params![k, v])?;
    Ok(())
}

/// Clear out chats where the user never said anything (a greeting from the twyn alone isn't
/// a conversation). Call it when the app starts, never while a chat may be opening.
pub fn tidy(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DELETE FROM chat WHERE draft='' AND id NOT IN (SELECT chat FROM turn WHERE q != '');
         DELETE FROM turn WHERE chat NOT IN (SELECT id FROM chat);",
    )?;
    Ok(())
}

/// All chats, most recent first.
pub fn chats(db: &Connection) -> Result<Vec<Chat>> {
    let mut chats: Vec<Chat> = db
        .prepare("SELECT id, title, draft, updated FROM chat ORDER BY updated DESC, id DESC")?
        .query_map([], |r| {
            Ok(Chat {
                id: r.get(0)?,
                title: r.get(1)?,
                draft: r.get(2)?,
                updated: r.get(3)?,
                turns: vec![],
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for chat in &mut chats {
        chat.turns = turns(db, chat.id)?;
    }
    Ok(chats)
}

pub fn chat(db: &Connection, id: i64) -> Result<Chat> {
    let mut chat = db.query_row(
        "SELECT id, title, draft, updated FROM chat WHERE id=?",
        [id],
        |r| {
            Ok(Chat {
                id: r.get(0)?,
                title: r.get(1)?,
                draft: r.get(2)?,
                updated: r.get(3)?,
                turns: vec![],
            })
        },
    )?;
    chat.turns = turns(db, id)?;
    Ok(chat)
}

pub fn turns(db: &Connection, chat: i64) -> Result<Vec<(String, String)>> {
    Ok(db
        .prepare("SELECT q, a FROM turn WHERE chat=? ORDER BY rowid")?
        .query_map([chat], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn new_chat(db: &Connection) -> Result<Chat> {
    db.execute("INSERT INTO chat(updated) VALUES(?)", [now()])?;
    Ok(Chat {
        id: db.last_insert_rowid(),
        title: "New chat".into(),
        updated: now(),
        ..Default::default()
    })
}

pub fn delete_chat(db: &Connection, id: i64) -> Result<()> {
    db.execute("DELETE FROM turn WHERE chat=?", [id])?;
    db.execute("DELETE FROM chat WHERE id=?", [id])?;
    Ok(())
}

pub fn save_draft(db: &Connection, chat: &Chat) -> Result<()> {
    db.execute(
        "UPDATE chat SET draft=? WHERE id=?",
        params![chat.draft, chat.id],
    )?;
    Ok(())
}

/// Record a finished exchange: `said` is empty for the twyn's own greeting. A new chat is
/// titled after the first thing the user said.
pub fn add_turn(db: &mut Connection, chat: &mut Chat, said: &str, reply: &str) -> Result<()> {
    if chat.title == "New chat" && !said.is_empty() {
        chat.title = title(said);
    }
    chat.updated = now();
    if !said.is_empty() {
        chat.draft.clear();
    }
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO turn VALUES(?, ?, ?)",
        params![chat.id, said, reply],
    )?;
    tx.execute(
        "UPDATE chat SET title=?, draft=?, updated=? WHERE id=?",
        params![chat.title, chat.draft, chat.updated, chat.id],
    )?;
    tx.commit()?;
    chat.turns.push((said.to_string(), reply.to_string()));
    Ok(())
}

/// A chat's title: the start of what the user first said, on one line.
fn title(said: &str) -> String {
    said.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(40)
        .collect()
}

/// What a chat remembers beyond its recent turns: the running summary of its older part (for
/// a model holding `context` tokens), plus how many turns that summary covers.
pub fn memory(db: &Connection, chat: i64, context: u32) -> (local::Memory, usize) {
    let (summary, upto): (String, i64) = db
        .query_row(
            "SELECT summary, summary_upto FROM chat WHERE id=?",
            [chat],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get(1)?,
                ))
            },
        )
        .unwrap_or_default();
    (local::Memory { context, summary }, upto.max(0) as usize)
}

/// When a chat outgrows what the model can hold, fold the turns that no longer fit into its
/// running summary, in the background, so nothing said earlier is lost.
pub fn compact(db: &Connection, chat: &Chat, at: local::Endpoint) {
    static BUSY: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());
    let (memory, upto) = memory(db, chat.id, at.context);
    let start = local::window_start(&chat.turns, &memory, "");
    if start <= upto {
        return;
    }
    // A batch the summarizer can read in one go; the rest folds in on later replies.
    let room = memory.context.max(4096) as usize * 3 / 2;
    let mut used = 0;
    let batch: Vec<(String, String)> = chat.turns[upto..start]
        .iter()
        .take_while(|(q, a)| {
            used += q.len() + a.len();
            used <= room
        })
        .cloned()
        .collect();
    let batch = if batch.is_empty() {
        chat.turns[upto..upto + 1].to_vec()
    } else {
        batch
    };
    {
        let mut busy = BUSY.lock().unwrap_or_else(|p| p.into_inner());
        if busy.contains(&chat.id) {
            return;
        }
        busy.push(chat.id);
    }
    let (id, covered) = (chat.id, upto + batch.len());
    tokio::spawn(async move {
        let http = reqwest::Client::new();
        match local::compact(&http, &at, &memory.summary, &batch).await {
            Ok(summary) => {
                let saved = reopen().and_then(|db| {
                    db.execute(
                        "UPDATE chat SET summary=?, summary_upto=? WHERE id=?",
                        params![summary, covered as i64, id],
                    )?;
                    Ok(())
                });
                if let Err(e) = saved {
                    log_error(&e.context("saving a chat summary"));
                }
            }
            Err(e) => log_error(&e.context("summarizing an older part of the chat")),
        }
        BUSY.lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|c| *c != id);
    });
}

/// Learn about the user from something they said, in the background, and keep it on their
/// Me page.
pub fn learn(said: &str, at: local::Endpoint) {
    if !local::personal(said) {
        return;
    }
    let said = said.to_string();
    tokio::spawn(async move {
        let http = reqwest::Client::new();
        match local::learn(&http, &at, &said).await {
            Ok(facts) => facts.iter().for_each(|f| {
                let _ = persona::remember(f);
            }),
            Err(e) => log_error(&e.context("memory pass")),
        }
    });
}

/// Erase everything Twyn stored. Call it only once the database is closed and the engine has
/// stopped. Only Twyn's own files go: its data folder can be moved (TWYN_HOME), so anything
/// else in it is someone else's.
pub fn erase_all() -> Result<()> {
    let root = engine::data_dir();
    for name in TWYN_FILES {
        let path = root.join(name);
        if !path.exists() && !path.is_symlink() {
            continue;
        }
        // A link (like a shared models folder) is removed, never what it points to.
        let erase = || {
            if path.is_dir() && !path.is_symlink() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            }
        };
        // The stopped engine can hold its files for a moment (Windows won't delete them).
        let mut gone = erase();
        for _ in 0..20 {
            if gone.is_ok() || !path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
            gone = erase();
        }
        if path.exists() {
            gone.with_context(|| format!("Couldn't erase {}", path.display()))?;
        }
    }
    Ok(())
}

#[test]
fn chats_round_trip() -> Result<()> {
    let home = std::env::temp_dir().join(format!("twyn-store-{}", std::process::id()));
    engine::TEST_HOME.with(|h| *h.borrow_mut() = Some(home.clone()));
    let mut db = open()?;
    let mut chat = new_chat(&db)?;
    add_turn(&mut db, &mut chat, "", "Hi, I'm Orb.")?;
    add_turn(
        &mut db,
        &mut chat,
        "What   is\nthe tallest building?",
        "The Burj Khalifa.",
    )?;
    let saved = chats(&db)?;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "What is the tallest building?");
    assert_eq!(saved[0].turns.len(), 2);
    // A chat with only a greeting is clutter and goes when the app next starts.
    new_chat(&db).and_then(|mut c| add_turn(&mut db, &mut c, "", "Hello!"))?;
    assert_eq!(chats(&db)?.len(), 2);
    tidy(&db)?;
    assert_eq!(chats(&db)?.len(), 1);
    set(&db, "auto_update", "0")?;
    assert_eq!(get(&db, "auto_update").as_deref(), Some("0"));
    drop(db);
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}

/// One Twyn at a time (terminal or desktop), so two copies never each start an engine for
/// the same model. Keep the returned file while running. None when another copy is open.
pub fn lock() -> Result<Option<std::fs::File>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(engine::data_dir().join("twyn.lock"))?;
    Ok(fs2::FileExt::try_lock_exclusive(&file)
        .is_ok()
        .then_some(file))
}

/// Model servers that worked before, as (address, app), newest first. Detection checks
/// them first (see `servers::remember`).
pub fn known_servers(db: &Connection) -> Vec<(String, String)> {
    get(db, "servers")
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default()
}

/// What earlier start-ups measured for `model`, for honest progress estimates.
pub fn hints(db: &Connection, model: &str) -> engine::Hints {
    let num = |k: &str| get(db, k).and_then(|v| v.parse().ok());
    engine::Hints {
        prompt_tps: num("prompt_tps").unwrap_or(40.0),
        wake_secs: num(&format!("wake:{model}")).unwrap_or(60.0),
    }
}

/// Keep what a start-up measured, and the address a served model was reached at.
pub fn prepared(db: &Connection, p: &engine::Prepared) -> Result<()> {
    let s = &p.server;
    set(db, "model", &s.model)?;
    if let Some(tps) = p.prompt_tps {
        set(db, "prompt_tps", &format!("{tps:.1}"))?;
    }
    if let Some(secs) = p.woke_in {
        set(db, &format!("wake:{}", s.model), &format!("{secs:.1}"))?;
    }
    if let Some(app) = crate::servers::app_of(&s.model) {
        let mut known = known_servers(db);
        known.retain(|(url, _)| url != &s.url);
        known.insert(0, (s.url.clone(), app.to_string()));
        known.truncate(8);
        set(db, "servers", &serde_json::to_string(&known)?)?;
        crate::servers::remember(known);
    }
    Ok(())
}
