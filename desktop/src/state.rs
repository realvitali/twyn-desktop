//! The desktop app's side of Twyn: one model engine, one chat answering at a time, and the
//! questions the twyn asks the user on the way. Everything lasting goes through the shared
//! core (`twyn::store`, `twyn::engine`, `twyn::local`), so both apps keep one set of chats.
use anyhow::{Context, Result, bail};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use twyn::{
    engine, hardware::Hardware, local, local::Update, lockdown, log_error, persona, routines,
    store, tools, update,
};

const APPROVAL_LIMIT: Duration = Duration::from_secs(240);

struct Approval<T> {
    until: tokio::time::Instant,
    reply: oneshot::Sender<T>,
}

impl<T> Approval<T> {
    fn live(self) -> Option<oneshot::Sender<T>> {
        (tokio::time::Instant::now() < self.until && !self.reply.is_closed()).then_some(self.reply)
    }
}

#[cfg(test)]
mod approval_tests {
    use super::*;

    #[test]
    fn expired_or_disconnected_prompts_cannot_answer_a_new_request() {
        let now = tokio::time::Instant::now();
        let (old, mut expired) = oneshot::channel::<bool>();
        let (new, mut current) = oneshot::channel::<bool>();
        let mut prompts = HashMap::from([
            (
                1,
                Approval {
                    until: now,
                    reply: old,
                },
            ),
            (
                2,
                Approval {
                    until: now + APPROVAL_LIMIT,
                    reply: new,
                },
            ),
        ]);
        assert!(prompts.remove(&1).and_then(Approval::live).is_none());
        assert_eq!(
            expired.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert_eq!(current.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        prompts
            .remove(&2)
            .and_then(Approval::live)
            .unwrap()
            .send(false)
            .unwrap();
        assert_eq!(current.try_recv(), Ok(false));

        let (reply, receiver) = oneshot::channel::<routines::Decision>();
        drop(receiver);
        let routine = Approval {
            until: now + APPROVAL_LIMIT,
            reply,
        };
        assert!(routine.live().is_none());
    }
}

pub struct Twyn {
    locked: Mutex<bool>,
    pub http: reqwest::Client,
    pub hw: Hardware,
    db: Mutex<Connection>,
    /// The model the user chose. One runs at a time, so a small machine never holds two.
    model: Mutex<String>,
    engine: Mutex<Option<engine::Server>>,
    /// Where the running model answers; None while it's getting ready.
    endpoint: watch::Sender<Option<local::Endpoint>>,
    setup: Mutex<Option<JoinHandle<()>>>,
    /// The chat being answered, and the task answering it.
    run: Mutex<Option<(i64, u64, JoinHandle<()>)>>,
    #[cfg(target_os = "linux")]
    pub desktop_thread: Mutex<Option<i64>>,
    /// Questions waiting for the user: one-shot approvals and
    /// proposed routines.
    asks: Mutex<HashMap<u64, Approval<bool>>>,
    proposals: Mutex<HashMap<u64, (routines::Proposal, Approval<routines::Decision>)>>,
    pub release: Mutex<Option<update::Release>>,
    pub debug: Mutex<Debug>,
    /// When the chosen model's server was first found asleep (retried until it answers).
    asleep_since: Mutex<Option<std::time::Instant>>,
    /// Routines' own connection, held across their waits (closed during a factory reset).
    routine_db: tokio::sync::Mutex<Option<Connection>>,
    ids: AtomicU64,
}

/// What the debug screen shows beyond live readings: the last request and a running log.
#[derive(Default, Serialize)]
pub struct Debug {
    /// The engine's own numbers for the last request (speeds, tokens).
    pub last: Option<serde_json::Value>,
    /// Time to the first word of the last reply, in milliseconds.
    pub first_word_ms: Option<u64>,
    pub requests: u32,
    pub errors: u32,
    /// Newest first: what the twyn did, step by step (tool calls, results, retries).
    pub log: std::collections::VecDeque<String>,
}

impl Debug {
    fn log(&mut self, line: String) {
        if self.log.len() >= 300 {
            self.log.pop_back();
        }
        self.log.push_front(line);
    }
}

/// A short lock: never held across an await.
fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the window shows of a chat in progress.
#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum RunEvent {
    /// The optional greeting ended without a message. Release the composer.
    NoGreeting,
    /// Waiting for the model to finish loading.
    Waiting,
    /// Only model text drives the character's speech motion.
    Reply {
        text: String,
    },
    Clear,
    Step {
        line: String,
    },
    /// A tool starting, finishing or failing: drives the twyn's activity.
    Tool {
        id: u64,
        tool: tools::ToolKind,
        target: String,
        phase: local::Phase,
    },
    /// Opening a web page: the record names the site while it loads.
    Visit {
        url: String,
    },
    /// `password` is the legacy HUD flag for review in Twyn. Never collect credentials.
    Ask {
        id: u64,
        explanation: tools::Explained,
        label: String,
        password: bool,
    },
    /// The twyn proposes a routine.
    Routine {
        id: u64,
        when: String,
        action: String,
        message: String,
        preview: String,
    },
    /// Finished and saved.
    Done {
        chat: store::Chat,
    },
    HudDone {
        text: String,
    },
    /// Nothing came back; the message is given back to retry.
    Failed {
        message: String,
    },
}

impl Twyn {
    pub fn new(db: Connection, hw: Hardware) -> Result<Arc<Self>> {
        let locked = lockdown::enabled();
        let model = store::get(&db, "model")
            .filter(|id| lockdown::model_allowed(id))
            .unwrap_or_default();
        tools::load_auto(&db, &model);
        Ok(Arc::new(Twyn {
            locked: Mutex::new(locked),
            http: local::client()?,
            hw,
            db: Mutex::new(db),
            model: Mutex::new(model),
            engine: Mutex::new(None),
            endpoint: watch::channel(None).0,
            setup: Mutex::new(None),
            run: Mutex::new(None),
            #[cfg(target_os = "linux")]
            desktop_thread: Mutex::default(),
            asks: Mutex::default(),
            proposals: Mutex::default(),
            release: Mutex::new(None),
            routine_db: tokio::sync::Mutex::new(None),
            debug: Mutex::default(),
            asleep_since: Mutex::new(None),
            ids: AtomicU64::new(1),
        }))
    }

    pub fn db(&self) -> MutexGuard<'_, Connection> {
        hold(&self.db)
    }

    pub fn model(&self) -> String {
        hold(&self.model).clone()
    }

    fn id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::Relaxed)
    }

    /// Switch to a model (downloading it if needed) and get it ready.
    pub fn use_model(self: &Arc<Self>, app: &AppHandle, id: &str) -> Result<()> {
        if !lockdown::model_allowed(id) {
            bail!("Lockdown requires a local model.");
        }
        if self.running() {
            bail!("Finish this answer before changing models.")
        }
        if self.model() != id {
            *hold(&self.asleep_since) = None;
            if !lockdown::enabled() && tools::auto() {
                tools::save_auto(&self.db(), id, false)?;
            }
            *hold(&self.model) = id.to_string();
            store::set(&self.db(), "model", id)?;
            // Stop the old model before loading another.
            self.cancel_setup();
            *hold(&self.engine) = None;
        }
        self.ensure_engine(app);
        Ok(())
    }

    pub(crate) fn ready(&self) -> bool {
        let want = self.model();
        hold(&self.engine)
            .as_mut()
            .is_some_and(|e| e.model == want && e.alive())
    }

    /// A chat is being answered.
    pub fn running(&self) -> bool {
        hold(&self.run)
            .as_ref()
            .is_some_and(|(_, _, t)| !t.is_finished())
    }

    pub fn setting_up(&self) -> bool {
        hold(&self.setup).as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Start (or restart) the engine with the chosen model, downloading whatever is missing.
    /// Progress goes to the window as `setup` events, then `ready` or `setup_error`.
    pub fn ensure_engine(self: &Arc<Self>, app: &AppHandle) {
        let model = self.model();
        if model.is_empty() || !lockdown::model_allowed(&model) || self.setting_up() {
            return;
        }
        if self.ready() {
            let _ = app.emit("ready", &model);
            return;
        }
        *hold(&self.engine) = None;
        self.endpoint.send_replace(None);
        // What earlier start-ups measured here keeps the progress estimates honest.
        let hints = store::hints(&self.db(), &model);
        let (me, app) = (self.clone(), app.clone());
        let task = tokio::spawn(async move {
            let (tx, mut progress) = mpsc::unbounded_channel::<twyn::download::Step>();
            let forward = {
                let app = app.clone();
                tokio::spawn(async move {
                    while let Some(step) = progress.recv().await {
                        let percent = (step.done * 100).checked_div(step.total);
                        let _ = app.emit("setup", json!({"stage": step.stage, "percent": percent, "done": step.done, "total": step.total}));
                    }
                })
            };
            let result = match crate::resources::check(&me, &model).await {
                (Some(reason), true) => Err(anyhow::anyhow!(reason)),
                _ => engine::prepare(&me.http, &me.hw, &model, hints, &tx).await,
            };
            drop(tx);
            let _ = forward.await;
            match result {
                Ok(prepared) => {
                    if let Err(e) = store::prepared(&me.db(), &prepared) {
                        log_error(&e);
                    }
                    *hold(&me.asleep_since) = None;
                    let server = prepared.server;
                    *hold(&me.model) = server.model.clone();
                    tools::load_auto(&me.db(), &server.model);
                    me.endpoint.send_replace(Some(server.endpoint()));
                    let id = server.model.clone();
                    *hold(&me.engine) = Some(server);
                    let _ = app.emit("ready", id);
                    if prepared
                        .prompt_tps
                        .is_some_and(|t| twyn::models::slow(t, 0.))
                    {
                        let _ = app.emit("slow_warmup", ());
                    }
                }
                Err(e) => {
                    let asleep = e.is::<twyn::servers::Asleep>();
                    let retry = asleep || e.is::<twyn::servers::ReviewServer>();
                    if retry {
                        *hold(&me.asleep_since) = Some(std::time::Instant::now());
                    } else {
                        *hold(&me.asleep_since) = None;
                        log_error(&e);
                    }
                    if let Some((chat, turn, task)) = hold(&me.run).take() {
                        task.abort();
                        let _ = app.emit(
                            "run",
                            json!({"chat":chat,"turn":turn,"event":RunEvent::Failed{message:e.to_string()}}),
                        );
                    }
                    if asleep {
                        let _ = app.emit("asleep", e.to_string());
                    } else {
                        let _ = app.emit(
                            "setup_error",
                            json!({"message":format!("{e:#}"), "review":retry}),
                        );
                    }
                }
            }
        });
        *hold(&self.setup) = Some(task);
    }

    /// Back to choosing during the first run: stop, and forget the choice so Twyn doesn't
    /// return to it next time.
    pub fn unchoose(&self) -> Result<()> {
        self.cancel_setup();
        *hold(&self.engine) = None;
        hold(&self.model).clear();
        store::set(&self.db(), "model", "")
    }

    /// Stop downloading or loading a model (a download resumes later).
    pub fn cancel_setup(&self) {
        if let Some(t) = hold(&self.setup).take() {
            t.abort();
        }
    }

    /// The marker can also change from another process. Drop the old engine, approvals,
    /// and update metadata before the webview boots again under the new policy.
    pub fn sync_lockdown(&self, app: &AppHandle) {
        let mut previous = hold(&self.locked);
        let on = lockdown::enabled();
        if on == *previous {
            return;
        }
        *previous = on;
        self.shutdown();
        #[cfg(target_os = "linux")]
        {
            *hold(&self.desktop_thread) = None;
            gtk::glib::idle_add_once(crate::companion::sync_connection);
        }
        self.endpoint.send_replace(None);
        *hold(&self.asleep_since) = None;
        *hold(&self.release) = None;
        let model = store::get(&self.db(), "model")
            .filter(|id| lockdown::model_allowed(id))
            .unwrap_or_default();
        tools::load_auto(&self.db(), &model);
        *hold(&self.model) = model;
        let _ = app.emit("lockdown_changed", on);
    }

    /// Restart the engine if it ever stops, and run due routines. Runs while the app is open.
    pub fn watch(self: &Arc<Self>, app: &AppHandle) {
        let (me, app) = (self.clone(), app.clone());
        tokio::spawn(async move {
            let mut ticker = routines::Ticker::default();
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                me.sync_lockdown(&app);
                let died = hold(&me.engine).as_mut().is_some_and(|e| !e.alive());
                // An asleep server is knocked on again every few seconds until it answers.
                let retry = hold(&me.asleep_since).is_some_and(|t| t.elapsed().as_secs() >= 6);
                if retry && !me.setting_up() && !me.ready() {
                    me.ensure_engine(&app);
                }
                if died && !me.setting_up() {
                    log_error(&anyhow::anyhow!(
                        "AI engine stopped unexpectedly; restarting"
                    ));
                    me.ensure_engine(&app);
                }
                let mut db = me.routine_db.lock().await;
                if db.is_none() {
                    *db = store::reopen()
                        .inspect_err(|e| log_error(&anyhow::anyhow!("routines: {e:#}")))
                        .ok();
                }
                let Some(db) = db.as_mut() else { continue };
                let idle = hold(&me.run).is_none();
                let at = idle.then(|| me.endpoint.borrow().clone()).flatten();
                match ticker.tick(db, at).await {
                    Ok(true) => {
                        let _ = app.emit("routine_alert", &ticker.alert);
                    }
                    Ok(false) => {}
                    Err(e) => log_error(&e.context("routines")),
                }
            }
        });
    }

    /// Answer in a chat: `said` is the user's message, or None for the twyn to open a fresh
    /// chat in its own words. Progress goes to the window as `run` events.
    pub fn send(
        self: &Arc<Self>,
        app: &AppHandle,
        chat: i64,
        said: Option<String>,
        turn: u64,
    ) -> Result<()> {
        if chat <= 0 {
            bail!("Choose a saved chat first");
        }
        self.start_turn(app, chat, said, None, turn)
    }

    #[cfg(target_os = "linux")]
    pub fn send_hud(
        self: &Arc<Self>,
        app: &AppHandle,
        said: String,
        thread: Option<i64>,
    ) -> Result<mpsc::UnboundedReceiver<RunEvent>> {
        if self.model().is_empty() || !self.ready() {
            bail!("Wait for the model to wake up in Twyn.")
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.start_turn(app, 0, Some(said), Some((tx, thread)), self.id())?;
        Ok(rx)
    }

    fn start_turn(
        self: &Arc<Self>,
        app: &AppHandle,
        chat: i64,
        said: Option<String>,
        hud: Option<(mpsc::UnboundedSender<RunEvent>, Option<i64>)>,
        turn: u64,
    ) -> Result<()> {
        if !lockdown::model_allowed(&self.model()) {
            bail!("Lockdown is on. Choose a local model in Models.");
        }
        let mut run = hold(&self.run);
        if run.as_ref().is_some_and(|(_, _, t)| !t.is_finished()) {
            bail!("Your twyn is still answering");
        }
        let (me, window) = (self.clone(), app.clone());
        let task = tokio::spawn(async move {
            let thread = hud.as_ref().and_then(|(_, thread)| *thread);
            #[cfg(target_os = "linux")]
            let activity = {
                let dedicated = store::hud_chat_id(&me.db()).ok().flatten();
                let id = if chat == 0 {
                    thread.or(dedicated)
                } else {
                    Some(chat)
                };
                crate::companion::Activity::new(&window, hud.is_some(), turn, id, said.as_deref())
            };
            let emit = |e: RunEvent| {
                #[cfg(target_os = "linux")]
                activity.event(&e);
                if let Some((tx, _)) = &hud {
                    let _ = tx.send(e);
                    return;
                }
                let _ = window.emit("run", json!({"chat": chat, "turn":turn,"event": e}));
            };
            me.check_awake(&window).await;
            if let Err(e) = me
                .answer(chat, thread, said.clone(), &emit, window.clone())
                .await
            {
                if e.is::<twyn::servers::LocalModelUnavailable>() {
                    *hold(&me.engine) = None;
                    me.endpoint.send_replace(None);
                    *hold(&me.asleep_since) = Some(std::time::Instant::now());
                    let _ = window.emit("asleep", e.to_string());
                }
                log_error(&e);
                emit(RunEvent::Failed {
                    message: format!("{e:#}"),
                });
            }
            let mut active = hold(&me.run);
            if active
                .as_ref()
                .is_some_and(|(_, _, t)| t.id() == tokio::task::id())
            {
                active.take();
            }
        });
        *run = Some((chat, turn, task));
        drop(run);
        if !self.ready() {
            self.ensure_engine(app);
        }
        Ok(())
    }

    /// A served model whose server stopped answering (unloaded while idle, say) is woken
    /// before a message goes to it, instead of the message failing.
    async fn check_awake(self: &Arc<Self>, app: &AppHandle) {
        let at = self.endpoint.borrow().clone();
        let Some(at) = at else { return };
        if twyn::servers::app_of(&self.model()).is_none()
            || twyn::servers::answers(&self.http, &at.url).await
        {
            return;
        }
        *hold(&self.engine) = None;
        self.endpoint.send_replace(None);
        self.ensure_engine(app);
    }

    async fn answer(
        &self,
        chat: i64,
        thread: Option<i64>,
        said: Option<String>,
        emit: &(dyn Fn(RunEvent) + Sync),
        window: AppHandle,
    ) -> Result<()> {
        // The background pass can finish after Done. Confirm at most once per turn.
        let notices = window.clone();
        let mut notice = Some(move |id: i64| {
            let _ = notices.emit("memory_saved", json!({"chat": id}));
        });
        let mut memory_written = false;
        let mut ready = self.endpoint.subscribe();
        if ready.borrow().is_none() {
            emit(RunEvent::Waiting);
        }
        let waiting = ready.wait_for(Option::is_some);
        let at = if twyn::servers::app_of(&self.model()).is_some() {
            tokio::time::timeout(Duration::from_secs(45), waiting).await
                .context("The model is still offline. Your message wasn't sent. Reconnect and try again.")?
        } else {
            waiting.await
        }
            .context("Twyn is closing")?
            .clone()
            .unwrap();
        let (turns, memory, skill, saved_id) = {
            let db = self.db();
            // Zero routes approvals and cancellation to the HUD only.
            let saved_id = if let Some(id) = thread {
                Some(store::chat(&db, id)?.id)
            } else if chat == 0 {
                store::hud_chat_id(&db)?
            } else {
                Some(chat)
            };
            let turns = saved_id
                .map(|id| store::turns(&db, id))
                .transpose()?
                .unwrap_or_default();
            let skill = if let Some(raw) = said.as_deref().and_then(|s| s.strip_prefix("/skill ")) {
                let name = raw.split_whitespace().next().unwrap_or("");
                Some(
                    twyn::abilities::skills(&db)?
                        .into_iter()
                        .find(|s| s.enabled && s.name == name)
                        .context("Enable this skill in Abilities first.")?,
                )
            } else {
                None
            };
            let mut memory = if let Some(id) = saved_id {
                store::memory(&db, id, at.context).0
            } else {
                local::Memory {
                    context: at.context,
                    ..Default::default()
                }
            };
            memory.surroundings = crate::companion::surroundings(chat == 0);
            memory.describe_model(&self.model(), Some(update::automatic(&db)));
            (turns, memory, skill, saved_id)
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let opener = said.is_none();
        let custom = skill.is_some();
        let run = twyn::activity::Run::new(saved_id, if chat == 0 { "hud" } else { "desktop" })?;
        let worker = {
            let (http, at, said) = (self.http.clone(), at.clone(), said.clone());
            tokio::spawn(async move {
                let res = match &said {
                    None => local::greet(&http, &at, &turns, &memory, &tx).await,
                    Some(said) if custom => {
                        local::skill_reply(&http, &at, said, &skill.unwrap().text, &tx).await
                    }
                    Some(said) => {
                        let messages = local::context_with(&turns, said, &memory);
                        run.track(local::agent(http, at, messages, &tx)).await
                    }
                };
                let _ = tx.send(Update::Done(res));
            })
        };
        // A dropped JoinHandle detaches its task; stopping a turn must stop tools too.
        struct StopWorker(tokio::task::AbortHandle);
        impl Drop for StopWorker {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let _stop_worker = StopWorker(worker.abort_handle());
        let mut reply = String::new();
        // Keep titles and URLs from the provider, never the full page or snippet.
        let mut results = Vec::<String>::new();
        let mut pages = Vec::<String>::new();
        let mut visiting = false;
        let started = std::time::Instant::now();
        {
            let mut d = hold(&self.debug);
            d.requests += 1;
            d.last = None;
            d.first_word_ms = None;
        }
        // Each prompt gets a fresh deadline. Other updates never extend it.
        let mut pending = None;
        let result = loop {
            let update = if let Some((id, until)) = pending {
                match tokio::time::timeout_at(until, rx.recv()).await {
                    Ok(u) => u,
                    Err(_) => {
                        self.expire_approval(id);
                        pending = None;
                        continue;
                    }
                }
            } else {
                rx.recv().await
            };
            let Some(u) = update else {
                break Err(anyhow::anyhow!("The task stopped unexpectedly"));
            };
            match u {
                Update::Text(t) => {
                    hold(&self.debug)
                        .first_word_ms
                        .get_or_insert(started.elapsed().as_millis() as u64);
                    local::reply::text(&mut reply, &t);
                    emit(RunEvent::Reply { text: t });
                }
                Update::Clear => {
                    local::reply::clear(&mut reply);
                    emit(RunEvent::Clear);
                }
                Update::Step(s) => {
                    if s.starts_with("✓ Research: ") {
                        let sources = if pages.is_empty() { &results } else { &pages };
                        for source in sources {
                            local::reply::step(&mut reply, source);
                            emit(RunEvent::Step {
                                line: source.clone(),
                            });
                        }
                        results.clear();
                        pages.clear();
                    }
                    local::reply::step(&mut reply, &s);
                    emit(RunEvent::Step { line: s });
                }
                Update::Tool {
                    id,
                    kind,
                    target,
                    phase,
                } => {
                    visiting = matches!(kind, tools::ToolKind::Page);
                    emit(RunEvent::Tool {
                        id,
                        tool: kind,
                        target,
                        phase,
                    });
                    if matches!(kind, tools::ToolKind::Memory) && phase == local::Phase::Done {
                        memory_written = true;
                        if chat != 0
                            && let Some(saved) = notice.take()
                        {
                            saved(chat);
                        }
                    }
                }
                Update::Activity(tools::Activity::Visit { url }) => {
                    emit(RunEvent::Visit { url });
                }
                Update::Activity(tools::Activity::Read { url, title, .. }) => {
                    let list = if visiting { &mut pages } else { &mut results };
                    if list.len() < 20
                        && url.len() <= 2048
                        && !url.contains(char::is_whitespace)
                        && (url.starts_with("https://") || url.starts_with("http://"))
                    {
                        let title: String = title
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(160)
                            .collect();
                        list.push(format!("✓ Source: {url}\t{title}"));
                    }
                }
                Update::Ask {
                    label,
                    explanation,
                    sudo,
                    reply,
                    ..
                } => {
                    let id = self.id();
                    let until = tokio::time::Instant::now() + APPROVAL_LIMIT;
                    if let Some((old, _)) = pending.replace((id, until)) {
                        self.expire_approval(old);
                    }
                    hold(&self.asks).insert(id, Approval { until, reply });
                    emit(RunEvent::Ask {
                        id,
                        explanation,
                        label,
                        password: sudo,
                    });
                }
                Update::Routine(p, reply) => {
                    let id = self.id();
                    let proposal = RunEvent::Routine {
                        id,
                        when: p.when.clone(),
                        action: p.action.clone(),
                        message: p.message.clone(),
                        preview: p.preview(),
                    };
                    let until = tokio::time::Instant::now() + APPROVAL_LIMIT;
                    if let Some((old, _)) = pending.replace((id, until)) {
                        self.expire_approval(old);
                    }
                    hold(&self.proposals).insert(id, (p, Approval { until, reply }));
                    emit(proposal);
                }
                Update::Log(l) => hold(&self.debug).log(l),
                Update::Stats(v) => hold(&self.debug).last = Some(v),
                Update::Done(r) => break r,
            }
        };
        if let Some((id, _)) = pending {
            self.expire_approval(id);
        }
        let _ = worker.await;
        if reply.trim().is_empty() {
            // A greeting that didn't come: the chat simply starts with the user.
            if opener {
                if let Err(e) = result {
                    log_error(&e);
                    hold(&self.debug).errors += 1;
                }
                emit(RunEvent::NoGreeting);
                return Ok(());
            }
            return Err(result
                .err()
                .unwrap_or_else(|| anyhow::anyhow!("Empty reply")));
        }
        if result.is_err() {
            hold(&self.debug).errors += 1;
        }
        // Steps already ran: keep them in the chat even if the run failed.
        if let Err(e) = &result {
            log_error(e);
            let first = format!("{e:#}");
            reply.push_str(&format!(
                "\n! Stopped: {}",
                first.lines().next().unwrap_or_default()
            ));
        }
        let said = said.unwrap_or_default();
        let mut notice_chat = chat;
        let done = if chat == 0 {
            let c = if let Some(id) = thread {
                store::append_preserving_draft(&mut self.db(), id, &said, &reply)?
            } else {
                store::add_hud_turn(&mut self.db(), saved_id, &said, &reply)?
            };
            notice_chat = c.id;
            if saved_id.is_none()
                && let Err(e) = run.bind_chat(&self.db(), c.id)
            {
                log_error(&e);
            }
            store::compact(&self.db(), &c, at.clone());
            let _ = window.emit("hud_chat_saved", json!({"id":c.id,"memory":memory_written}));
            let text = local::without_trail(&reply);
            RunEvent::HudDone {
                text: if text.trim().is_empty() { reply } else { text },
            }
        } else {
            let mut db = self.db();
            let c = store::append_preserving_draft(&mut db, chat, &said, &reply)?;
            store::compact(&db, &c, at.clone());
            #[cfg(target_os = "linux")]
            if !said.is_empty() && !lockdown::enabled() {
                let dedicated = store::hud_chat_id(&db)? == Some(chat);
                if !dedicated {
                    *hold(&self.desktop_thread) = Some(chat);
                }
                crate::companion::changed(if dedicated { 0 } else { chat });
            }
            RunEvent::Done { chat: c }
        };
        if !custom && !memory_written {
            store::learn_with_notice(&said, at, move || {
                if let Some(saved) = notice {
                    saved(notice_chat);
                }
            });
        }
        emit(done);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub fn stop_hud(&self) {
        let mut run = hold(&self.run);
        if run.as_ref().is_some_and(|(chat, _, _)| *chat == 0) {
            if let Some((_, _, task)) = run.take() {
                task.abort();
            }
            hold(&self.asks).clear();
            hold(&self.proposals).clear();
        }
    }

    /// A delayed click must never stop a newer turn or an independent HUD thread.
    pub async fn stop_turn(&self, chat: i64, turn: u64) -> bool {
        let task = {
            let mut active = hold(&self.run);
            if chat == 0
                || !active
                    .as_ref()
                    .is_some_and(|(c, t, _)| (*c, *t) == (chat, turn))
            {
                return false;
            }
            let (_, _, task) = active.take().unwrap();
            task.abort();
            hold(&self.asks).clear();
            hold(&self.proposals).clear();
            task
        };
        // The owner drops the worker abort guard before we acknowledge Stop.
        // A command already dispatched may still have effects; its receipt wins.
        let _ = task.await;
        true
    }

    /// Stop the chat being answered.
    pub fn stop(&self) {
        let mut run = hold(&self.run);
        if let Some((_, _, t)) = run.take() {
            t.abort();
        }
        // Drop unanswered requests without inventing a user decision.
        hold(&self.asks).clear();
        hold(&self.proposals).clear();
    }

    pub(crate) fn expire_approval(&self, id: u64) {
        hold(&self.asks).remove(&id);
        hold(&self.proposals).remove(&id);
    }

    pub fn answer_ask(&self, id: u64, approve: bool) {
        let Some(reply) = hold(&self.asks).remove(&id).and_then(Approval::live) else {
            return;
        };
        let _ = reply.send(approve);
    }

    /// The user's answer to a proposed routine. Returns whether it was saved.
    pub fn answer_routine(&self, id: u64, approve: bool) -> Result<bool> {
        let Some((p, approval)) = hold(&self.proposals).remove(&id) else {
            bail!("Routine request expired. Check Settings → Routines before retrying.");
        };
        let db = self.db();
        let reply = approval
            .live()
            .context("Routine request expired. Nothing saved.")?;
        routines::decide(&db, &p, approve, reply)
    }

    /// Erase everything Twyn stored and start over as a new user.
    pub async fn factory_reset(&self) -> Result<()> {
        // Close routines' connection first; they reopen the fresh database afterwards.
        let mut routine_db = self.routine_db.lock().await;
        *routine_db = None;
        self.stop();
        self.cancel_setup();
        // Stops the engine (it's killed when dropped) so its files can be removed.
        *hold(&self.engine) = None;
        self.endpoint.send_replace(None);
        let mut db = self.db();
        // Close the database while its file is erased.
        *db = Connection::open_in_memory()?;
        store::erase_all()?;
        *db = store::open()?;
        *hold(&self.model) = String::new();
        Ok(())
    }

    /// Stop the engine when the app closes.
    pub fn shutdown(&self) {
        self.stop();
        self.cancel_setup();
        *hold(&self.engine) = None;
    }

    /// The running engine, for the debug screen: (model, how it runs, drafting, context, address).
    pub fn engine_info(&self) -> Option<(String, String, bool, u32, String)> {
        hold(&self.engine).as_ref().map(|e| {
            (
                e.model.clone(),
                e.variant.clone(),
                e.drafting,
                e.endpoint().context,
                e.url.clone(),
            )
        })
    }

    pub fn name(&self) -> Option<String> {
        persona::name(&self.model())
    }
}
