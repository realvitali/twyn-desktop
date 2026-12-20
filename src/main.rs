mod changelog;
mod checks;
mod cli;
mod download;
mod engine;
mod gguf;
mod hardware;
mod install;
mod local;
mod models;
mod onboard;
mod persona;
mod report;
mod routines;
mod servers;
mod settings;
mod telemetry;
mod tools;
mod ui;
use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode as K, KeyEventKind, KeyModifiers};
use local::Update;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

pub struct Chat {
    id: i64,
    title: String,
    draft: String,
    updated: i64,
    turns: Vec<(String, String)>,
}
pub struct Run {
    /// None while the message waits for the model to finish loading.
    task: Option<JoinHandle<()>>,
    rx: Option<mpsc::UnboundedReceiver<Update>>,
    text: String,
    start: Instant,
    first_token: Option<Duration>,
    /// Streamed pieces of text, roughly one per token: drives the live speed readout.
    pieces: u32,
    ask: Option<Ask>,
    browse: Option<Browse>,
    /// Updates waiting for the search animation to finish.
    held: Vec<Update>,
    /// The twyn is opening a new chat in its own words; there's no user message.
    opener: bool,
}
/// A web search or page visit in progress, for the live animation.
pub struct Browse {
    pub query: String,
    pub started: Instant,
    pub sites: Vec<Site>,
}
pub struct Site {
    pub host: String,
    pub title: String,
    /// Words read from the site; empty while it's still being contacted.
    pub words: Vec<String>,
    /// When its words arrived.
    pub ready: Option<Instant>,
}
pub fn host(url: &str) -> String {
    url.split("://")
        .last()
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url)
        .trim_start_matches("www.")
        .to_string()
}
/// Pace of the word beam: fast enough not to hold up answers, slow enough to read along.
pub const WORDS_PER_SEC: f32 = 25.0;
/// Words shown per source: the opening of what the model actually received.
const WORDS_PER_SITE: usize = 60;
impl Browse {
    fn visit(&mut self, url: &str) {
        // A new visit means an earlier site that never answered had nothing to give.
        self.sites.retain(|s| !s.words.is_empty());
        self.sites.push(Site {
            host: host(url),
            title: String::new(),
            words: vec![],
            ready: None,
        });
    }
    fn read(&mut self, url: &str, title: String, text: &str) {
        let words: Vec<String> = text
            .split_whitespace()
            .take(WORDS_PER_SITE)
            .map(String::from)
            .collect();
        let h = host(url);
        let site = Site {
            host: h.clone(),
            title,
            words,
            ready: Some(Instant::now()),
        };
        // Fill the site being contacted, or add one (several pages can come from one site).
        match self
            .sites
            .iter_mut()
            .rev()
            .find(|s| s.words.is_empty() && (s.host == h || h.ends_with(&s.host)))
        {
            Some(slot) => *slot = site,
            // Results from a search engine: the engine has answered, so its slot gives way.
            None => {
                self.sites.retain(|s| !s.words.is_empty());
                self.sites.push(site)
            }
        }
    }
    /// How many words of each site are on screen. Sites play one after another: each starts
    /// once its words have arrived and the one before has finished.
    pub fn shown(&self) -> Vec<usize> {
        let now = Instant::now();
        let mut cursor = self.started;
        self.sites
            .iter()
            .map(|s| {
                let Some(ready) = s.ready else { return 0 };
                let start = cursor.max(ready);
                let len = s.words.len() as f32;
                cursor = start + Duration::from_secs_f32(len / WORDS_PER_SEC);
                let secs = now.saturating_duration_since(start).as_secs_f32();
                ((secs * WORDS_PER_SEC) as usize).min(s.words.len())
            })
            .collect()
    }
    /// Still beaming words already read. The answer waits for this so the animation is
    /// always seen in full, however fast the model replies.
    fn playing(&self) -> bool {
        self.shown()
            .iter()
            .zip(&self.sites)
            .any(|(n, s)| *n < s.words.len())
    }
}
pub struct Ask {
    label: String,
    sudo: bool,
    reply: oneshot::Sender<Option<String>>,
    password: String,
    /// Lines the wrapped label takes, lines visible at once, and how far it is scrolled.
    /// Filled in while drawing, so the keyboard handler knows when the whole command was seen.
    lines: std::cell::Cell<u16>,
    shown: std::cell::Cell<u16>,
    scroll: std::cell::Cell<u16>,
}
pub enum Screen {
    /// First run: scan, welcome, choose and name a twyn.
    Onboard,
    Settings,
    /// The user's own page every twyn reads.
    Me,
    Home {
        selected: usize,
        confirm_delete: bool,
    },
    Chat(usize),
    /// Browse, download, test and remove models. `back` is the chat to return to.
    Models {
        selected: usize,
        back: Option<usize>,
        confirm_delete: bool,
    },
}
/// A model download started from the Models screen.
pub struct Download {
    id: String,
    label: String,
    progress: mpsc::UnboundedReceiver<download::Step>,
    percent: Option<u64>,
    task: JoinHandle<Result<()>>,
    /// Test it on this computer once it's downloaded.
    then_test: bool,
}
/// An on-device model test in progress.
pub struct BenchRun {
    id: String,
    progress: mpsc::UnboundedReceiver<usize>,
    done: usize,
    task: JoinHandle<checks::Bench>,
}
/// One line on the Models screen: a tested catalog model, or a model file the user added.
pub struct ModelRow {
    pub id: String,
    pub label: String,
    pub bytes: u64,
    pub score: Option<f64>,
    pub catalog: Option<models::CatalogModel>,
    pub installed: bool,
    pub fits: bool,
    pub recommended: bool,
}
/// Getting the engine ready: download what's missing, load the model, warm it up.
pub struct Setup {
    /// Which model is being prepared, for display.
    model: String,
    stage: String,
    progress: mpsc::UnboundedReceiver<download::Step>,
    percent: Option<u64>,
    /// The running engine, plus this machine's measured prompt-reading speed.
    task: JoinHandle<Result<(engine::Server, Option<f64>)>>,
}
/// Everything the debug panel shows that isn't already elsewhere in App.
#[derive(Default)]
pub struct Debug {
    telemetry: telemetry::Samples,
    help: bool,
    offset: u16,
    open: bool,
    /// Timings from the engine for the most recent request.
    last: Option<Value>,
    last_ttft: Option<Duration>,
    log: VecDeque<String>,
    requests: u32,
    errors: u32,
}
pub struct App {
    onboard: Option<onboard::Onboard>,
    settings: settings::State,
    me: Option<tui_textarea::TextArea<'static>>,
    /// The Me page was opened from Settings, so closing it goes back there.
    me_from_settings: bool,
    /// A new chat is waiting for the twyn's greeting.
    greet_pending: bool,
    routines: routines::Panel,
    db: Connection,
    chats: Vec<Chat>,
    screen: Screen,
    /// The model Twyn runs. One at a time, so a small machine never holds two.
    model: String,
    /// Installed models, best for this machine first.
    models: Vec<models::Installed>,
    run: Option<Run>,
    status: String,
    scroll: u16,
    sudo_password: Option<String>,
    hw: hardware::Hardware,
    engine: Option<engine::Server>,
    setup: Option<Setup>,
    debug: Debug,
    sys: sysinfo::System,
    download: Option<Download>,
    bench: Option<BenchRun>,
    /// Test this model as soon as it has loaded.
    test_after_load: Option<String>,
    /// On-device test results, by model id.
    benches: HashMap<String, checks::Bench>,
    /// A message for the Models screen.
    note: String,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn load(db: Connection) -> Result<App> {
    routines::init(&db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat(id INTEGER PRIMARY KEY, title TEXT DEFAULT 'New chat', draft TEXT DEFAULT '', model TEXT DEFAULT '');
         CREATE TABLE IF NOT EXISTS turn(chat INTEGER, q TEXT, a TEXT);
         CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT);",
    )?;
    // Older databases lack the activity time.
    let has_updated: bool = db
        .prepare("SELECT 1 FROM pragma_table_info('chat') WHERE name='updated'")?
        .exists([])?;
    if !has_updated {
        db.execute_batch("ALTER TABLE chat ADD COLUMN updated INTEGER DEFAULT 0")?;
    }
    // Long chats keep a running summary of their older part, and how many turns it covers.
    let has_summary: bool = db
        .prepare("SELECT 1 FROM pragma_table_info('chat') WHERE name='summary'")?
        .exists([])?;
    if !has_summary {
        db.execute_batch(
            "ALTER TABLE chat ADD COLUMN summary TEXT DEFAULT '';
             ALTER TABLE chat ADD COLUMN summary_upto INTEGER DEFAULT 0;",
        )?;
    }
    // Chats that never got a message are clutter.
    // (A greeting from the twyn alone doesn't count as a conversation.)
    db.execute_batch(
        "DELETE FROM chat WHERE draft='' AND id NOT IN (SELECT chat FROM turn WHERE q != '');
         DELETE FROM turn WHERE chat NOT IN (SELECT id FROM chat);",
    )?;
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
        chat.turns = db
            .prepare("SELECT q, a FROM turn WHERE chat=? ORDER BY rowid")?
            .query_map([chat.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    }
    let get = |k: &str| -> Option<String> {
        db.query_row("SELECT v FROM kv WHERE k=?", [k], |r| r.get(0))
            .ok()
    };
    let hw = hardware::Hardware::detect();
    let onboard = get("intro_seen")
        .is_none()
        .then(|| onboard::Onboard::new(&hw));
    let screen = if onboard.is_some() {
        Screen::Onboard
    } else {
        Screen::Home {
            selected: 0,
            confirm_delete: false,
        }
    };
    ui::set_theme(&get("theme").unwrap_or_default());
    let model = get("model").unwrap_or_default();
    let benches = db
        .prepare("SELECT k, v FROM kv WHERE k LIKE 'bench:%'")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .flatten()
        .filter_map(|(k, v)| {
            Some((
                k.strip_prefix("bench:")?.to_string(),
                serde_json::from_str(&v).ok()?,
            ))
        })
        .collect();
    Ok(App {
        onboard,
        settings: Default::default(),
        me: None,
        me_from_settings: false,
        greet_pending: false,
        routines: Default::default(),
        db,
        chats,
        screen,
        model,
        models: vec![],
        run: None,
        status: String::new(),
        scroll: 0,
        sudo_password: None,
        hw,
        engine: None,
        setup: None,
        debug: Debug::default(),
        sys: sysinfo::System::new(),
        download: None,
        bench: None,
        test_after_load: None,
        benches,
        note: String::new(),
    })
}

impl App {
    fn set(&self, k: &str, v: &str) -> Result<()> {
        self.db
            .execute("INSERT OR REPLACE INTO kv VALUES(?, ?)", params![k, v])?;
        Ok(())
    }
    fn current(&self) -> Option<usize> {
        match self.screen {
            Screen::Chat(i) => Some(i),
            _ => None,
        }
    }
    fn persist_draft(&self) -> Result<()> {
        if let Some(i) = self.current() {
            let c = &self.chats[i];
            self.db
                .execute("UPDATE chat SET draft=? WHERE id=?", params![c.draft, c.id])?;
        }
        Ok(())
    }
    /// A fresh chat where the twyn speaks first.
    fn new_chat_greeted(&mut self) -> Result<()> {
        self.new_chat()?;
        self.greet_pending = true;
        Ok(())
    }
    fn new_chat(&mut self) -> Result<()> {
        self.db
            .execute("INSERT INTO chat(updated) VALUES(?)", [now()])?;
        let chat = Chat {
            id: self.db.last_insert_rowid(),
            title: "New chat".into(),
            draft: String::new(),
            updated: now(),
            turns: vec![],
        };
        self.chats.insert(0, chat);
        self.open(0);
        Ok(())
    }
    fn open(&mut self, i: usize) {
        self.screen = Screen::Chat(i);
        self.scroll = 0;
    }
    /// Back to home. A chat with nothing in it is removed rather than left as clutter.
    fn open_settings(&mut self) {
        self.settings = Default::default();
        self.screen = Screen::Settings;
    }

    fn open_me(&mut self) {
        self.me_from_settings = matches!(self.screen, Screen::Settings);
        self.me = Some(settings::open_me());
        self.screen = Screen::Me;
    }

    fn open_models(&mut self, back: Option<usize>) {
        let selected = self
            .model_rows()
            .iter()
            .position(|r| r.id == self.model)
            .unwrap_or(0);
        self.note.clear();
        self.screen = Screen::Models {
            selected,
            back,
            confirm_delete: false,
        };
    }

    /// The twyn is named and awake: save who it is and land on the home screen.
    fn finish_onboarding(&mut self) -> Result<()> {
        let Some(ob) = self.onboard.take() else {
            return Ok(());
        };
        persona::set_name(&self.model, &ob.name)?;
        self.set("model", &self.model)?;
        self.set("intro_seen", "1")?;
        self.screen = Screen::Home {
            selected: 0,
            confirm_delete: false,
        };
        Ok(())
    }

    /// Chat commands: /home, /settings, /me, /models, /new.
    fn command(&mut self, i: usize) -> Result<()> {
        let cmd = self.chats[i].draft.trim().to_lowercase();
        let known = ["/home", "/settings", "/me", "/models", "/new"];
        if !known.contains(&cmd.as_str()) {
            self.status = format!("Commands: {}", known.join(" "));
            return Ok(());
        }
        self.chats[i].draft.clear();
        self.persist_draft()?;
        self.status.clear();
        match cmd.as_str() {
            "/settings" => {
                self.go_home()?;
                self.open_settings();
            }
            "/me" => {
                self.go_home()?;
                self.open_me();
            }
            "/models" => self.open_models(Some(i)),
            "/new" => {
                self.go_home()?;
                self.new_chat_greeted()?;
            }
            _ => self.go_home()?,
        }
        Ok(())
    }

    fn go_home(&mut self) -> Result<()> {
        self.debug.open = false;
        if let Some(i) = self.current() {
            let c = &self.chats[i];
            if c.turns.iter().all(|(q, _)| q.is_empty()) && c.draft.trim().is_empty() {
                self.db.execute("DELETE FROM turn WHERE chat=?", [c.id])?;
                self.db.execute("DELETE FROM chat WHERE id=?", [c.id])?;
                self.chats.remove(i);
            }
        }
        self.screen = Screen::Home {
            selected: 0,
            confirm_delete: false,
        };
        Ok(())
    }
    fn delete_chat(&mut self, i: usize) -> Result<()> {
        let id = self.chats[i].id;
        self.db.execute("DELETE FROM turn WHERE chat=?", [id])?;
        self.db.execute("DELETE FROM chat WHERE id=?", [id])?;
        self.chats.remove(i);
        Ok(())
    }

    pub fn model_rows(&self) -> Vec<ModelRow> {
        let budget = self.hw.model_budget_gb();
        let best = models::recommend(&self.hw).id;
        let mut rows: Vec<ModelRow> = models::catalog()
            .into_iter()
            .map(|m| ModelRow {
                id: m.id.clone(),
                label: m.label.clone(),
                bytes: m.bytes,
                score: m.tool_score,
                installed: self.models.iter().any(|i| i.name == m.id),
                fits: models::needed_gb(m.bytes) <= budget,
                recommended: m.id == best,
                catalog: Some(m),
            })
            .collect();
        rows.sort_by_key(|r| r.bytes);
        // Models other apps already serve on this computer.
        for f in servers::found() {
            rows.push(ModelRow {
                id: f.id.clone(),
                label: format!("{} · {}", f.api_model, f.app),
                bytes: f.bytes,
                score: None,
                catalog: None,
                installed: true,
                fits: true,
                recommended: false,
            });
        }
        // Model files the user added themselves.
        for m in &self.models {
            if !rows.iter().any(|r| r.id == m.name) {
                rows.push(ModelRow {
                    id: m.name.clone(),
                    label: m.name.clone(),
                    bytes: m.bytes,
                    score: None,
                    catalog: None,
                    installed: true,
                    fits: models::needed_gb(m.bytes) <= budget,
                    recommended: false,
                });
            }
        }
        rows
    }
    fn use_model(&mut self, http: &reqwest::Client, id: &str) -> Result<()> {
        if self.model != id {
            self.model = id.to_string();
            self.set("model", id)?;
        }
        self.ensure_engine(http);
        Ok(())
    }
    fn start_download(&mut self, http: &reqwest::Client, m: models::CatalogModel, then_test: bool) {
        let (tx, progress) = mpsc::unbounded_channel();
        let h = http.clone();
        let (id, label) = (m.id.clone(), m.label.clone());
        let task = tokio::spawn(async move { models::download(&h, &m, &tx).await });
        self.download = Some(Download {
            id,
            label,
            progress,
            percent: None,
            task,
            then_test,
        });
    }
    /// Load the model if needed, then run the on-device test once it's ready.
    fn start_test(&mut self, http: &reqwest::Client, id: &str) -> Result<()> {
        self.test_after_load = Some(id.to_string());
        self.use_model(http, id)
    }
    fn remove_model(&mut self, id: &str) -> Result<()> {
        if let Some(m) = self.models.iter().find(|m| m.name == id) {
            for f in &m.files {
                std::fs::remove_file(f)?;
            }
            models::prune_helpers();
        }
        self.models = models::rank(&self.hw, &models::installed());
        Ok(())
    }
    async fn poll_models(&mut self, http: &reqwest::Client) -> Result<()> {
        if let Some(d) = &mut self.download {
            while let Ok(step) = d.progress.try_recv() {
                if let Some(p) = (step.done * 100).checked_div(step.total) {
                    d.percent = Some(p);
                }
            }
            if d.task.is_finished() {
                let d = self.download.take().unwrap();
                match d.task.await {
                    Ok(Ok(())) => {
                        self.models = models::rank(&self.hw, &models::installed());
                        self.note = format!("{} downloaded", d.label);
                        if d.then_test {
                            self.start_test(http, &d.id)?;
                        } else if self.run.is_none()
                            && self.bench.is_none()
                            && self.setup.is_none()
                            && matches!(self.screen, Screen::Models{selected,..} if self.model_rows().get(selected).is_some_and(|row|row.id==d.id))
                        {
                            self.use_model(http, &d.id)?;
                        } else {
                            self.note = format!(
                                "{} installed · select it and press Enter to switch",
                                d.label
                            );
                        }
                    }
                    Ok(Err(e)) => {
                        log_error(&e);
                        self.note = format!("{e:#}");
                    }
                    Err(e) => self.note = format!("Download crashed: {e}"),
                }
            }
        }
        // Start a waiting test once its model is loaded and nothing else is running.
        if self.bench.is_none()
            && self.run.is_none()
            && self.test_after_load.as_deref() == Some(self.model.as_str())
            && self.ready()
        {
            let id = self.test_after_load.take().unwrap();
            let e = self.engine.as_ref().unwrap();
            let at = e.endpoint();
            let (tx, progress) = mpsc::unbounded_channel();
            let task = tokio::spawn(checks::bench(http.clone(), at, tx));
            self.bench = Some(BenchRun {
                id,
                progress,
                done: 0,
                task,
            });
        }
        if let Some(b) = &mut self.bench {
            while let Ok(n) = b.progress.try_recv() {
                b.done = n;
            }
            if b.task.is_finished() {
                let b = self.bench.take().unwrap();
                if let Ok(result) = b.task.await {
                    self.set(&format!("bench:{}", b.id), &serde_json::to_string(&result)?)?;
                    self.note = format!(
                        "Tested {}: {}/{} tasks, {:.1} tok/s",
                        b.id, result.passed, result.total, result.gen_tps
                    );
                    self.benches.insert(b.id, result);
                }
            }
        }
        Ok(())
    }

    /// Rescan models on disk and make sure the chosen model is running.
    fn refresh(&mut self, http: &reqwest::Client) {
        self.models = models::rank(&self.hw, &models::installed());
        if !self.models.iter().any(|m| m.name == self.model) && servers::get(&self.model).is_none()
        {
            self.model = self
                .models
                .first()
                .map(|m| m.name.clone())
                .unwrap_or_default();
        }
        if self.onboard.is_none() {
            self.ensure_engine(http);
        }
    }
    fn ready(&mut self) -> bool {
        let want = self.model.clone();
        self.engine
            .as_mut()
            .is_some_and(|e| e.model == want && e.alive())
    }
    /// Start (or restart) the engine with the chosen model, downloading whatever is missing.
    fn ensure_engine(&mut self, http: &reqwest::Client) {
        if self.setup.is_some() || self.ready() {
            return;
        }
        // Stop the old model before loading another.
        self.engine = None;
        // A model another app already serves: just connect to it.
        if let Some(f) = servers::get(&self.model) {
            persona::set_active(&f.id);
            self.engine = Some(engine::Server::external(
                &f.url,
                &f.api_model,
                &f.id,
                f.app,
                f.context,
            ));
            self.status.clear();
            self.start_run(http.clone());
            return;
        }
        let local = self.models.iter().find(|m| m.name == self.model).cloned();
        let pick = models::catalog()
            .into_iter()
            .find(|m| m.id == self.model)
            .unwrap_or_else(|| models::recommend(&self.hw));
        let model_label = local.as_ref().map_or(pick.label.clone(), |m| {
            models::catalog()
                .into_iter()
                .find(|c| c.id == m.name)
                .map_or(m.name.clone(), |c| c.label)
        });
        // This machine's last measured reading speed makes the warm-up estimate honest.
        let tps: f64 = self
            .db
            .query_row("SELECT v FROM kv WHERE k='prompt_tps'", [], |r| {
                r.get::<_, String>(0)
            })
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(40.0);
        let (tx, progress) = mpsc::unbounded_channel();
        let (http, hw) = (http.clone(), self.hw.clone());
        let task = tokio::spawn(async move {
            let model = match local {
                Some(m) => m,
                None => {
                    models::download(&http, &pick, &tx).await?;
                    models::installed()
                        .into_iter()
                        .find(|m| m.name == pick.id)
                        .context("Downloaded model is missing")?
                }
            };
            persona::set_active(&model.name);
            models::ensure_draft(&http, &model.name, &tx).await;
            let draft = models::draft(&model.name);
            let server =
                engine::Server::start(&http, &model.path, &model.name, draft, &hw, &tx).await?;
            let at = server.endpoint();
            let measured = local::warm_up(&http, &at, tps, &tx).await;
            Ok((server, measured))
        });
        self.status.clear();
        self.setup = Some(Setup {
            model: model_label,
            stage: "Starting".into(),
            progress,
            percent: None,
            task,
        });
    }
    /// Track setup progress, and restart the engine if it ever dies.
    async fn poll_engine(&mut self, http: &reqwest::Client) -> Result<()> {
        let Some(s) = &mut self.setup else {
            if self.engine.as_mut().is_some_and(|e| !e.alive()) {
                log_error(&anyhow::anyhow!(
                    "AI engine stopped unexpectedly; restarting"
                ));
                self.debug.errors += 1;
                self.ensure_engine(http);
            }
            return Ok(());
        };
        while let Ok(step) = s.progress.try_recv() {
            if step.stage != s.stage {
                s.stage = step.stage.to_string();
            }
            if let Some(p) = (step.done * 100).checked_div(step.total) {
                s.percent = Some(p);
            }
        }
        if !s.task.is_finished() {
            return Ok(());
        }
        let s = self.setup.take().unwrap();
        match s.task.await {
            Ok(Ok((server, measured))) => {
                if let Some(tps) = measured {
                    self.set("prompt_tps", &format!("{tps:.1}"))?;
                }
                self.model = server.model.clone();
                self.set("model", &self.model)?;
                self.engine = Some(server);
                self.models = models::rank(&self.hw, &models::installed());
                self.status.clear();
                // A message sent during loading goes out now.
                self.start_run(http.clone());
            }
            Ok(Err(e)) => {
                // Give a queued message back so nothing typed is lost.
                if self.run.as_ref().is_some_and(|r| r.task.is_none()) {
                    self.run = None;
                }
                self.debug.errors += 1;
                log_error(&e);
                self.status = format!("{e:#} · Ctrl+R to retry");
            }
            Err(e) => self.status = format!("Setup crashed: {e} · Ctrl+R to retry"),
        }
        Ok(())
    }
    /// Show the message as sent right away. If the model is still loading, it waits in line
    /// and goes out the moment the model is ready.
    fn send(&mut self, http: reqwest::Client) {
        self.queue(http, false)
    }
    /// Let the twyn speak first in a fresh chat, as soon as the model is ready.
    fn greet(&mut self, http: reqwest::Client) {
        self.queue(http, true)
    }
    fn queue(&mut self, http: reqwest::Client, opener: bool) {
        let Some(i) = self.current() else { return };
        if (!opener && self.chats[i].draft.trim().is_empty()) || self.run.is_some() {
            return;
        }
        self.status.clear();
        self.scroll = 0;
        self.run = Some(Run {
            task: None,
            rx: None,
            text: String::new(),
            start: Instant::now(),
            first_token: None,
            pieces: 0,
            ask: None,
            browse: None,
            held: vec![],
            opener,
        });
        if self.ready() {
            self.start_run(http);
        } else {
            self.ensure_engine(&http);
        }
    }
    fn start_run(&mut self, http: reqwest::Client) {
        let Some(i) = self.current() else { return };
        if !self.run.as_ref().is_some_and(|r| r.task.is_none()) || !self.ready() {
            return;
        }
        let e = self.engine.as_ref().unwrap();
        let at = e.endpoint();
        let opener = self.run.as_ref().is_some_and(|r| r.opener);
        let turns = self.chats[i].turns.clone();
        let (memory, _) = self.memory(i);
        let messages = local::context_with(&turns, &self.chats[i].draft, &memory);
        let (tx, rx) = mpsc::unbounded_channel();
        self.debug.requests += 1;
        self.debug.last = None;
        self.debug.last_ttft = None;
        let task = tokio::spawn(async move {
            let res = if opener {
                local::greet(&http, &at, &turns, &memory, &tx).await
            } else {
                local::agent(http, at, messages, &tx).await
            };
            let _ = tx.send(Update::Done(res));
        });
        let run = self.run.as_mut().unwrap();
        run.task = Some(task);
        run.rx = Some(rx);
        run.start = Instant::now();
    }
    /// What chat `i` remembers beyond its recent turns: the model's context size and the
    /// running summary of its older part, plus how many turns that summary covers.
    fn memory(&self, i: usize) -> (local::Memory, usize) {
        let (summary, upto): (String, i64) = self
            .db
            .query_row(
                "SELECT summary, summary_upto FROM chat WHERE id=?",
                [self.chats[i].id],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        r.get(1)?,
                    ))
                },
            )
            .unwrap_or_default();
        let context = self.engine.as_ref().map_or(4096, |e| e.context);
        (local::Memory { context, summary }, upto.max(0) as usize)
    }

    /// When a chat outgrows what the model can hold, fold the turns that no longer fit into its
    /// running summary, in the background, so nothing said earlier is lost.
    fn compact(&self, i: usize) {
        static BUSY: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());
        let Some(e) = &self.engine else { return };
        let c = &self.chats[i];
        let (memory, upto) = self.memory(i);
        let start = local::window_start(&c.turns, &memory, "");
        if start <= upto {
            return;
        }
        // A batch the summarizer can read in one go; the rest folds in on later replies.
        let room = memory.context.max(4096) as usize * 3 / 2;
        let mut used = 0;
        let batch: Vec<(String, String)> = c.turns[upto..start]
            .iter()
            .take_while(|(q, a)| {
                used += q.len() + a.len();
                used <= room
            })
            .cloned()
            .collect();
        let batch = if batch.is_empty() {
            c.turns[upto..upto + 1].to_vec()
        } else {
            batch
        };
        {
            let mut busy = BUSY.lock().unwrap_or_else(|p| p.into_inner());
            if busy.contains(&c.id) {
                return;
            }
            busy.push(c.id);
        }
        let (id, at, covered) = (c.id, e.endpoint(), upto + batch.len());
        tokio::spawn(async move {
            let http = reqwest::Client::new();
            match local::compact(&http, &at, &memory.summary, &batch).await {
                Ok(summary) => {
                    let saved = Connection::open(engine::data_dir().join("chats.sqlite3"))
                        .and_then(|db| {
                            db.execute(
                                "UPDATE chat SET summary=?, summary_upto=? WHERE id=?",
                                params![summary, covered as i64, id],
                            )
                        });
                    if let Err(e) = saved {
                        log_error(&anyhow::anyhow!("saving a chat summary: {e}"));
                    }
                }
                Err(e) => log_error(&e.context("summarizing an older part of the chat")),
            }
            BUSY.lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|c| *c != id);
        });
    }

    fn log(&mut self, line: String) {
        if self.debug.log.len() >= 300 {
            self.debug.log.pop_back();
        }
        self.debug.log.push_front(line);
    }
    fn update(&mut self) -> Result<()> {
        let Some(i) = self.current() else {
            return Ok(());
        };
        let Some(run) = &mut self.run else {
            return Ok(());
        };
        let Some(rx) = run.rx.as_mut() else {
            return Ok(());
        };
        let mut logs = vec![];
        loop {
            // The answer waits while the search animation is still showing words it read,
            // so it is always seen in full. Everything after the held answer keeps its order.
            let playing = run.browse.as_ref().is_some_and(Browse::playing);
            let msg = if !playing && !run.held.is_empty() {
                run.held.remove(0)
            } else {
                let m = match rx.try_recv() {
                    Ok(m) => m,
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    // The worker ended without a Done (it panicked): show an error instead
                    // of leaving the screen saying "thinking" forever.
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        Update::Done(Err(anyhow::anyhow!("The task stopped unexpectedly")))
                    }
                };
                if playing
                    && (!run.held.is_empty() || matches!(m, Update::Text(_) | Update::Done(_)))
                {
                    run.held.push(m);
                    continue;
                }
                m
            };
            match msg {
                Update::Routine(p, reply) => {
                    run.browse = None;
                    self.routines.pending = Some((p, reply));
                    break;
                }
                Update::Activity(a) => {
                    if let Some(b) = run.browse.as_mut() {
                        match a {
                            tools::Activity::Visit { url } => b.visit(&url),
                            tools::Activity::Read { url, title, text } => {
                                b.read(&url, title, &text)
                            }
                        }
                    }
                }
                Update::Text(t) => {
                    // The answer has started: the search animation has done its job.
                    if !t.trim().is_empty() {
                        run.browse = None;
                    }
                    run.first_token.get_or_insert(run.start.elapsed());
                    self.debug.last_ttft = run.first_token;
                    run.pieces += 1;
                    run.text.push_str(&t)
                }
                // Take back the reply being written, but keep the steps that really ran.
                Update::Clear => {
                    let lines: Vec<&str> = run.text.lines().collect();
                    let keep = lines
                        .iter()
                        .rposition(|l| local::is_trail(l))
                        .map_or(0, |i| i + 1);
                    run.text = lines[..keep].iter().map(|l| format!("{l}\n")).collect();
                }
                Update::Stats(t) => {
                    self.debug.last = Some(t);
                    self.debug.last_ttft = run.first_token;
                }
                Update::Log(l) => logs.push(l),
                Update::Step(t) => {
                    if let Some(q) = t
                        .strip_prefix("› Searched: ")
                        .or_else(|| t.strip_prefix("› Opened "))
                    {
                        run.browse = Some(Browse {
                            query: q.to_string(),
                            started: Instant::now(),
                            sites: vec![],
                        });
                    } else if t.starts_with("› ") {
                        run.browse = None;
                    }
                    if !run.text.is_empty() && !run.text.ends_with('\n') {
                        run.text.push('\n')
                    }
                    run.text.push_str(&t);
                    run.text.push('\n')
                }
                Update::Ask { label, sudo, reply } => {
                    // Reuse a password the user already typed this session.
                    let sudo = sudo && self.sudo_password.is_none();
                    run.ask = Some(Ask {
                        label,
                        sudo,
                        reply,
                        password: String::new(),
                        lines: 0.into(),
                        shown: 0.into(),
                        scroll: 0.into(),
                    });
                    break;
                }
                Update::Done(result) => {
                    let failed = result.err().map(|e| {
                        log_error(&e);
                        self.debug.errors += 1;
                        format!("{e:#}").lines().next().unwrap_or("").to_string()
                    });
                    if run.text.trim().is_empty() && run.opener {
                        // The greeting didn't come; the chat simply starts with the user.
                    } else if run.text.trim().is_empty() {
                        // Nothing happened, so give the message back to retry.
                        self.status = match &failed {
                            Some(e) => format!("{e} · message kept, Enter to retry"),
                            None => "Empty reply · message kept, Enter to retry".into(),
                        };
                    } else {
                        // Steps already ran: keep them in the chat even if the run failed.
                        if let Some(e) = &failed {
                            run.text.push_str(&format!("\n! Stopped: {e}"));
                        }
                        let c = &mut self.chats[i];
                        let said = if run.opener {
                            String::new()
                        } else {
                            c.draft.clone()
                        };
                        let tx = self.db.transaction()?;
                        if c.title == "New chat" && !said.is_empty() {
                            c.title = said
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ")
                                .chars()
                                .take(40)
                                .collect();
                        }
                        c.updated = now();
                        if !run.opener {
                            c.draft.clear();
                        }
                        tx.execute(
                            "INSERT INTO turn VALUES(?, ?, ?)",
                            params![c.id, said, run.text],
                        )?;
                        tx.execute(
                            "UPDATE chat SET title=?, draft=?, updated=? WHERE id=?",
                            params![c.title, c.draft, c.updated, c.id],
                        )?;
                        tx.commit()?;
                        // Learn about the user from what they said, in the background.
                        if local::personal(&said)
                            && let Some(e) = &self.engine
                        {
                            let at = e.endpoint();
                            let said = said.clone();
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
                        c.turns.push((said, std::mem::take(&mut run.text)));
                        // Most recent chat first on the home screen.
                        let chat = self.chats.remove(i);
                        self.chats.insert(0, chat);
                        self.compact(0);
                        self.screen = Screen::Chat(0);
                        if let Some(e) = failed {
                            self.status = e;
                        }
                    }
                    self.run = None;
                    break;
                }
            }
        }
        for l in logs {
            self.log(l);
        }
        Ok(())
    }
}

/// Errors go to twyn.log next to the chats, so failures can be diagnosed later.
pub fn log_error(e: &anyhow::Error) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(engine::data_dir().join("twyn.log"))
    {
        let _ = writeln!(f, "{} {e:#}", now());
    }
}

/// Draw one frame as a single update: the terminal shows it all at once and the cursor
/// never flickers across the screen while it's being written.
fn frame(t: &mut ratatui::DefaultTerminal, draw: impl FnOnce(&mut ratatui::Frame)) -> Result<()> {
    use crossterm::{
        cursor::Hide,
        terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate},
    };
    let _ = crossterm::execute!(std::io::stdout(), BeginSynchronizedUpdate, Hide);
    let drawn = t.draw(draw).map(|_| ());
    let _ = crossterm::execute!(std::io::stdout(), EndSynchronizedUpdate);
    Ok(drawn?)
}

async fn run(t: &mut ratatui::DefaultTerminal, mut app: App) -> Result<()> {
    let http = local::client()?;
    app.refresh(&http);
    loop {
        app.update()?;
        app.poll_engine(&http).await?;
        app.poll_models(&http).await?;
        let ep = app
            .engine
            .as_ref()
            .filter(|_| app.run.is_none() && app.bench.is_none())
            .map(|e| e.endpoint());
        if let Err(e) = app.routines.tick(&mut app.db, ep).await {
            log_error(&e);
            app.status = format!("Routines: {e}");
        }
        // A fresh chat opens with the twyn's own greeting, unless the user already wrote.
        if app.greet_pending {
            app.greet_pending = false;
            let fresh = app.current().is_some_and(|i| {
                let c = &app.chats[i];
                c.turns.is_empty() && c.draft.trim().is_empty()
            });
            if fresh && app.run.is_none() {
                app.greet(http.clone());
            }
        }
        if let Some(ob) = &mut app.onboard {
            ob.tick(&app.hw);
            if ob.named && app.ready() {
                app.finish_onboarding()?;
            }
        }
        if app.debug.open {
            app.debug
                .telemetry
                .sample(&mut app.sys, app.engine.as_ref());
        } else {
            app.debug.telemetry = Default::default();
        }
        if let (Screen::Onboard, Some(ob)) = (&app.screen, &app.onboard) {
            let ready = app.engine.as_ref().is_some_and(|e| e.model == app.model);
            let error = if app.setup.is_none() && !ready {
                app.status.as_str()
            } else {
                ""
            };
            let view = onboard::View {
                hw: &app.hw,
                progress: app.setup.as_ref().map(|s| (s.stage.as_str(), s.percent)),
                ready,
                error,
            };
            frame(t, |f| ob.draw(f, &view))?;
        } else {
            frame(t, |f| ui::draw(f, &app))?;
        }
        let busy = app.run.is_some()
            || app.setup.is_some()
            || app.download.is_some()
            || app.bench.is_some()
            || matches!(app.screen, Screen::Onboard);
        let wait = if busy || persona::notice().is_some() {
            Duration::from_millis(40)
        } else {
            ui::next_frame()
                .unwrap_or(Duration::MAX)
                .min(Duration::from_millis(500))
        };
        if !event::poll(wait)? {
            continue;
        }
        let Event::Key(k) = event::read()? else {
            continue;
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(k.code, K::Char('q' | 'c')) {
            break;
        }
        let onboarding = app.onboard.is_some();
        if !onboarding && (app.routines.open || app.routines.pending.is_some()) {
            app.routines.key(&app.db, k.code)?;
            continue;
        }
        if app.debug.help {
            app.debug.help = false;
            continue;
        }
        if k.code == K::F(1) && matches!(app.screen, Screen::Home { .. } | Screen::Chat(_)) {
            app.debug.help = true;
            continue;
        }
        if app.debug.open && app.run.as_ref().is_none_or(|r| r.ask.is_none()) {
            match k.code {
                K::PageUp => {
                    app.debug.offset = app.debug.offset.saturating_sub(6);
                    continue;
                }
                K::PageDown => {
                    app.debug.offset = app.debug.offset.saturating_add(6);
                    continue;
                }
                K::Home => {
                    app.debug.offset = 0;
                    continue;
                }
                K::Esc if app.run.is_none() => {
                    app.debug.open = false;
                    continue;
                }
                _ => {}
            }
        }
        if k.code == K::F(3) && app.run.is_none() && !onboarding {
            app.routines.open = true;
            app.routines.alert.clear();
            app.routines.refresh(&app.db)?;
            continue;
        }
        match k.code {
            K::Char('q' | 'c') if ctrl => break,
            K::Char('d') if ctrl && matches!(app.screen, Screen::Chat(_)) => {
                app.debug.open = !app.debug.open;
                app.debug.offset = 0;
                continue;
            }
            K::Char('r') if ctrl => {
                app.status.clear();
                app.refresh(&http);
                continue;
            }
            K::F(2) if !matches!(app.screen, Screen::Onboard | Screen::Models { .. }) => {
                let back = app.current();
                let selected = app
                    .model_rows()
                    .iter()
                    .position(|r| r.id == app.model)
                    .unwrap_or(0);
                app.note.clear();
                app.screen = Screen::Models {
                    selected,
                    back,
                    confirm_delete: false,
                };
                continue;
            }
            _ => {}
        }
        match app.screen {
            Screen::Onboard => onboard_key(&mut app, &http, k.code)?,
            Screen::Settings => {
                let action = settings::key(&mut app.settings, &app.model, k.code);
                match action {
                    settings::Action::None => {}
                    settings::Action::Home => app.go_home()?,
                    settings::Action::Me => app.open_me(),
                    settings::Action::Theme(name) => {
                        ui::set_theme(name);
                        app.set("theme", name)?;
                    }
                    settings::Action::Models => app.open_models(None),
                    settings::Action::Report => {
                        let (path, copied) = report::send(None);
                        app.settings.note = format!(
                            "Saved {}{}. Send it to github.com/realvitali/twyn-desktop/issues.",
                            path.display(),
                            if copied { " and copied it" } else { "" }
                        );
                    }
                    settings::Action::Feedback => {
                        app.settings.note = match open_feedback() {
                            Ok(()) => "Opened a feedback form in your browser".into(),
                            Err(e) => format!(
                                "Couldn't open a browser ({e}); go to github.com/realvitali/twyn-desktop/issues"
                            ),
                        };
                    }
                    settings::Action::FactoryReset => {
                        app = factory_reset(app)?;
                        app.refresh(&http);
                    }
                }
            }
            Screen::Me => {
                if let Some(t) = &mut app.me
                    && settings::me_key(t, k)?
                {
                    app.me = None;
                    if app.me_from_settings {
                        app.screen = Screen::Settings;
                    } else {
                        app.go_home()?;
                    }
                }
            }
            Screen::Home {
                selected,
                confirm_delete,
            } => home_key(&mut app, k.code, selected, confirm_delete)?,
            Screen::Chat(i) => chat_key(&mut app, &http, k.code, ctrl, i)?,
            Screen::Models {
                selected,
                back,
                confirm_delete,
            } => models_key(&mut app, &http, k.code, selected, back, confirm_delete)?,
        }
    }
    Ok(())
}

/// Home rows: 0 New chat, 1 Me, 2 Settings, then recent chats.
pub const HOME_FIXED: usize = 3;

fn home_key(app: &mut App, key: K, selected: usize, confirm_delete: bool) -> Result<()> {
    let rows = app.chats.len() + HOME_FIXED;
    let mut next = (selected, false);
    match key {
        K::Up => {
            next.0 = if selected == 2 {
                0
            } else {
                selected.saturating_sub(1)
            }
        }
        K::Down => {
            next.0 = if selected == 1 {
                3.min(rows - 1)
            } else {
                (selected + 1).min(rows - 1)
            }
        }
        K::Left if selected == 2 => next.0 = 1,
        K::Right if selected == 1 => next.0 = 2,
        K::Enter if selected == 0 => return app.new_chat_greeted(),
        K::Enter if selected == 1 => {
            app.open_me();
            return Ok(());
        }
        K::Enter if selected == 2 => {
            app.open_settings();
            return Ok(());
        }
        K::Enter => {
            app.open(selected - HOME_FIXED);
            return Ok(());
        }
        K::Delete | K::Backspace if selected >= HOME_FIXED => {
            if confirm_delete {
                app.delete_chat(selected - HOME_FIXED)?;
                next.0 = selected.min(app.chats.len() + HOME_FIXED - 1);
            } else {
                next.1 = true;
            }
        }
        // Typing anything starts a new chat with it.
        K::Char(ch) if !ch.is_control() => {
            app.new_chat()?;
            app.chats[0].draft.push(ch);
            return Ok(());
        }
        _ => {}
    }
    app.screen = Screen::Home {
        selected: next.0,
        confirm_delete: next.1,
    };
    Ok(())
}

/// Keys during first run.
fn onboard_key(app: &mut App, http: &reqwest::Client, key: K) -> Result<()> {
    let Some(ob) = &mut app.onboard else {
        return Ok(());
    };
    match ob.key(key, &app.hw) {
        onboard::Action::None => {}
        onboard::Action::Start(m) => {
            let m = *m;
            // Picking another twyn cancels a download already under way; it resumes later.
            if app.model != m.id
                && let Some(s) = app.setup.take()
            {
                s.task.abort();
            }
            app.model = m.id;
            app.status.clear();
            app.ensure_engine(http);
        }
        onboard::Action::Cancel => {
            if let Some(s) = app.setup.take() {
                s.task.abort();
            }
            app.status.clear();
        }
        onboard::Action::Named => {
            if app.ready() {
                app.finish_onboarding()?;
            }
        }
        onboard::Action::Retry => {
            if app.setup.is_none() && !app.ready() {
                app.status.clear();
                app.ensure_engine(http);
            }
        }
        // The full list, still inside onboarding: Esc comes back, a pick goes on to naming.
        onboard::Action::Manual => app.open_models(None),
    }
    Ok(())
}

/// Erase everything Twyn keeps (and only that), then start over as a brand-new user.
/// Open a new GitHub issue in the browser, with the version filled in.
fn open_feedback() -> Result<()> {
    let title = format!("Twyn {} feedback", changelog::VERSION);
    let body = format!(
        "What broke, or what you'd like to see:\n\n\n\n--\nTwyn {} on {}\n(Please leave out anything private.)",
        changelog::VERSION,
        std::env::consts::OS
    );
    let url = format!(
        "https://github.com/realvitali/twyn-desktop/issues/new?title={}&body={}",
        percent(&title),
        percent(&body)
    );
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(&url);
        c
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c.arg(&url);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&url);
        c
    };
    let status = cmd
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("no browser launcher found")?;
    anyhow::ensure!(
        status.success(),
        "the browser launcher exited with {status}"
    );
    Ok(())
}

/// Percent-encode a query value in a link.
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

fn factory_reset(mut app: App) -> Result<App> {
    if let Some(r) = app.run.take()
        && let Some(t) = r.task
    {
        t.abort();
    }
    if let Some(s) = app.setup.take() {
        s.task.abort();
    }
    if let Some(d) = app.download.take() {
        d.task.abort();
    }
    // Stops the engine (it's killed when dropped) and closes the database.
    drop(app);
    // Only what Twyn itself creates: its data folder can be moved (TWYN_HOME), so anything
    // else in it is someone else's. The installed program itself stays; it's running.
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
    // On Windows the Desktop and Start menu shortcuts are Twyn's too.
    install::remove_shortcuts();
    load(prepare_data_dir()?)
}

/// Everything Twyn keeps in its data folder, for factory reset to erase.
const TWYN_FILES: &[&str] = &[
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
];

/// Create Twyn's private data folder and its sudo helper, and open the database.
fn prepare_data_dir() -> Result<Connection> {
    let root = engine::data_dir();
    std::fs::create_dir_all(&root).context("Can't create Twyn's data folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        // Helper that hands sudo the password typed in Twyn, without it touching the terminal.
        let askpass = tools::askpass_path();
        std::fs::write(&askpass, "#!/bin/sh\nprintf '%s\\n' \"$TWYN_SUDO_PW\"\n")?;
        std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700))?;
    }
    let db = Connection::open(root.join("chats.sqlite3"))?;
    // Overwrite deleted rows so a removed chat can't be read back out of the file.
    db.execute_batch("PRAGMA secure_delete = ON;")?;
    Ok(db)
}

fn models_key(
    app: &mut App,
    http: &reqwest::Client,
    key: K,
    selected: usize,
    back: Option<usize>,
    confirm: bool,
) -> Result<()> {
    let rows = app.model_rows();
    let Some(row) = rows.get(selected) else {
        app.screen = Screen::Models {
            selected: 0,
            back,
            confirm_delete: false,
        };
        return Ok(());
    };
    let busy = app.run.is_some() || app.bench.is_some();
    let test = matches!(key, K::Char('t' | 'T'));
    let mut next = (selected, false);
    // Picking manually during onboarding: back to the three twyns, or on to naming.
    if app.onboard.is_some() {
        match key {
            K::Esc => {
                app.screen = Screen::Onboard;
                return Ok(());
            }
            K::Enter => {
                match row.catalog.clone() {
                    Some(m) => {
                        if app.model != m.id
                            && let Some(s) = app.setup.take()
                        {
                            s.task.abort();
                        }
                        app.model = m.id.clone();
                        app.status.clear();
                        if let Some(ob) = &mut app.onboard {
                            ob.pick(m);
                        }
                        app.screen = Screen::Onboard;
                        app.ensure_engine(http);
                    }
                    None => {
                        app.note =
                            "Pick one of Twyn's models for now; you can add your own later".into()
                    }
                }
                return Ok(());
            }
            _ => {}
        }
    }
    match key {
        K::Esc => {
            app.screen = match back {
                Some(i) => Screen::Chat(i),
                None => Screen::Home {
                    selected: 0,
                    confirm_delete: false,
                },
            };
            return Ok(());
        }
        K::Up => next.0 = selected.saturating_sub(1),
        K::Down => next.0 = (selected + 1).min(rows.len() - 1),
        K::Char('c' | 'C') if app.download.is_some() => {
            if let Some(d) = app.download.take() {
                d.task.abort();
                app.note = format!(
                    "Stopped downloading {}. It picks up where it left off next time",
                    d.label
                );
            }
        }
        K::Enter | K::Char('t' | 'T') if busy => {
            app.note = "Wait for the current answer or test to finish".into()
        }
        K::Enter | K::Char('t' | 'T') if !row.installed => {
            if app.download.is_some() {
                app.note = "One download at a time".into();
            } else if let Some(m) = row.catalog.clone() {
                app.note = if row.fits {
                    String::new()
                } else {
                    format!("{} is probably too big for this computer", row.label)
                };
                app.start_download(http, m, test);
            }
        }
        K::Enter => {
            app.use_model(http, &row.id)?;
            app.note = format!("Using {}", row.label);
        }
        K::Char('t' | 'T') => app.start_test(http, &row.id)?,
        K::Delete | K::Backspace if row.installed => {
            if row.id == app.model {
                app.note = "That model is in use. Switch to another one first".into()
            } else if confirm {
                app.remove_model(&row.id)?;
                app.note = format!("Removed {}", row.label);
            } else {
                next.1 = true;
            }
        }
        _ => {}
    }
    app.screen = Screen::Models {
        selected: next.0,
        back,
        confirm_delete: next.1,
    };
    Ok(())
}

fn chat_key(app: &mut App, http: &reqwest::Client, key: K, ctrl: bool, i: usize) -> Result<()> {
    if let Some(r) = &mut app.run {
        if let Some(ask) = &mut r.ask {
            match key {
                K::Down | K::PageDown | K::Up | K::PageUp => {
                    // Scroll through the whole command before approving it.
                    let page = ask.shown.get().max(1);
                    let total = ask.lines.get().max(1);
                    let last = total.saturating_sub(page);
                    let cur = ask.scroll.get();
                    let next = match key {
                        K::Down => cur.saturating_add(1),
                        K::PageDown => cur.saturating_add(page),
                        K::Up => cur.saturating_sub(1),
                        _ => cur.saturating_sub(page),
                    };
                    ask.scroll.set(next.min(last));
                }
                K::Enter => {
                    let page = ask.shown.get().max(1);
                    let total = ask.lines.get().max(1);
                    let cur = ask.scroll.get();
                    if cur + page < total {
                        // More of the command to see first.
                        ask.scroll.set((cur + page).min(total.saturating_sub(page)));
                        return Ok(());
                    }
                    let ask = r.ask.take().unwrap();
                    let pw = if ask.sudo {
                        app.sudo_password = Some(ask.password.clone());
                        ask.password
                    } else {
                        app.sudo_password.clone().unwrap_or_default()
                    };
                    let _ = ask.reply.send(Some(pw));
                }
                K::Esc => {
                    let _ = r.ask.take().unwrap().reply.send(None);
                }
                K::Backspace if ask.sudo => {
                    ask.password.pop();
                }
                K::Char(ch) if ask.sudo && !ctrl => ask.password.push(ch),
                _ => {}
            }
        } else if key == K::Esc {
            if let Some(t) = &r.task {
                t.abort();
            }
            let ran = !r.text.trim().is_empty();
            app.run = None;
            app.status = if ran {
                "Stopped · steps so far are not saved; your message is kept".into()
            } else {
                "Stopped · your message is kept".into()
            }
        }
        return Ok(());
    }
    match key {
        K::Esc => return app.go_home(),
        K::Char('n') if ctrl => {
            app.go_home()?;
            return app.new_chat_greeted();
        }
        K::PageUp | K::Up => app.scroll = app.scroll.saturating_add(3),
        K::PageDown | K::Down => app.scroll = app.scroll.saturating_sub(3),
        K::Enter if app.chats[i].draft.trim_start().starts_with('/') => {
            return app.command(i);
        }
        K::Enter => app.send(http.clone()),
        K::Backspace => {
            app.chats[i].draft.pop();
        }
        K::Char('u') if ctrl => app.chats[i].draft.clear(),
        K::Char(ch)
            if !ctrl && !ch.is_control() && app.chats[i].draft.len() + ch.len_utf8() <= 4000 =>
        {
            app.chats[i].draft.push(ch)
        }
        _ => return Ok(()),
    }
    app.persist_draft()
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    report::install_crash_handler();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "twyn {}\n\nA local AI assistant for your terminal.\n\nusage:\n  twyn                        open the app\n  twyn ask [--yes] [QUESTION] ask from a script or a pipe\n  twyn report                 save a problem report\n  twyn --version              print the version\n  twyn --help                 this text\n\nEnvironment:\n  TWYN_HOME        keep Twyn's data somewhere else\n  TWYN_CONTEXT     limit how much conversation it holds (tokens)\n  TWYN_ENGINE      force an engine: cuda13, cuda12, gpu or cpu\n  TWYN_NO_INSTALL  Windows: run without installing",
            changelog::VERSION
        );
        return Ok(());
    }
    // Before anything else: no install, data folder, scan or download just to print this.
    if args.get(1).is_some_and(|a| a == "--version" || a == "-V") {
        println!("twyn {}", changelog::VERSION);
        return Ok(());
    }
    // Windows: install on first double-click and reopen in Windows Terminal.
    if install::setup(&args) {
        return Ok(());
    }
    if args.get(1).is_some_and(|a| a == "report") {
        let (path, copied) = report::send(None);
        println!("{}", report::text(None));
        println!(
            "Saved to {}{}",
            path.display(),
            if copied { " and copied." } else { "." }
        );
        return Ok(());
    }
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if args.iter().any(|a| a == "--themes") {
        for t in ui::THEMES {
            println!("{}", t.name);
        }
        return Ok(());
    }
    if std::env::args().any(|a| a == "--hardware") {
        let hw = hardware::Hardware::detect();
        let pick = models::recommend(&hw);
        println!(
            "{}\nModel budget: {:.1} GB\nEngine: {}\nRecommended: {} ({:.1} GB download)",
            hw.summary(),
            hw.model_budget_gb(),
            if engine::uses_gpu(&hw) { "GPU" } else { "CPU" },
            pick.label,
            pick.bytes as f64 / hardware::GB
        );
        return Ok(());
    }
    let db = prepare_data_dir()?;
    if args.get(1).is_some_and(|a| a == "ask") {
        drop(db);
        return cli::ask(&args[2..]).await;
    }
    // One window at a time, so two copies don't each start an engine for the same model.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(engine::data_dir().join("twyn.lock"))?;
    if fs2::FileExt::try_lock_exclusive(&lock).is_err() {
        println!("Twyn is already open in another window. Close it first.");
        return Ok(());
    }
    if let Some(theme) = value("--theme") {
        db.execute_batch("CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT)")?;
        db.execute("INSERT OR REPLACE INTO kv VALUES('theme', ?)", [&theme])?;
    }
    // Models the user already runs elsewhere (TabbyAPI, Ollama, LM Studio) can be used as is.
    servers::detect(&local::client()?).await;
    let mut app = load(db)?;
    if args.iter().any(|a| a == "--debug") && app.onboard.is_none() {
        app.new_chat()?;
        app.debug.open = true;
    }
    let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::SetTitle("Twyn"));
    let mut t = ratatui::init();
    let result = run(&mut t, app).await;
    ratatui::restore();
    if let Err(e) = &result {
        log_error(e);
        let (path, copied) = report::send(Some(&format!("{e:#}")));
        report::explain(
            &format!("Twyn stopped because of an error: {e}"),
            &path,
            copied,
        );
    }
    result
}
