//! Where Twyn keeps things on this computer: chats, preferences, and each chat's memory of
//! its older part. Both apps share one database, so a chat started in one opens in the other.
use crate::{engine, local, log_error, now, persona, routines};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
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
    "starter.json",
    "chats.sqlite3",
    "chats.sqlite3-wal",
    "chats.sqlite3-shm",
    "chats.sqlite3-journal",
    "models",
    "engine",
    "downloads",
    "twyns",
    "ME.md",
    "ME.md.tmp",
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
        // Retire only the exact helper created by earlier versions.
        let old = root.join("askpass");
        if old
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() < 100)
            && std::fs::read_to_string(&old).as_deref().ok()
                == Some("#!/bin/sh\nprintf '%s\\n' \"$TWYN_SUDO_PW\"\n")
        {
            std::fs::remove_file(old)?;
        }
    }
    let db = Connection::open(root.join("chats.sqlite3"))?;
    // Both apps may have it open; wait briefly rather than fail when the other is writing.
    db.busy_timeout(Duration::from_secs(5))?;
    // Overwrite deleted rows so a removed chat can't be read back out of the file.
    db.execute_batch("PRAGMA secure_delete = ON;")?;
    migrate(&db)?;
    crate::abilities::load(&db);
    crate::research::load(&db);
    Ok(db)
}

/// Open the database again from a background task (it's already set up).
pub fn reopen() -> Result<Connection> {
    let db = Connection::open_with_flags(
        engine::data_dir().join("chats.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA secure_delete = ON;")?;
    Ok(db)
}

fn migrate(db: &Connection) -> Result<()> {
    routines::init(db)?;
    crate::activity::init(db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat(id INTEGER PRIMARY KEY, title TEXT DEFAULT 'New chat', draft TEXT DEFAULT '', model TEXT DEFAULT '');
         CREATE TABLE IF NOT EXISTS turn(chat INTEGER, q TEXT, a TEXT);
         CREATE INDEX IF NOT EXISTS turn_by_chat ON turn(chat);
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
    // The marker belongs to the row: deleting it also removes the binding,
    // even if SQLite later reuses its numeric id for an unrelated chat.
    if !has("hud")? {
        db.execute_batch("ALTER TABLE chat ADD COLUMN hud INTEGER NOT NULL DEFAULT 0")?;
    }
    if !has("pinned")? {
        db.execute_batch("ALTER TABLE chat ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0")?;
    }
    // Older profiles use INTEGER PRIMARY KEY without AUTOINCREMENT. Keep a
    // high-water mark even when another client prunes the newest chat.
    db.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS unlink_tool_activity AFTER DELETE ON chat BEGIN
           UPDATE tool_activity SET chat_id=NULL WHERE chat_id=OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS retire_chat_id AFTER DELETE ON chat BEGIN
           INSERT INTO kv(k,v) VALUES('retired_chat_id', OLD.id)
           ON CONFLICT(k) DO UPDATE SET v=max(CAST(v AS INTEGER), OLD.id);
         END;",
    )?;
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
        "DELETE FROM chat WHERE pinned=0 AND draft='' AND id NOT IN (SELECT chat FROM turn WHERE q != '');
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

#[derive(Debug, serde::Serialize)]
pub struct ChatMatch {
    pub id: i64,
    pub title: String,
    pub turn: i64,
    pub reply: bool,
    pub snippet: String,
}

// Mirror desktop splitHistory: keep fenced examples, omit action logs and command continuations.
fn searchable_reply(text: &str) -> String {
    let (mut fence, mut command) = (false, false);
    text.split('\n')
        .filter(|line| {
            let trail = !fence && !line.starts_with(char::is_whitespace) && local::is_trail(line);
            if command && !trail {
                return false;
            }
            command = trail
                && (line.starts_with("› Run:")
                    || (line.starts_with("› ")
                        && line.contains("without asking (")
                        && line.contains(" mode): Run:")));
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                fence = !fence;
            }
            !trail
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Search only saved conversation text. Read newest first in one SQLite snapshot, using
/// the same rowid order as turns() for navigation. Never persist queries or snippets.
pub fn search_chats(db: &Connection, query: &str, scope: Option<i64>) -> Result<Vec<ChatMatch>> {
    anyhow::ensure!(
        query.chars().take(129).count() <= 128,
        "Search is too long."
    );
    let needle = query.trim().to_lowercase();
    let mut hits = Vec::new();
    if needle.is_empty() {
        return Ok(hits);
    }
    let mut chats = db.prepare(
        "SELECT id,title FROM chat WHERE ?1 IS NULL OR id=?1 ORDER BY updated DESC,id DESC",
    )?;
    let mut turns = db.prepare("SELECT q,a FROM turn WHERE chat=? ORDER BY rowid DESC")?;
    let mut count = db.prepare("SELECT count(*) FROM turn WHERE chat=?")?;
    let mut rows = chats.query([scope])?;
    while let Some(chat) = rows.next()? {
        let id: i64 = chat.get(0)?;
        let mut turn: i64 = count.query_row([id], |r| r.get(0))?;
        let mut messages = turns.query([id])?;
        while let Some(row) = messages.next()? {
            turn -= 1;
            for reply in [true, false] {
                let words;
                let text = if reply {
                    words = searchable_reply(row.get_ref(1)?.as_str()?);
                    words.as_str()
                } else {
                    row.get_ref(0)?.as_str()?
                };
                let folded = text.to_lowercase();
                let Some(pos) = folded.find(&needle) else {
                    continue;
                };
                // Lowercasing can expand characters, so map back before slicing the original.
                let start = text
                    .char_indices()
                    .flat_map(|(i, c)| c.to_lowercase().map(move |_| i))
                    .nth(folded[..pos].chars().count())
                    .unwrap_or(0);
                let from = text[..start]
                    .char_indices()
                    .rev()
                    .nth(23)
                    .map_or(0, |(i, _)| i);
                hits.push(ChatMatch {
                    id,
                    title: chat.get::<_, String>(1)?.chars().take(96).collect(),
                    turn,
                    reply,
                    snippet: text[from..].chars().take(160).collect(),
                });
                if hits.len() == 40 {
                    return Ok(hits);
                }
            }
        }
    }
    Ok(hits)
}

pub fn new_chat(db: &Connection) -> Result<Chat> {
    db.execute(
        "INSERT INTO chat(id,updated) SELECT 1+max(
           coalesce((SELECT max(id) FROM chat),0),
           coalesce((SELECT CAST(v AS INTEGER) FROM kv WHERE k='retired_chat_id'),0)), ?",
        [now()],
    )?;
    Ok(Chat {
        id: db.last_insert_rowid(),
        title: "New chat".into(),
        updated: now(),
        ..Default::default()
    })
}

pub fn pin_chat(db: &Connection, id: i64, pinned: bool) -> Result<()> {
    if db.execute("UPDATE chat SET pinned=? WHERE id=?", params![pinned, id])? == 0 {
        anyhow::bail!("This chat no longer exists.");
    }
    Ok(())
}

pub fn delete_chat(db: &Connection, id: i64) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute("DELETE FROM turn WHERE chat=?", [id])?;
    tx.execute("DELETE FROM chat WHERE id=?", [id])?;
    tx.commit()?;
    Ok(())
}

pub fn save_draft(db: &Connection, chat: &Chat) -> Result<()> {
    set_draft(db, chat.id, &chat.draft)
}

pub fn set_draft(db: &Connection, id: i64, draft: &str) -> Result<()> {
    let changed = db.execute("UPDATE chat SET draft=? WHERE id=?", params![draft, id])?;
    anyhow::ensure!(
        changed == 1,
        "This chat was deleted before the draft was saved."
    );
    Ok(())
}

/// Record a finished exchange: `said` is empty for the twyn's own greeting. A new chat is
/// titled after the first thing the user said.
pub fn add_turn(db: &mut Connection, chat: &mut Chat, said: &str, reply: &str) -> Result<()> {
    let tx = db.transaction()?;
    append_turn(&tx, chat, said, reply, true)?;
    tx.commit()?;
    chat.turns.push((said.to_string(), reply.to_string()));
    Ok(())
}

pub fn hud_chat_id(db: &Connection) -> Result<Option<i64>> {
    Ok(db
        .query_row("SELECT id FROM chat WHERE hud=1", [], |r| r.get(0))
        .optional()?)
}

/// Create the thread only when its first answer is ready. Never resurrect a
/// conversation deleted during a run, or clear an unfinished terminal draft.
pub fn add_hud_turn(
    db: &mut Connection,
    expected: Option<i64>,
    said: &str,
    reply: &str,
) -> Result<Chat> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    anyhow::ensure!(
        hud_chat_id(&tx)? == expected,
        "The HUD chat changed before the reply was saved."
    );
    let mut c = if let Some(id) = expected {
        chat(&tx, id)?
    } else {
        let mut c = new_chat(&tx)?;
        tx.execute("UPDATE chat SET hud=1 WHERE id=?", [c.id])?;
        c.title = format!("HUD · {}", title(said));
        c
    };
    append_turn(&tx, &mut c, said, reply, false)?;
    tx.commit()?;
    c.turns.push((said.to_owned(), reply.to_owned()));
    Ok(c)
}

/// Desktop and HUD can receive a new draft while the previous reply streams.
pub fn append_preserving_draft(
    db: &mut Connection,
    id: i64,
    said: &str,
    reply: &str,
) -> Result<Chat> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut c = chat(&tx, id)?;
    append_turn(&tx, &mut c, said, reply, false)?;
    tx.commit()?;
    c.turns.push((said.to_owned(), reply.to_owned()));
    Ok(c)
}

fn append_turn(
    tx: &Connection,
    chat: &mut Chat,
    said: &str,
    reply: &str,
    clear_draft: bool,
) -> Result<()> {
    if chat.title == "New chat" && !said.is_empty() {
        chat.title = title(said);
    }
    chat.updated = now();
    if clear_draft && !said.is_empty() {
        chat.draft.clear();
    }
    tx.execute(
        "INSERT INTO turn VALUES(?, ?, ?)",
        params![chat.id, said, reply],
    )?;
    let changed = tx.execute(
        "UPDATE chat SET title=?, draft=?, updated=? WHERE id=?",
        params![chat.title, chat.draft, chat.updated, chat.id],
    )?;
    anyhow::ensure!(
        changed == 1,
        "This chat was deleted before the reply could be saved."
    );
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
    let (summary, upto, last_exchange): (String, i64, i64) = db
        .query_row(
            "SELECT summary, summary_upto, updated FROM chat WHERE id=?",
            [chat],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get(1)?,
                    r.get(2)?,
                ))
            },
        )
        .unwrap_or_default();
    (
        local::Memory {
            context,
            summary,
            last_exchange,
            ..Default::default()
        },
        upto.max(0) as usize,
    )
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
    learn_with_notice(said, at, || {});
}

pub fn learn_with_notice(said: &str, at: local::Endpoint, saved: impl FnOnce() + Send + 'static) {
    let profile_revision = persona::revision();
    if !local::personal(said)
        || crate::abilities::mode("remember") != crate::abilities::Mode::Automatic
    {
        return;
    }
    let said = said.to_string();
    tokio::spawn(async move {
        let http = reqwest::Client::new();
        match local::learn(&http, &at, &said).await {
            Ok(facts) => {
                let mut changed = false;
                for fact in facts {
                    if crate::abilities::mode("remember") != crate::abilities::Mode::Automatic {
                        break;
                    }
                    match persona::remember_at(&said, &fact, profile_revision) {
                        Ok(written) => changed |= written,
                        Err(e) => log_error(&anyhow::Error::from(e).context("saving memory")),
                    }
                }
                if changed {
                    saved();
                }
            }
            Err(e) => log_error(&e.context("memory pass")),
        }
    });
}

/// Erase everything Twyn stored. Call it only once the database is closed and the engine has
/// stopped. Only Twyn's own files go: its data folder can be moved (TWYN_HOME), so anything
/// else in it is someone else's.
pub fn erase_all() -> Result<()> {
    let _profile = persona::begin_reset();
    crate::servers::forget();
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
fn search_chats_is_local_literal_and_scoped() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    migrate(&db)?;
    let mut c = new_chat(&db)?;
    add_turn(&mut db, &mut c, "", "Greetings")?;
    add_turn(
        &mut db,
        &mut c,
        "Ä_%'",
        "› Run: secret\nsecret\n✓ secret\nOK",
    )?;
    set_draft(&db, c.id, "secret")?;
    db.execute("UPDATE chat SET summary='secret'", [])?;
    let mut other = new_chat(&db)?;
    add_turn(&mut db, &mut other, "ÄXYZ'", "Ä_%'")?;
    assert!(search_chats(&db, "secret", None)?.is_empty());
    assert!(search_chats(&db, " ", None)?.is_empty());
    assert!(search_chats(&db, &"a".repeat(129), None).is_err());
    let hits = search_chats(&db, "ä_%'", None)?;
    assert_eq!(hits.len(), 2);
    assert_eq!(
        (hits[0].id, hits[0].turn, hits[0].reply),
        (other.id, 0, true)
    );
    assert_eq!((hits[1].id, hits[1].turn, hits[1].reply), (c.id, 1, false));
    assert_eq!(search_chats(&db, "Ä", Some(c.id))?.len(), 1);
    delete_chat(&db, c.id)?;
    assert!(search_chats(&db, "Ä", Some(c.id))?.is_empty());
    for _ in 0..22 {
        add_turn(
            &mut db,
            &mut other,
            "needle",
            &format!("{}needle", "🌱".repeat(300)),
        )?;
    }
    let hits = search_chats(&db, "needle", None)?;
    assert_eq!(hits.len(), 40);
    assert_eq!(hits[0].turn, 22);
    assert!(hits[0].snippet.ends_with("needle") && hits[0].snippet.chars().count() <= 160);
    Ok(())
}

#[test]
fn deleting_chat_unlinks_receipts_without_changing_state() -> Result<()> {
    let db = Connection::open_in_memory()?;
    migrate(&db)?;
    let c = new_chat(&db)?;
    db.execute("INSERT INTO tool_activity(started,tool,admin,state,run_id,chat_id,surface) VALUES(1,'write_file',0,'dispatched',45,?,'desktop')",[c.id])?;
    delete_chat(&db, c.id)?;
    let rows = crate::activity::list(&db, true)?;
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].contains("chat "));
    assert!(rows[0].contains("outcome unknown"));
    Ok(())
}

#[test]
fn hud_is_a_resumable_chat_and_deletion_breaks_the_binding() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    migrate(&db)?;
    let mut other = new_chat(&db)?;
    add_turn(&mut db, &mut other, "Other", "Unrelated")?;
    assert_eq!(hud_chat_id(&db)?, None);
    let hud = add_hud_turn(&mut db, None, "First question", "First reply")?;
    assert_eq!(chats(&db)?[0].title, "HUD · First question");
    migrate(&db)?;
    let id = hud_chat_id(&db)?.unwrap();
    assert_eq!(id, hud.id);
    let mut opened = chat(&db, id)?;
    add_turn(&mut db, &mut opened, "Desktop follow-up", "Desktop reply")?;
    opened.draft = "Unsent".into();
    save_draft(&db, &opened)?;
    for _ in 0..5 {
        add_hud_turn(&mut db, Some(id), "More", "Reply")?;
    }
    let saved = chat(&db, id)?;
    assert_eq!(saved.turns.len(), 7);
    assert_eq!(saved.turns[1].0, "Desktop follow-up");
    assert_eq!(saved.draft, "Unsent");
    assert_eq!(chat(&db, other.id)?.turns, other.turns);
    other.draft = "Unsent desktop text".into();
    save_draft(&db, &other)?;
    let continued = append_preserving_draft(&mut db, other.id, "Continue", "OK")?;
    assert_eq!(continued.draft, other.draft);
    assert_eq!(continued.turns.len(), 2);
    assert_eq!(hud_chat_id(&db)?, Some(id));
    delete_chat(&db, id)?;
    let replacement = new_chat(&db)?;
    assert!(replacement.id > id);
    assert!(append_preserving_draft(&mut db, id, "Stale", "Reply").is_err());
    assert!(set_draft(&db, id, "Stale").is_err());
    assert!(add_turn(&mut db, &mut opened, "Stale", "Reply").is_err());
    assert!(turns(&db, replacement.id)?.is_empty());
    assert!(add_hud_turn(&mut db, Some(id), "Late", "Answer").is_err());
    assert!(turns(&db, id)?.is_empty());
    assert_ne!(add_hud_turn(&mut db, None, "Fresh", "Start")?.id, id);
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
    let pinned = new_chat(&db)?;
    pin_chat(&db, pinned.id, true)?;
    tidy(&db)?;
    let reopened = reopen()?;
    assert!(self::chat(&reopened, pinned.id).is_ok());
    pin_chat(&reopened, pinned.id, false)?;
    drop(reopened);
    tidy(&db)?;
    assert!(pin_chat(&db, pinned.id, true).is_err());
    // A chat with only a greeting is clutter and goes when the app next starts.
    new_chat(&db).and_then(|mut c| add_turn(&mut db, &mut c, "", "Hello!"))?;
    assert_eq!(chats(&db)?.len(), 2);
    tidy(&db)?;
    assert_eq!(chats(&db)?.len(), 1);
    set(&db, "auto_update", "0")?;
    assert_eq!(get(&db, "auto_update").as_deref(), Some("0"));
    let mut background = reopen()?;
    set_draft(&db, chat.id, "Next message")?;
    append_preserving_draft(&mut background, chat.id, "Question", "Reply")?;
    assert_eq!(self::chat(&db, chat.id)?.draft, "Next message");
    drop(background);
    drop(db);
    let _ = std::fs::remove_dir_all(&home);
    assert!(reopen().is_err());
    assert!(!home.join("chats.sqlite3").exists());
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
        set(db, &format!("prefill:{}", s.model), &format!("{tps:.1}"))?;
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
