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
    engine, hardware::Hardware, local, local::Update, log_error, persona, routines, store, tools,
    update,
};

pub struct Twyn {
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
    run: Mutex<Option<(i64, JoinHandle<()>)>>,
    /// Questions waiting for the user: approvals (with whether a password is wanted) and
    /// proposed routines.
    asks: Mutex<HashMap<u64, oneshot::Sender<Option<String>>>>,
    proposals: Mutex<HashMap<u64, (routines::Proposal, oneshot::Sender<bool>)>>,
    /// The sudo password, once typed, for the rest of this session only.
    sudo: Mutex<Option<String>>,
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
enum RunEvent {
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
    /// The twyn asks before doing something. `password` when sudo needs one.
    Ask {
        id: u64,
        label: String,
        password: bool,
    },
    /// The twyn proposes a routine.
    Routine {
        id: u64,
        when: String,
        action: String,
        message: String,
    },
    /// Finished and saved.
    Done {
        chat: store::Chat,
    },
    /// Nothing came back; the message is given back to retry.
    Failed {
        message: String,
    },
}

impl Twyn {
    pub fn new(db: Connection, hw: Hardware) -> Result<Arc<Self>> {
        let model = store::get(&db, "model").unwrap_or_default();
        Ok(Arc::new(Twyn {
            http: local::client()?,
            hw,
            db: Mutex::new(db),
            model: Mutex::new(model),
            engine: Mutex::new(None),
            endpoint: watch::channel(None).0,
            setup: Mutex::new(None),
            run: Mutex::new(None),
            asks: Mutex::default(),
            proposals: Mutex::default(),
            sudo: Mutex::new(None),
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
        if self.model() != id {
            *hold(&self.model) = id.to_string();
            store::set(&self.db(), "model", id)?;
            // Stop the old model before loading another.
            self.cancel_setup();
            *hold(&self.engine) = None;
        }
        self.ensure_engine(app);
        Ok(())
    }

    fn ready(&self) -> bool {
        let want = self.model();
        hold(&self.engine)
            .as_mut()
            .is_some_and(|e| e.model == want && e.alive())
    }

    /// A chat is being answered.
    pub fn running(&self) -> bool {
        hold(&self.run)
            .as_ref()
            .is_some_and(|(_, t)| !t.is_finished())
    }

    pub fn setting_up(&self) -> bool {
        hold(&self.setup).as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Start (or restart) the engine with the chosen model, downloading whatever is missing.
    /// Progress goes to the window as `setup` events, then `ready` or `setup_error`.
    pub fn ensure_engine(self: &Arc<Self>, app: &AppHandle) {
        let model = self.model();
        if model.is_empty() || self.setting_up() {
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
                        let _ = app.emit("setup", json!({"stage": step.stage, "percent": percent}));
                    }
                })
            };
            let result = engine::prepare(&me.http, &me.hw, &model, hints, &tx).await;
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
                    me.endpoint.send_replace(Some(server.endpoint()));
                    let id = server.model.clone();
                    *hold(&me.engine) = Some(server);
                    let _ = app.emit("ready", id);
                }
                // Its server is asleep and couldn't be woken: say so, and try again shortly.
                Err(e) if e.downcast_ref::<twyn::servers::Asleep>().is_some() => {
                    hold(&me.asleep_since).get_or_insert_with(std::time::Instant::now);
                    let _ = app.emit("asleep", e.to_string());
                }
                Err(e) => {
                    log_error(&e);
                    let _ = app.emit("setup_error", format!("{e:#}"));
                }
            }
        });
        *hold(&self.setup) = Some(task);
    }

    /// Stop downloading or loading a model (a download resumes later).
    pub fn cancel_setup(&self) {
        if let Some(t) = hold(&self.setup).take() {
            t.abort();
        }
    }

    /// Restart the engine if it ever stops, and run due routines. Runs while the app is open.
    pub fn watch(self: &Arc<Self>, app: &AppHandle) {
        let (me, app) = (self.clone(), app.clone());
        tokio::spawn(async move {
            let mut ticker = routines::Ticker::default();
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let died = hold(&me.engine).as_mut().is_some_and(|e| !e.alive());
                // An asleep server is knocked on again every few seconds until it answers.
                let retry = hold(&me.asleep_since).is_some_and(|t| t.elapsed().as_secs() % 6 == 0);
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
                    *db = store::open()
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
    pub fn send(self: &Arc<Self>, app: &AppHandle, chat: i64, said: Option<String>) -> Result<()> {
        let mut run = hold(&self.run);
        if run.as_ref().is_some_and(|(_, t)| !t.is_finished()) {
            bail!("Your twyn is still answering");
        }
        let (me, window) = (self.clone(), app.clone());
        let task = tokio::spawn(async move {
            let emit = |e: RunEvent| {
                let _ = window.emit("run", json!({"chat": chat, "event": e}));
            };
            me.check_awake(&window).await;
            if let Err(e) = me.answer(chat, said.clone(), &emit).await {
                log_error(&e);
                emit(RunEvent::Failed {
                    message: format!("{e:#}"),
                });
            }
            hold(&me.run).take();
        });
        *run = Some((chat, task));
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
        said: Option<String>,
        emit: &(dyn Fn(RunEvent) + Sync),
    ) -> Result<()> {
        let mut ready = self.endpoint.subscribe();
        if ready.borrow().is_none() {
            emit(RunEvent::Waiting);
        }
        let at = ready
            .wait_for(Option::is_some)
            .await
            .context("Twyn is closing")?
            .clone()
            .unwrap();
        let (turns, memory) = {
            let db = self.db();
            let turns = store::turns(&db, chat)?;
            (turns, store::memory(&db, chat, at.context).0)
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let opener = said.is_none();
        let worker = {
            let (http, at, said) = (self.http.clone(), at.clone(), said.clone());
            tokio::spawn(async move {
                let res = match &said {
                    None => local::greet(&http, &at, &turns, &memory, &tx).await,
                    Some(said) => {
                        let messages = local::context_with(&turns, said, &memory);
                        local::agent(http, at, messages, &tx).await
                    }
                };
                let _ = tx.send(Update::Done(res));
            })
        };
        let mut reply = String::new();
        let started = std::time::Instant::now();
        {
            let mut d = hold(&self.debug);
            d.requests += 1;
            d.last = None;
            d.first_word_ms = None;
        }
        let result = loop {
            let Some(u) = rx.recv().await else {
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
                    local::reply::step(&mut reply, &s);
                    emit(RunEvent::Step { line: s });
                }
                Update::Tool {
                    id,
                    kind,
                    target,
                    phase,
                } => emit(RunEvent::Tool {
                    id,
                    tool: kind,
                    target,
                    phase,
                }),
                Update::Activity(tools::Activity::Visit { url }) => emit(RunEvent::Visit { url }),
                Update::Activity(tools::Activity::Read { .. }) => {}
                Update::Ask { label, sudo, reply } => {
                    let id = self.id();
                    let password = sudo && hold(&self.sudo).is_none();
                    hold(&self.asks).insert(id, reply);
                    emit(RunEvent::Ask {
                        id,
                        label,
                        password,
                    });
                }
                Update::Routine(p, reply) => {
                    let id = self.id();
                    emit(RunEvent::Routine {
                        id,
                        when: p.when.clone(),
                        action: p.action.clone(),
                        message: p.message.clone(),
                    });
                    hold(&self.proposals).insert(id, (p, reply));
                }
                Update::Log(l) => hold(&self.debug).log(l),
                Update::Stats(v) => hold(&self.debug).last = Some(v),
                Update::Done(r) => break r,
            }
        };
        let _ = worker.await;
        if reply.trim().is_empty() {
            // A greeting that didn't come: the chat simply starts with the user.
            if opener {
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
        let saved = {
            let mut db = self.db();
            let mut c = store::chat(&db, chat)?;
            store::add_turn(&mut db, &mut c, &said, &reply)?;
            store::compact(&db, &c, at.clone());
            c
        };
        store::learn(&said, at);
        emit(RunEvent::Done { chat: saved });
        Ok(())
    }

    /// Stop the chat being answered.
    pub fn stop(&self) {
        if let Some((_, t)) = hold(&self.run).take() {
            t.abort();
        }
        // Questions nobody will answer now count as declined.
        hold(&self.asks).clear();
        hold(&self.proposals).clear();
    }

    /// The user's answer to an approval. A typed sudo password is kept for this session.
    pub fn answer_ask(&self, id: u64, approve: bool, password: Option<String>) {
        let Some(reply) = hold(&self.asks).remove(&id) else {
            return;
        };
        if !approve {
            let _ = reply.send(None);
            return;
        }
        let mut sudo = hold(&self.sudo);
        if let Some(p) = password.filter(|p| !p.is_empty()) {
            *sudo = Some(p);
        }
        let _ = reply.send(Some(sudo.clone().unwrap_or_default()));
    }

    /// The user's answer to a proposed routine. Returns whether it was saved.
    pub fn answer_routine(&self, id: u64, approve: bool) -> Result<bool> {
        let Some((p, reply)) = hold(&self.proposals).remove(&id) else {
            return Ok(false);
        };
        let saved = routines::decide(&self.db(), &p, approve);
        let _ = reply.send(*saved.as_ref().unwrap_or(&false));
        saved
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
        *hold(&self.sudo) = None;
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
