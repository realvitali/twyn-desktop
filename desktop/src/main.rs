//! Twyn's desktop app: the same Twyn as the terminal app, in a window, installed with one
//! click. The window (`ui/`) is plain HTML, CSS and JavaScript; everything it does goes
//! through the commands below, backed by the shared core.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod state;
mod usage;

use serde::Serialize;
use state::Twyn;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;
use twyn::{
    changelog, hardware::GB, intro, log_error, models, persona, report, servers, store, update,
};

/// Errors reach the window as plain text.
type Res<T> = Result<T, String>;
fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize)]
struct Boot {
    version: &'static str,
    /// First run (or after a factory reset): show the onboarding.
    fresh: bool,
    /// Another Twyn (the terminal app, or a second window) is already open.
    busy_elsewhere: bool,
    name: Option<String>,
    model: String,
    model_label: String,
    /// Your twyn's body: its solid and the colour of its light.
    shape: String,
    color: String,
    chats: Vec<ChatItem>,
    auto_update: bool,
    /// A computer without a graphics card for AI and little memory: lighter visuals suit it.
    modest: bool,
}

#[derive(Serialize)]
struct ChatItem {
    id: i64,
    title: String,
    updated: i64,
}

fn chat_items(t: &Twyn) -> Res<Vec<ChatItem>> {
    Ok(store::chats(&t.db())
        .map_err(text)?
        .into_iter()
        .map(|c| ChatItem {
            id: c.id,
            title: c.title,
            updated: c.updated,
        })
        .collect())
}

/// A twyn's body for a model: its solid and the colour of its light.
fn look(id: &str) -> (String, String) {
    let m = models::catalog()
        .into_iter()
        .find(|m| m.id == id)
        .or_else(|| servers::get(id).map(|f| servers::as_choice(&f)));
    match m {
        Some(m) if !m.shape.is_empty() => (m.shape, m.color),
        _ => ("icosahedron".into(), "#9fe0ff".into()),
    }
}

/// A model's name for people.
fn label(id: &str) -> String {
    models::catalog()
        .into_iter()
        .find(|m| m.id == id)
        .map(|m| format!("{} · {}", m.title, m.label))
        .or_else(|| servers::get(id).map(|f| format!("{} · {}", f.api_model, f.app)))
        .unwrap_or_else(|| id.to_string())
}

/// Called once the window has loaded: what to show first. Starts the model when the user
/// already has one.
#[tauri::command]
async fn boot(app: AppHandle, t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>) -> Res<Boot> {
    // Models the user already runs elsewhere (TabbyAPI, Ollama, LM Studio) can be used as is.
    servers::remember(store::known_servers(&t.db()));
    servers::detect(&t.http).await;
    let fresh = store::get(&t.db(), "intro_seen").is_none();
    let busy_elsewhere = lock.0.is_none();
    if !fresh && !busy_elsewhere {
        t.ensure_engine(&app);
    }
    let auto_update = update::automatic(&t.db());
    if update::due(&t.db()) {
        let (t, app) = (t.inner().clone(), app.clone());
        tauri::async_runtime::spawn(async move {
            if let Ok(Some(found)) = check(&t).await {
                let _ = app.emit("update_available", found);
            }
        });
    }
    let model = t.model();
    let (shape, color) = look(&model);
    Ok(Boot {
        shape,
        color,
        version: changelog::VERSION,
        fresh,
        busy_elsewhere,
        name: t.name(),
        model_label: label(&model),
        model,
        chats: chat_items(&t)?,
        auto_update,
        modest: !twyn::engine::uses_gpu(&t.hw) && t.hw.ram_gb <= 8.0,
    })
}

/// Your twyn as it is now: name, model and body (after switching models, say).
#[tauri::command]
fn look_now(t: State<'_, Arc<Twyn>>) -> serde_json::Value {
    let model = t.model();
    let (shape, color) = look(&model);
    serde_json::json!({"name": t.name(), "model": model, "model_label": label(&model), "shape": shape, "color": color})
}

// ── First run ────────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct Intro {
    scan: Vec<intro::ScanItem>,
    plain: Vec<String>,
    tier: Option<String>,
    choices: Vec<Choice>,
    recommended: String,
}

#[derive(Serialize)]
struct Choice {
    id: String,
    label: String,
    title: String,
    blurb: String,
    shape: String,
    color: String,
    sources: String,
    gb: f64,
    skills: Vec<intro::Skill>,
    served: Vec<(&'static str, String)>,
}

fn choice(t: &Twyn, m: &models::CatalogModel) -> Choice {
    Choice {
        id: m.id.clone(),
        label: m.label.clone(),
        title: m.title.clone(),
        blurb: m.blurb.clone(),
        shape: m.shape.clone(),
        color: m.color.clone(),
        sources: m.sources.clone(),
        gb: m.bytes as f64 / GB,
        skills: intro::skills(&t.hw, m),
        served: intro::served_facts(m),
    }
}

#[tauri::command]
fn intro(t: State<'_, Arc<Twyn>>) -> Intro {
    let (choices, recommended) = intro::choices(&t.hw);
    Intro {
        scan: intro::scan(&t.hw),
        plain: t.hw.plain(),
        tier: intro::tier_line(&t.hw),
        choices: choices.iter().map(|m| choice(&t, m)).collect(),
        recommended,
    }
}

/// Choose a model and get it ready (downloading it if needed).
#[tauri::command]
fn use_model(app: AppHandle, t: State<'_, Arc<Twyn>>, id: String) -> Res<()> {
    t.use_model(&app, &id).map_err(text)
}

#[tauri::command]
fn cancel_setup(t: State<'_, Arc<Twyn>>) {
    t.cancel_setup();
}

#[tauri::command]
fn retry_setup(app: AppHandle, t: State<'_, Arc<Twyn>>) {
    t.ensure_engine(&app);
}

/// The twyn is named: save who it is and finish the first run.
#[tauri::command]
fn finish_intro(t: State<'_, Arc<Twyn>>, name: String) -> Res<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give your twyn a name".into());
    }
    persona::set_name(&t.model(), name).map_err(text)?;
    store::set(&t.db(), "intro_seen", "1").map_err(text)
}

#[tauri::command]
fn rename(t: State<'_, Arc<Twyn>>, name: String) -> Res<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give your twyn a name".into());
    }
    persona::set_name(&t.model(), name).map_err(text)
}

// ── Models ───────────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct ModelRow {
    id: String,
    label: String,
    tier: String,
    gb: f64,
    installed: bool,
    fits: bool,
    recommended: bool,
    current: bool,
    /// Served by another app on this computer or network.
    served_by: Option<&'static str>,
}

/// Every model Twyn knows: the catalog (smallest first), models other apps serve, and model
/// files the user added themselves.
#[tauri::command]
fn model_list(t: State<'_, Arc<Twyn>>) -> Vec<ModelRow> {
    let budget = t.hw.model_budget_gb();
    let best = models::recommend(&t.hw).id;
    let installed = models::installed();
    let current = t.model();
    let mut rows: Vec<ModelRow> = models::catalog()
        .into_iter()
        .map(|m| ModelRow {
            installed: installed.iter().any(|i| i.name == m.id),
            fits: models::needed_gb(m.bytes) <= budget,
            recommended: m.id == best,
            current: m.id == current,
            label: format!("{} · {}", m.title, m.label),
            tier: m.tier.clone(),
            gb: m.bytes as f64 / GB,
            served_by: None,
            id: m.id,
        })
        .collect();
    rows.sort_by(|a, b| a.gb.total_cmp(&b.gb));
    for f in servers::found() {
        rows.push(ModelRow {
            label: format!("{} · {}", f.api_model, f.app),
            tier: String::new(),
            gb: f.bytes as f64 / GB,
            installed: true,
            fits: true,
            recommended: false,
            current: f.id == current,
            served_by: Some(f.app),
            id: f.id,
        });
    }
    for m in installed {
        if !rows.iter().any(|r| r.id == m.name) {
            rows.push(ModelRow {
                label: m.name.clone(),
                tier: String::new(),
                gb: m.bytes as f64 / GB,
                installed: true,
                fits: models::needed_gb(m.bytes) <= budget,
                recommended: false,
                current: m.name == current,
                served_by: None,
                id: m.name,
            });
        }
    }
    rows
}

#[tauri::command]
fn remove_model(t: State<'_, Arc<Twyn>>, id: String) -> Res<()> {
    if id == t.model() {
        return Err("That's the model you're using. Switch to another one first.".into());
    }
    if let Some(m) = models::installed().into_iter().find(|m| m.name == id) {
        for f in &m.files {
            std::fs::remove_file(f).map_err(text)?;
        }
    }
    Ok(())
}

// ── Chats ────────────────────────────────────────────────────────────────────

#[tauri::command]
fn chats(t: State<'_, Arc<Twyn>>) -> Res<Vec<ChatItem>> {
    chat_items(&t)
}

#[tauri::command]
fn open_chat(t: State<'_, Arc<Twyn>>, id: i64) -> Res<store::Chat> {
    store::chat(&t.db(), id).map_err(text)
}

#[tauri::command]
fn new_chat(t: State<'_, Arc<Twyn>>) -> Res<store::Chat> {
    store::new_chat(&t.db()).map_err(text)
}

/// The twyn opens a fresh chat in its own words.
#[tauri::command]
fn greet(app: AppHandle, t: State<'_, Arc<Twyn>>, chat: i64) -> Res<()> {
    t.send(&app, chat, None).map_err(text)
}

#[tauri::command]
fn delete_chat(t: State<'_, Arc<Twyn>>, id: i64) -> Res<()> {
    store::delete_chat(&t.db(), id).map_err(text)
}

#[tauri::command]
fn send(app: AppHandle, t: State<'_, Arc<Twyn>>, chat: i64, message: String) -> Res<()> {
    if message.trim().is_empty() {
        return Ok(());
    }
    t.send(&app, chat, Some(message)).map_err(text)
}

#[tauri::command]
fn stop(t: State<'_, Arc<Twyn>>) {
    t.stop();
}

#[tauri::command]
fn answer(t: State<'_, Arc<Twyn>>, id: u64, approve: bool, password: Option<String>) {
    t.answer_ask(id, approve, password);
}

#[tauri::command]
fn answer_routine(t: State<'_, Arc<Twyn>>, id: u64, approve: bool) -> Res<bool> {
    t.answer_routine(id, approve).map_err(text)
}

// ── Me and Settings ──────────────────────────────────────────────────────────

#[tauri::command]
fn me() -> String {
    persona::me()
}

#[tauri::command]
fn save_me(content: String) -> Res<()> {
    persona::save_me(&content).map_err(text)
}

#[derive(Serialize)]
struct Settings {
    name: Option<String>,
    model: String,
    model_label: String,
    version: &'static str,
    auto_update: bool,
    changelog: &'static str,
    hardware: String,
}

#[tauri::command]
fn settings(t: State<'_, Arc<Twyn>>) -> Settings {
    let model = t.model();
    Settings {
        name: t.name(),
        model_label: label(&model),
        model,
        version: changelog::VERSION,
        auto_update: update::automatic(&t.db()),
        changelog: changelog::CHANGELOG,
        hardware: t.hw.summary(),
    }
}

#[tauri::command]
fn set_auto_update(t: State<'_, Arc<Twyn>>, on: bool) -> Res<()> {
    update::set_automatic(&t.db(), on).map_err(text)
}

/// Save a problem report (no chats or Me page) and copy it. Returns where it was saved.
#[tauri::command]
fn problem_report() -> (String, bool) {
    let (path, copied) = report::send(None);
    (path.display().to_string(), copied)
}

#[tauri::command]
fn feedback() -> Res<()> {
    tauri_plugin_opener::open_url(report::feedback_url(), None::<&str>).map_err(text)
}

/// Open a link from a reply or a release page in the browser. Only web links.
#[tauri::command]
fn open_link(url: String) -> Res<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only web links open from here".into());
    }
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(text)
}

#[tauri::command]
async fn factory_reset(t: State<'_, Arc<Twyn>>) -> Res<()> {
    t.factory_reset().await.map_err(text)
}

// ── Debug ────────────────────────────────────────────────────────────────────

/// Everything the debug screen shows, sampled now.
#[tauri::command]
async fn debug_snapshot(
    t: State<'_, Arc<Twyn>>,
    sys: State<'_, std::sync::Mutex<sysinfo::System>>,
) -> Res<serde_json::Value> {
    let gpu = twyn::sensors::gpu().await;
    let (cpu, ram_used, ram_total) = {
        let mut s = sys.lock().unwrap_or_else(|e| e.into_inner());
        s.refresh_cpu_usage();
        s.refresh_memory();
        (s.global_cpu_usage(), s.used_memory(), s.total_memory())
    };
    let data = twyn::engine::data_dir();
    let disk = fs2::free_space(&data).ok();
    let disk_total = fs2::total_space(&data).ok();
    let engine = t
        .engine_info()
        .map(|(model, variant, drafting, context, url)| {
            serde_json::json!({
                "model": model, "label": label(&model), "runs_on": twyn::engine::describe(&variant),
                "variant": variant, "drafting": drafting, "context": context, "url": url,
            })
        });
    let d = t.debug.lock().unwrap_or_else(|e| e.into_inner());
    let used = d.last.as_ref().and_then(twyn::sensors::context_tokens);
    Ok(serde_json::json!({
        "engine": engine,
        "last": d.last,
        "context_used": used,
        "first_word_ms": d.first_word_ms,
        "requests": d.requests,
        "errors": d.errors,
        "log": d.log.iter().take(150).collect::<Vec<_>>(),
        "cpu": cpu,
        "ram_used_gb": ram_used as f64 / GB,
        "ram_total_gb": ram_total as f64 / GB,
        "gpu": gpu,
        "disk_free_gb": disk.map(|b| b as f64 / GB),
        "disk_total_gb": disk_total.map(|b| b as f64 / GB),
        "cpu_name": t.hw.cpu,
        "running": t.running(),
        "setting_up": t.setting_up(),
        "data_dir": data.display().to_string(),
        "hardware": t.hw.summary(),
    }))
}

/// The app's own use of the processor, memory and graphics card since the last call: the
/// window measures it with and without performance mode to show what that mode saves.
#[tauri::command]
async fn app_usage(meter: State<'_, std::sync::Mutex<usage::Meter>>) -> Res<usage::Usage> {
    let (pids, mut now) = meter.lock().unwrap_or_else(|e| e.into_inner()).sample();
    now.gpu = usage::gpu(&pids).await;
    Ok(now)
}

/// Problems in the window itself (a sound that won't load, a script error) go to twyn.log,
/// where problem reports pick them up.
#[tauri::command]
fn ui_log(message: String) {
    let short: String = message.chars().take(500).collect();
    log_error(&anyhow::anyhow!("window: {short}"));
}

// ── Updates ──────────────────────────────────────────────────────────────────

#[derive(Serialize, Clone)]
struct Found {
    version: String,
    notes: String,
    page: String,
    /// The release has an installer update for this app.
    installable: bool,
}

async fn check(t: &Twyn) -> anyhow::Result<Option<Found>> {
    let found = update::check(&t.http).await;
    update::checked(&t.db())?;
    let found = found?;
    *t.release.lock().unwrap_or_else(|e| e.into_inner()) = found.clone();
    Ok(found.map(|r| Found {
        installable: r.desktop_manifest.is_some(),
        version: r.version,
        notes: r.notes,
        page: r.page,
    }))
}

#[tauri::command]
async fn check_update(t: State<'_, Arc<Twyn>>) -> Res<Option<Found>> {
    check(&t).await.map_err(|e| format!("{e:#}"))
}

/// Download the new version's installer, check its signature, install it and restart.
/// Progress goes to the window as `update_progress` events (a percent).
#[tauri::command]
async fn install_update(app: AppHandle, t: State<'_, Arc<Twyn>>) -> Res<()> {
    let manifest = t
        .release
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|r| r.desktop_manifest.clone())
        .ok_or("No update to install. Check for updates first.")?;
    let url = manifest.parse().map_err(text)?;
    let found = app
        .updater_builder()
        .endpoints(vec![url])
        .map_err(text)?
        .build()
        .map_err(text)?
        .check()
        .await
        .map_err(text)?
        .ok_or("This version is already installed")?;
    let mut done = 0u64;
    let progress = app.clone();
    found
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                if let Some(p) = total.and_then(|t| (done * 100).checked_div(t)) {
                    let _ = progress.emit("update_progress", p);
                }
            },
            || {},
        )
        .await
        .map_err(|e| format!("Couldn't install the update: {e}"))?;
    t.shutdown();
    app.restart()
}

/// Holds the one-Twyn-at-a-time lock while the app runs (None when another copy has it).
struct Lock(Option<std::fs::File>);

fn main() {
    // The report is saved to the Desktop and copied; the next start can carry on as usual.
    twyn::report::install_crash_handler(|_, _| {});
    // One runtime for Tauri and for Twyn's own background work, entered on the main thread
    // too, where the window's quick commands run.
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Twyn couldn't start: {e}");
            std::process::exit(1);
        }
    };
    tauri::async_runtime::set(runtime.handle().clone());
    let _entered = runtime.enter();
    let db = match store::open() {
        Ok(db) => db,
        Err(e) => {
            log_error(&e);
            eprintln!("Twyn couldn't open its data folder: {e:#}");
            std::process::exit(1);
        }
    };
    let lock = Lock(store::lock().ok().flatten());
    if lock.0.is_some()
        && let Err(e) = store::tidy(&db)
    {
        log_error(&e);
    }
    let hw = twyn::hardware::Hardware::detect();
    let state = match Twyn::new(db, hw) {
        Ok(s) => s,
        Err(e) => {
            log_error(&e);
            std::process::exit(1);
        }
    };
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        // Its release key is in tauri.conf.json (kept equal to release-key.pub by a test).
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state.clone())
        .manage(std::sync::Mutex::new(sysinfo::System::new()))
        .manage(std::sync::Mutex::new(usage::Meter::new()))
        .manage(lock)
        .setup(move |app| {
            // Only the copy holding the lock runs the engine and routines.
            if app.state::<Lock>().0.is_some() {
                state.watch(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            boot,
            intro,
            use_model,
            cancel_setup,
            retry_setup,
            finish_intro,
            rename,
            model_list,
            remove_model,
            chats,
            open_chat,
            new_chat,
            greet,
            delete_chat,
            send,
            stop,
            answer,
            answer_routine,
            me,
            save_me,
            settings,
            set_auto_update,
            problem_report,
            feedback,
            open_link,
            factory_reset,
            check_update,
            install_update,
            debug_snapshot,
            app_usage,
            look_now,
            ui_log,
        ])
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                app.state::<Arc<Twyn>>().shutdown();
            }
        }),
        Err(e) => {
            log_error(&anyhow::anyhow!("starting the window: {e}"));
            eprintln!("Twyn couldn't open its window: {e}");
            std::process::exit(1);
        }
    }
}
