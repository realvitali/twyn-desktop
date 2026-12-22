mod cli;
mod input;
mod install;
mod onboard;
mod panel;
mod settings;
mod telemetry;
mod ui;
use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode as K, KeyEventKind, KeyModifiers};
use local::Update;
use rusqlite::Connection;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use twyn::{
    changelog, checks, download, engine, hardware, intro, local, lockdown, log_error, models, now,
    persona, report, sensors, servers, store, tools, update,
};

use store::Chat;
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
    reply: oneshot::Sender<bool>,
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
    task: JoinHandle<Result<engine::Prepared>>,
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
/// Looking for, downloading and installing a new version of Twyn.
#[derive(Default)]
pub enum Updates {
    #[default]
    Idle,
    /// `asked` when the user asked for it (an automatic check stays quiet unless it finds one).
    Checking {
        task: JoinHandle<Result<Option<update::Release>>>,
        asked: bool,
    },
    UpToDate,
    Available(update::Release),
    Installing {
        version: String,
        progress: mpsc::UnboundedReceiver<download::Step>,
        percent: Option<u64>,
        task: JoinHandle<Result<std::path::PathBuf>>,
    },
    /// Installed this version; it runs from the next start.
    Installed(String),
    Failed(String),
}
impl Updates {
    /// The newer version waiting to be installed, if any.
    pub fn waiting(&self) -> Option<&str> {
        match self {
            Updates::Available(r) => Some(&r.version),
            _ => None,
        }
    }
}
pub struct App {
    locked: bool,
    onboard: Option<onboard::Onboard>,
    settings: settings::State,
    me: Option<tui_textarea::TextArea<'static>>,
    /// The Me page was opened from Settings, so closing it goes back there.
    me_from_settings: bool,
    /// A new chat is waiting for the twyn's greeting.
    greet_pending: bool,
    routines: panel::Panel,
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
    /// How much of the open draft is after the cursor, in bytes.
    after: usize,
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
    updates: Updates,
    /// Automatic update checks are on.
    auto_update: bool,
}

fn load(db: Connection) -> Result<App> {
    store::tidy(&db)?;
    let chats = store::chats(&db)?;
    let get = |k: &str| store::get(&db, k);
    let hw = hardware::Hardware::detect();
    let locked = lockdown::enabled();
    let onboard = (!locked && get("intro_seen").is_none()).then(|| onboard::Onboard::new(&hw));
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
    tools::load_auto(&db, &model);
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
        locked,
        onboard,
        settings: Default::default(),
        me: None,
        me_from_settings: false,
        greet_pending: false,
        routines: Default::default(),
        chats,
        screen,
        model,
        models: vec![],
        run: None,
        status: String::new(),
        scroll: 0,
        after: 0,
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
        updates: Updates::Idle,
        auto_update: update::automatic(&db),
        db,
    })
}

/// An app on an empty data folder, past first run.
#[cfg(test)]
fn test_app() -> App {
    static HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let home = HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("twyn-app-{}", std::process::id()));
        // SAFETY: set once, before any test here opens the data folder.
        unsafe { std::env::set_var("TWYN_HOME", &dir) };
        store::open().unwrap();
        dir
    });
    // Tests run side by side, so each gets a database of its own.
    let db = home.join(format!("{:?}.sqlite3", std::thread::current().id()));
    std::fs::copy(home.join("chats.sqlite3"), &db).unwrap();
    let mut app = load(Connection::open(db).unwrap()).unwrap();
    app.onboard = None;
    app
}

impl App {
    fn set(&self, k: &str, v: &str) -> Result<()> {
        store::set(&self.db, k, v)
    }
    /// Pasted text goes to whatever is being typed in.
    fn paste(&mut self, http: &reqwest::Client, text: &str) -> Result<()> {
        if self.routines.open || self.routines.pending.is_some() || self.debug.help {
            return Ok(());
        }
        if matches!(self.screen, Screen::Home { .. }) {
            self.new_chat()?;
        }
        match self.screen {
            Screen::Chat(i) if self.run.is_none() || self.greeting() => {
                if !input::insert(&mut self.chats[i].draft, &mut self.after, text) {
                    self.status = "That was too long to paste, so its end was left out".into();
                }
                self.persist_draft()?;
            }
            Screen::Me => {
                if let Some(t) = &mut self.me {
                    t.insert_str(text);
                }
            }
            Screen::Onboard => {
                for c in text.chars() {
                    onboard_key(self, http, K::Char(c))?;
                }
            }
            Screen::Settings if self.settings.renaming.is_some() => {
                for c in text.chars() {
                    settings::key(&mut self.settings, &self.model, K::Char(c));
                }
            }
            _ => {}
        }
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
            store::save_draft(&self.db, &self.chats[i])?;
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
        let chat = store::new_chat(&self.db)?;
        self.chats.insert(0, chat);
        self.open(0);
        Ok(())
    }
    fn open(&mut self, i: usize) {
        self.screen = Screen::Chat(i);
        self.scroll = 0;
        self.after = 0;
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
        twyn::tour::dismiss(&self.db)?;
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
        let known = ["/home", "/settings", "/me", "/models", "/new", "/lockdown"];
        if cmd.split_whitespace().next() == Some("/lockdown") {
            let on = match cmd["/lockdown".len()..].trim() {
                "" => !self.locked,
                "on" => true,
                "off" => false,
                "status" => self.locked,
                _ => {
                    self.status = "Usage: /lockdown [on|off|status]".into();
                    return Ok(());
                }
            };
            self.chats[i].draft.clear();
            self.persist_draft()?;
            if on == self.locked {
                self.status = format!("Lockdown is {}", if on { "on" } else { "off" });
            } else {
                self.go_home()?;
                self.open_settings();
                self.settings.lock_confirm = Some(on);
            }
            return Ok(());
        }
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
        if let Some(i) = self.current()
            && self.chats[i].is_empty()
        {
            store::delete_chat(&self.db, self.chats[i].id)?;
            self.chats.remove(i);
        }
        self.screen = Screen::Home {
            selected: 0,
            confirm_delete: false,
        };
        Ok(())
    }
    fn delete_chat(&mut self, i: usize) -> Result<()> {
        store::delete_chat(&self.db, self.chats[i].id)?;
        self.chats.remove(i);
        Ok(())
    }

    pub fn model_rows(&self) -> Vec<ModelRow> {
        let budget = self.hw.model_budget_gb();
        let best = models::recommended_id(&self.hw, &self.db);
        let mut rows: Vec<ModelRow> = models::catalog()
            .into_iter()
            .map(|m| ModelRow {
                id: m.id.clone(),
                label: m.label.clone(),
                bytes: m.bytes,
                score: m.tool_score,
                installed: self.models.iter().any(|i| i.name == m.id),
                fits: models::needed_gb(m.total_bytes()) <= budget,
                recommended: m.id == best,
                catalog: Some(m),
            })
            .collect();
        rows.sort_by_key(|r| r.bytes);
        // Models other apps already serve on this computer.
        for f in servers::found() {
            rows.push(ModelRow {
                id: f.id.clone(),
                label: format!("{} · {} · {}", f.api_model, f.app, f.url),
                bytes: f.bytes,
                score: None,
                catalog: Some(servers::as_choice(&f)),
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
        if self.locked {
            rows.retain(|r| r.installed && lockdown::model_allowed(&r.id));
        }
        rows
    }
    fn use_model(&mut self, http: &reqwest::Client, id: &str) -> Result<()> {
        if !lockdown::model_allowed(id) {
            self.note = "Lockdown requires a local model".into();
            return Ok(());
        }
        if self.model != id {
            if !self.locked && tools::auto() {
                tools::save_auto(&self.db, &self.model, false)?;
                self.settings.auto_check = Some(false);
            }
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
                            if self.settings.auto_check.is_some() {
                                self.screen = Screen::Settings;
                            }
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
        if self.locked {
            self.models.retain(|m| servers::app_of(&m.name).is_none());
        }
        if !self.models.iter().any(|m| m.name == self.model)
            && servers::app_of(&self.model).is_none()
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
        if !lockdown::model_allowed(&self.model) {
            self.status = "Lockdown needs a local model. See Models.".into();
            self.run = None;
            return;
        }
        if self.setup.is_some() || self.ready() {
            return;
        }
        // Stop the old model before loading another.
        self.engine = None;
        let model_label = models::catalog()
            .into_iter()
            .find(|c| c.id == self.model)
            .map(|c| c.label)
            .or_else(|| servers::get(&self.model).map(|f| f.api_model))
            .unwrap_or_else(|| self.model.clone());
        // What earlier start-ups measured here keeps the progress estimates honest.
        let hints = store::hints(&self.db, &self.model);
        let (tx, progress) = mpsc::unbounded_channel();
        let (http, hw, id) = (http.clone(), self.hw.clone(), self.model.clone());
        let task = tokio::spawn(async move { engine::prepare(&http, &hw, &id, hints, &tx).await });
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
            Ok(Ok(prepared)) => {
                store::prepared(&self.db, &prepared)?;
                self.model = prepared.server.model.clone();
                tools::load_auto(&self.db, &self.model);
                self.engine = Some(prepared.server);
                self.models = models::rank(&self.hw, &models::installed());
                self.status.clear();
                if prepared.prompt_tps.is_some_and(|t| models::slow(t, 0.)) {
                    self.status = "Slow model warm-up. Try a smaller model in Models (F2).".into();
                }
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
    /// The twyn is saying hello, which doesn't keep the user from writing.
    pub fn greeting(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.opener)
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
        self.after = 0;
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
        let chat_id = self.chats[i].id;
        let (tx, rx) = mpsc::unbounded_channel();
        self.debug.requests += 1;
        self.debug.last = None;
        self.debug.last_ttft = None;
        let task = tokio::spawn(async move {
            let res = if opener {
                local::greet(&http, &at, &turns, &memory, &tx).await
            } else {
                match twyn::activity::Run::new(Some(chat_id), "terminal") {
                    Ok(run) => run.track(local::agent(http, at, messages, &tx)).await,
                    Err(e) => Err(e),
                }
            };
            let _ = tx.send(Update::Done(res));
        });
        let run = self.run.as_mut().unwrap();
        run.task = Some(task);
        run.rx = Some(rx);
        run.start = Instant::now();
    }
    /// What chat `i` remembers beyond its recent turns: its running summary, and how many
    /// turns that summary covers.
    fn memory(&self, i: usize) -> (local::Memory, usize) {
        let context = self.engine.as_ref().map_or(4096, |e| e.endpoint().context);
        let (mut memory, covered) = store::memory(&self.db, self.chats[i].id, context);
        memory.surroundings = " Current interface: Twyn terminal.".into();
        memory.describe_model(&self.model, Some(twyn::update::automatic(&self.db)));
        (memory, covered)
    }

    /// Fold the older part of chat `i` into its summary when it no longer fits, in the background.
    fn compact(&self, i: usize) {
        if let Some(e) = &self.engine {
            store::compact(&self.db, &self.chats[i], e.endpoint());
        }
    }

    /// Ask GitHub whether a newer version is out. `asked` when the user asked (Settings).
    fn check_updates(&mut self, http: &reqwest::Client, asked: bool) {
        if matches!(
            self.updates,
            Updates::Checking { .. } | Updates::Installing { .. } | Updates::Installed(_)
        ) {
            return;
        }
        let http = http.clone();
        let task = tokio::spawn(async move { update::check(&http).await });
        self.updates = Updates::Checking { task, asked };
    }

    /// Download and install the waiting version, when this copy can update itself.
    fn install_update(&mut self, http: &reqwest::Client) {
        let Updates::Available(release) = &self.updates else {
            return;
        };
        if !release.installable() {
            return;
        }
        let (release, http) = (release.clone(), http.clone());
        let (tx, progress) = mpsc::unbounded_channel();
        let version = release.version.clone();
        let task = tokio::spawn(async move { update::install(&http, &release, &tx).await });
        self.updates = Updates::Installing {
            version,
            progress,
            percent: None,
            task,
        };
    }

    async fn poll_updates(&mut self) -> Result<()> {
        match &mut self.updates {
            Updates::Checking { task, asked } if task.is_finished() => {
                let asked = *asked;
                let Updates::Checking { task, .. } = std::mem::take(&mut self.updates) else {
                    unreachable!()
                };
                self.updates = match task.await? {
                    Ok(Some(r)) => Updates::Available(r),
                    Ok(None) => Updates::UpToDate,
                    // An automatic check that fails (offline, say) just tries again tomorrow.
                    Err(e) if asked => Updates::Failed(format!("{e:#}")),
                    Err(e) => {
                        log_error(&e.context("update check"));
                        Updates::Idle
                    }
                };
                update::checked(&self.db)?;
            }
            Updates::Installing {
                progress,
                percent,
                task,
                ..
            } => {
                while let Ok(step) = progress.try_recv() {
                    if let Some(p) = (step.done * 100).checked_div(step.total) {
                        *percent = Some(p);
                    }
                }
                if task.is_finished() {
                    let Updates::Installing { version, task, .. } =
                        std::mem::take(&mut self.updates)
                    else {
                        unreachable!()
                    };
                    self.updates = match task.await? {
                        Ok(_) => Updates::Installed(version),
                        Err(e) => {
                            log_error(&e);
                            Updates::Failed(format!("{e:#}"))
                        }
                    };
                }
            }
            _ => {}
        }
        Ok(())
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
        if run.ask.as_ref().is_some_and(|ask| ask.reply.is_closed()) {
            run.ask = None;
        }
        if self
            .routines
            .pending
            .as_ref()
            .is_some_and(|(_, decision)| decision.is_closed())
        {
            self.routines.pending = None;
        }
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
                // The terminal follows the step lines; tool events are for the desktop window.
                Update::Tool { .. } => {}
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
                    local::reply::text(&mut run.text, &t)
                }
                // Take back the reply being written, but keep the steps that really ran.
                Update::Clear => local::reply::clear(&mut run.text),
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
                    local::reply::step(&mut run.text, &t);
                }
                Update::Ask {
                    label,
                    explanation,
                    sudo,
                    reply,
                    ..
                } => {
                    run.ask = Some(Ask {
                        label: format!("{} · {}\n{label}", explanation.level, explanation.summary),
                        sudo,
                        reply,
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
                        store::add_turn(&mut self.db, c, &said, &std::mem::take(&mut run.text))?;
                        // Learn about the user from what they said, in the background.
                        if let Some(e) = &self.engine {
                            store::learn(&said, e.endpoint());
                        }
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
    let mut review: Option<(Vec<String>, usize)> = None;
    let mut tour = twyn::tour::pending(&app.db).then_some(0usize);
    // An event read while looking for the end of a paste, waiting its turn.
    let mut held = None;
    let http = local::client()?;
    app.refresh(&http);
    if update::due(&app.db) {
        app.check_updates(&http, false);
    }
    loop {
        let locked = lockdown::enabled();
        if app.locked != locked {
            review = None;
            app.cancel_work();
            app.locked = locked;
            app.settings.lock_confirm = None;
            app.settings.auto_check = None;
            app.routines = Default::default();
            app.onboard = None;
            if matches!(app.screen, Screen::Onboard | Screen::Models { .. }) {
                app.go_home()?;
            }
            servers::remember(store::known_servers(&app.db));
            servers::detect(&http).await;
            app.model = store::get(&app.db, "model").unwrap_or_default();
            app.refresh(&http);
        }
        app.update()?;
        app.poll_updates().await?;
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
        let mut visible = false;
        if let Some((urls, index)) = &review {
            frame(t, |f| {
                use ratatui::widgets::{Paragraph, Wrap};
                let area = f.area();
                let prompt = Paragraph::new(format!(
                    "Network server {} of {}\n\n{}\n\n{}\n\nLeft/right: browse    Y: allow this address    Esc: cancel",
                    index + 1, urls.len(), urls[*index], servers::DISCLOSURE
                )).wrap(Wrap { trim: false });
                visible =
                    area.width > 0 && prompt.line_count(area.width) <= usize::from(area.height);
                if visible {
                    f.render_widget(prompt, area);
                } else {
                    f.render_widget(
                        Paragraph::new("Enlarge the terminal to review this address or press Esc."),
                        area,
                    );
                }
            })?;
        } else if let Some(index) = tour {
            frame(t, |f| ui::tour(f, index))?;
        } else if let (Screen::Onboard, Some(ob)) = (&app.screen, &app.onboard) {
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
        let busy = (tour.is_some() && !ui::reduced_motion())
            || app.run.is_some()
            || matches!(
                app.updates,
                Updates::Checking { .. } | Updates::Installing { .. }
            )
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
        if held.is_none() && !event::poll(wait)? {
            continue;
        }
        let k = match held.take().map_or_else(event::read, Ok)? {
            Event::Key(k) => k,
            Event::Paste(text) => {
                if review.is_none() && tour.is_none() {
                    app.paste(&http, &input::clean(&text))?;
                }
                continue;
            }
            _ => continue,
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(k.code, K::Char('q' | 'c')) {
            break;
        }
        if let Some((urls, index)) = review.take() {
            match k.code {
                K::Esc => {}
                K::Char('y' | 'Y') if visible && !ctrl && k.kind == KeyEventKind::Press => {
                    let url = &urls[index];
                    app.note = match servers::approve(url) {
                        Ok(()) => {
                            let found = servers::detect(&http).await;
                            if found.iter().any(|f| &f.url == url) {
                                format!("Approved {url}. Choose a model.")
                            } else {
                                format!("Approved {url}. No new models answered.")
                            }
                        }
                        Err(e) => e.to_string(),
                    };
                }
                _ => {
                    let next = match k.code {
                        K::Left => (index + urls.len() - 1) % urls.len(),
                        K::Right => (index + 1) % urls.len(),
                        _ => index,
                    };
                    review = Some((urls, next));
                }
            }
            continue;
        }
        if let Some(index) = tour {
            match k.code {
                K::Left | K::Backspace => tour = Some(index.saturating_sub(1)),
                K::Right | K::Enter | K::Char(' ') if index + 1 < twyn::tour::SCENES.len() => {
                    tour = Some(index + 1)
                }
                K::Right | K::Enter | K::Char(' ') | K::Esc => {
                    twyn::tour::dismiss(&app.db)?;
                    tour = None;
                }
                _ => {}
            }
            continue;
        }
        let onboarding = app.onboard.is_some();
        if !onboarding && (app.routines.open || app.routines.pending.is_some()) {
            if let Err(e) = app.routines.key(&app.db, k.code) {
                app.routines.alert = format!("Could not update routines: {e}");
                app.routines.open = false;
            }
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
        if matches!(app.screen, Screen::Settings)
            && app.settings.lock_confirm.is_some()
            && (matches!(k.code, K::F(_)) || ctrl)
        {
            continue;
        }
        if k.code == K::F(3) && app.run.is_none() && !onboarding {
            if app.locked {
                app.status = "Routines are paused in Lockdown".into();
                continue;
            }
            app.routines.open = true;
            app.routines.alert.clear();
            app.routines.refresh(&app.db)?;
            continue;
        }
        match k.code {
            K::Char('n' | 'N')
                if !ctrl && !locked && matches!(app.screen, Screen::Models { .. }) =>
            {
                let urls = servers::pending();
                if urls.is_empty() {
                    app.note = "No network addresses awaiting approval.".into();
                } else {
                    review = Some((urls, 0));
                }
                continue;
            }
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
                    settings::Action::Research(forward) => {
                        twyn::research::save(&app.db, twyn::research::current().cycle(forward))?
                    }
                    settings::Action::Replay => tour = Some(0),
                    settings::Action::Lockdown(on) => {
                        app.settings.note = match lockdown::set(on) {
                            Ok(()) => format!("Lockdown is {}", if on { "on" } else { "off" }),
                            Err(e) => format!("Couldn't save Lockdown: {e}"),
                        };
                    }
                    settings::Action::None => {}
                    settings::Action::Home => app.go_home()?,
                    settings::Action::Me => app.open_me(),
                    settings::Action::Theme(name) => {
                        ui::set_theme(name);
                        app.set("theme", name)?;
                    }
                    settings::Action::Models => app.open_models(None),
                    settings::Action::AutoMode(mode) => {
                        tools::save_permission_mode(&app.db, &app.model, mode)?
                    }
                    settings::Action::AutoUpdate => {
                        app.auto_update = !app.auto_update;
                        update::set_automatic(&app.db, app.auto_update)?;
                    }
                    settings::Action::Update => match app.updates {
                        Updates::Available(_) => app.install_update(&http),
                        _ => app.check_updates(&http, true),
                    },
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
            } => home_key(&mut app, k.code, ctrl, selected, confirm_delete)?,
            Screen::Chat(_)
                if cfg!(windows)
                    && k.code == K::Enter
                    && (app.run.is_none() || app.greeting())
                    && more_text(&mut held)? =>
            {
                app.paste(&http, "\n")?
            }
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

/// Whether more text is right behind this key press. Windows reports a paste as key presses,
/// so an Enter with text behind it is one of the paste's line breaks.
fn more_text(held: &mut Option<Event>) -> Result<bool> {
    while held.is_none() && event::poll(Duration::ZERO)? {
        let next = event::read()?;
        if !matches!(&next, Event::Key(k) if k.kind == KeyEventKind::Release) {
            *held = Some(next);
        }
    }
    Ok(match held {
        Some(Event::Key(k)) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
            matches!(k.code, K::Char(_) | K::Enter | K::Tab)
        }
        _ => false,
    })
}

/// Home rows: 0 New chat, 1 Me, 2 Settings, then recent chats.
pub const HOME_FIXED: usize = 3;

fn home_key(
    app: &mut App,
    key: K,
    ctrl: bool,
    selected: usize,
    confirm_delete: bool,
) -> Result<()> {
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
        K::Char(ch) if !ctrl && !ch.is_control() => {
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
        onboard::Action::Named if app.ready() => app.finish_onboarding()?,
        onboard::Action::Named | onboard::Action::Retry => {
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

#[tokio::test]
async fn enter_tries_setup_again_with_or_without_a_name() {
    for name in ["", "Ada"] {
        let mut app = test_app();
        let mut ob = onboard::Onboard::new(&app.hw);
        ob.stage = onboard::Stage::Name;
        ob.name = name.into();
        app.onboard = Some(ob);
        app.status = "No internet connection".into();
        onboard_key(&mut app, &reqwest::Client::new(), K::Enter).unwrap();
        assert!(app.setup.is_some(), "with the name {name:?}");
    }
}

/// Erase everything Twyn keeps (and only that), then start over as a brand-new user.
/// Open a new GitHub issue in the browser, with the version filled in.
fn open_feedback() -> Result<()> {
    lockdown::require_online()?;
    let url = report::feedback_url();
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

impl App {
    fn cancel_work(&mut self) {
        if let Some(r) = self.run.take()
            && let Some(t) = r.task
        {
            t.abort();
        }
        if let Some(s) = self.setup.take() {
            s.task.abort();
        }
        if let Some(d) = self.download.take() {
            d.task.abort();
        }
        if let Some(b) = self.bench.take() {
            b.task.abort();
        }
        match std::mem::take(&mut self.updates) {
            Updates::Checking { task, .. } => task.abort(),
            Updates::Installing { task, .. } => task.abort(),
            _ => {}
        }
        self.engine = None;
        self.test_after_load = None;
        self.greet_pending = false;
    }
}

fn factory_reset(mut app: App) -> Result<App> {
    app.cancel_work();
    // Stops the engine (it's killed when dropped) and closes the database.
    drop(app);
    store::erase_all()?;
    // On Windows the Desktop and Start menu shortcuts are Twyn's too.
    install::remove_shortcuts();
    load(store::open()?)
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
        if key == K::Esc {
            return app.go_home();
        }
        app.screen = Screen::Models {
            selected: 0,
            back,
            confirm_delete: false,
        };
        return Ok(());
    };
    let busy = app.run.is_some() || app.bench.is_some();
    let test = matches!(key, K::Char('t' | 'T'));
    if test && app.locked {
        app.note = "The model test requires tools paused in Lockdown".into();
        return Ok(());
    }
    let mut next = (selected, false);
    // Picking manually during onboarding: back to the three twyns, or on to naming.
    if app.onboard.is_some() {
        match key {
            K::Esc => {
                app.screen = Screen::Onboard;
                return Ok(());
            }
            K::Enter => {
                let warning = format!(
                    "{} may be too big here. Enter again to use it anyway",
                    row.label
                );
                match row.catalog.clone() {
                    Some(_) if !row.fits && app.note != warning => app.note = warning,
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
            if app.settings.auto_check.is_some() {
                app.screen = Screen::Settings;
                return Ok(());
            }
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

#[tokio::test]
async fn setup_warns_before_a_model_that_is_too_big() {
    let mut app = test_app();
    app.onboard = Some(onboard::Onboard::new(&app.hw));
    app.hw.ram_gb = 4.0;
    app.hw.gpu = None;
    let rows = app.model_rows();
    let selected = rows.iter().position(|r| !r.fits).unwrap();
    // Already loading, so that nothing here starts a real download.
    app.model = rows[selected].id.clone();
    app.setup = Some(Setup {
        stage: String::new(),
        model: String::new(),
        percent: None,
        progress: mpsc::unbounded_channel().1,
        task: tokio::spawn(std::future::pending()),
    });
    app.open_models(None);
    let http = reqwest::Client::new();
    models_key(&mut app, &http, K::Enter, selected, None, false).unwrap();
    assert!(app.note.contains("too big"), "{}", app.note);
    assert!(matches!(app.screen, Screen::Models { .. }));
    models_key(&mut app, &http, K::Enter, selected, None, false).unwrap();
    assert!(matches!(app.screen, Screen::Onboard));
}

fn chat_key(app: &mut App, http: &reqwest::Client, key: K, ctrl: bool, i: usize) -> Result<()> {
    if app.greeting() && key != K::Esc {
        // The user can write during the greeting; sending or leaving ends it.
        let send = key == K::Enter && !app.chats[i].draft.trim().is_empty();
        if (send || ctrl && key == K::Char('n'))
            && let Some(t) = app.run.take().and_then(|r| r.task)
        {
            t.abort();
        }
    } else if let Some(r) = &mut app.run {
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
                    let _ = ask.reply.send(true);
                }
                K::Esc => {
                    let _ = r.ask.take().unwrap().reply.send(false);
                }
                _ => {}
            }
        } else if key == K::Esc {
            if let Some(t) = &r.task {
                t.abort();
            }
            let ran = !r.text.trim().is_empty();
            app.run = None;
            app.status = if ran {
                "Stopped · check twyn activity before retrying. Message kept.".into()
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
        K::Char('u') if ctrl => app.chats[i].draft.clear(),
        K::Char(_) if ctrl => return Ok(()),
        _ => input::edit(&mut app.chats[i].draft, &mut app.after, key),
    }
    app.persist_draft()
}

/// Give the terminal back as it was.
fn restore() {
    let _ = crossterm::execute!(std::io::stdout(), event::DisableBracketedPaste);
    ratatui::restore();
}

/// Refuse options the app doesn't know, rather than open as if they had worked.
fn check_options(args: &[String]) -> Result<()> {
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--debug" | install::IN_TERMINAL => {}
            "--theme" => {
                let name = args.next().unwrap_or_default();
                anyhow::ensure!(
                    ui::THEMES.iter().any(|t| t.name == name),
                    "No theme named \"{name}\". `twyn --themes` lists them."
                );
            }
            _ => anyhow::bail!("Unknown option {arg}. `twyn --help` lists them."),
        }
    }
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    report::install_crash_handler(|path, copied| {
        // Out of full-screen mode, then explain and keep the window open until it's read.
        restore();
        report::explain("Twyn crashed. Sorry about that!", path, copied);
    });
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "activity") {
        let unresolved = args.get(2).is_some_and(|s| s == "--unresolved");
        anyhow::ensure!(
            args.len() == 2 || (args.len() == 3 && unresolved),
            "Usage: twyn activity [--unresolved]"
        );
        let rows = twyn::activity::list(&store::open()?, unresolved)?;
        if rows.is_empty() {
            println!(
                "{}",
                if unresolved {
                    "No dispatched tools with unknown outcomes."
                } else {
                    "No recorded tool requests."
                }
            );
        } else if unresolved {
            println!(
                "These tools may still be running. Check the target before retrying; no action was repeated."
            );
        }
        for row in rows {
            println!("{row}");
        }
        return Ok(());
    }
    if matches!(
        args.get(1).map(String::as_str),
        Some("--lockdown" | "lockdown")
    ) {
        return cli::lockdown(&args[2..]);
    }
    if args.get(1).is_some_and(|a| a == "--help" || a == "-h") {
        println!(
            "twyn {}\n\nA local AI assistant for your terminal.\n\nusage:\n  twyn                        open the app\n  twyn ask [--yes] [QUESTION] ask from a script or a pipe\n  twyn report                 save a problem report\n  twyn --version              print the version\n  twyn --help                 this text\n\nEnvironment:\n  TWYN_HOME        keep Twyn's data somewhere else\n  TWYN_CONTEXT     limit how much conversation it holds (tokens)\n  TWYN_ENGINE      force an engine: cuda13, cuda12, gpu or cpu\n  TWYN_NO_INSTALL  Windows: run without installing",
            changelog::VERSION
        );
        println!("  twyn --lockdown on|off|status  set or check offline mode for both apps");
        println!("  twyn activity [--unresolved]   recent receipts or all unknown dispatches");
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
        let Some(pick) = models::recommend(&hw) else {
            println!(
                "{}\nNo model recommended for responsive chat with the memory currently available.",
                hw.summary()
            );
            return Ok(());
        };
        println!(
            "{}\nModel budget: {:.1} GB\nEngine: {}\nRecommended: {} ({:.1} GB download)",
            hw.summary(),
            hw.model_budget_gb(),
            if engine::uses_gpu(&hw) { "GPU" } else { "CPU" },
            pick.label,
            pick.total_bytes() as f64 / hardware::GB
        );
        return Ok(());
    }
    if args.get(1).is_some_and(|a| a == "ask") {
        return cli::ask(&args[2..]).await;
    }
    check_options(&args[1..])?;
    let db = store::open()?;
    // One window at a time, so two copies don't each start an engine for the same model.
    let Some(_lock) = store::lock()? else {
        println!("Twyn is already open in another window. Close it first.");
        return Ok(());
    };
    if let Some(theme) = value("--theme") {
        db.execute_batch("CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT)")?;
        db.execute("INSERT OR REPLACE INTO kv VALUES('theme', ?)", [&theme])?;
    }
    // Models the user already runs elsewhere (TabbyAPI, Ollama, LM Studio) can be used as is.
    servers::remember(store::known_servers(&db));
    servers::detect(&local::client()?).await;
    let mut app = load(db)?;
    if args.iter().any(|a| a == "--debug") && app.onboard.is_none() {
        app.new_chat()?;
        app.debug.open = true;
    }
    let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::SetTitle("Twyn"));
    let mut t = ratatui::init();
    let _ = crossterm::execute!(std::io::stdout(), event::EnableBracketedPaste);
    let result = run(&mut t, app).await;
    restore();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// An app with an empty data folder and a model that never finishes loading.
    fn app() -> App {
        let mut app = test_app();
        app.setup = Some(Setup {
            stage: String::new(),
            model: String::new(),
            percent: None,
            progress: mpsc::unbounded_channel().1,
            task: tokio::spawn(std::future::pending()),
        });
        app
    }

    #[tokio::test]
    async fn writing_during_the_greeting() {
        let (mut app, http) = (app(), reqwest::Client::new());
        app.new_chat().unwrap();
        app.greet(http.clone());
        for c in "hi".chars() {
            chat_key(&mut app, &http, K::Char(c), false, 0).unwrap();
        }
        assert_eq!(app.chats[0].draft, "hi");
        assert!(app.greeting());
        chat_key(&mut app, &http, K::Enter, false, 0).unwrap();
        assert!(app.run.as_ref().is_some_and(|r| !r.opener));
    }

    #[tokio::test]
    async fn shortcuts_on_home_type_nothing() {
        let mut app = app();
        let chats = app.chats.len();
        home_key(&mut app, K::Char('d'), true, 0, false).unwrap();
        assert_eq!(app.chats.len(), chats);
        home_key(&mut app, K::Char('d'), false, 0, false).unwrap();
        assert_eq!(app.chats[0].draft, "d");
    }

    #[tokio::test]
    async fn settings_names_stand_apart() {
        let mut app = app();
        app.open_settings();
        let mut screen =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 40)).unwrap();
        screen.draw(|f| ui::draw(f, &app)).unwrap();
        let shown = screen.backend().to_string();
        assert!(shown.contains("Send a problem report for when"), "{shown}");
    }

    #[test]
    fn unknown_options_are_refused() {
        let check =
            |args: &[&str]| check_options(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        let theme = ui::THEMES[1].name;
        assert!(check(&[]).is_ok());
        assert!(check(&["--theme", theme, "--debug", install::IN_TERMINAL]).is_ok());
        for args in [
            &["--them", theme][..],
            &["--theme", "nope"],
            &["--theme"],
            &["hi"],
        ] {
            assert!(check(args).is_err(), "{args:?}");
        }
    }
}
