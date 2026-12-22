//! Twyn's desktop app: the same Twyn as the terminal app, in a window, installed with one
//! click. The window (`ui/`) is plain HTML, CSS and JavaScript; everything it does goes
//! through the commands below, backed by the shared core.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod companion;
mod composer;
mod resources;
mod state;
mod usage;

use serde::Serialize;
use state::Twyn;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;
use twyn::{
    changelog, hardware::GB, intro, lockdown, log_error, models, persona, report, servers, store,
    update,
};

/// Errors reach the window as plain text.
type Res<T> = Result<T, String>;
fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize)]
struct Boot {
    show_tour: bool,
    tour: Vec<twyn::tour::Scene>,
    tour_preview: bool,
    lockdown: bool,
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
    auto_update: bool,
    auto_mode: bool,
    permission_mode: &'static str,
    /// A computer without a graphics card for AI and little memory: lighter visuals suit it.
    modest: bool,
    software_rendering: bool,
    user_services: bool,
}

#[derive(Serialize)]
struct ChatItem {
    id: i64,
    title: String,
    updated: i64,
    pinned: bool,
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
        .or_else(|| servers::get(id).map(|f| format!("{} · {} · {}", f.api_model, f.app, f.url)))
        .unwrap_or_else(|| id.to_string())
}

/// Called once the window has loaded: what to show first. Starts the model when the user
/// already has one.
#[tauri::command]
async fn boot(app: AppHandle, t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>) -> Res<Boot> {
    // Models the user already runs elsewhere (TabbyAPI, Ollama, LM Studio) can be used as is.
    if lock.0.is_some() {
        servers::remember(store::known_servers(&t.db()));
        servers::detect(&t.http).await;
    }
    let locked = lockdown::enabled();
    let fresh = !locked && store::get(&t.db(), "intro_seen").is_none();
    let busy_elsewhere = lock.0.is_none();
    if !fresh && !busy_elsewhere && lockdown::model_allowed(&t.model()) {
        t.ensure_engine(&app);
    }
    let auto_update = update::automatic(&t.db());
    if !locked && !busy_elsewhere && update::due(&t.db()) {
        let (t, app) = (t.inner().clone(), app.clone());
        tauri::async_runtime::spawn(async move {
            if let Ok(Some(found)) = check(&t).await {
                let _ = app.emit("update_available", found);
            }
        });
    }
    let model = t.model();
    let (shape, color) = look(&model);
    let show_tour = twyn::tour::pending(&t.db());
    let preview = if cfg!(debug_assertions) && std::env::var_os("TWYN_PREVIEW").is_some() {
        std::env::var("TWYN_TOUR_NOTES")
            .ok()
            .map(|notes| twyn::tour::generate(&notes))
    } else {
        None
    };
    Ok(Boot {
        show_tour: show_tour || preview.is_some(),
        tour_preview: preview.is_some(),
        tour: preview.unwrap_or_else(|| twyn::tour::SCENES.clone()),
        lockdown: locked,
        shape,
        color,
        version: changelog::VERSION,
        fresh,
        busy_elsewhere,
        name: t.name(),
        model_label: label(&model),
        model,
        auto_update,
        auto_mode: !locked && twyn::tools::auto(),
        permission_mode: twyn::tools::permission_mode(),
        modest: !twyn::engine::uses_gpu(&t.hw) && t.hw.ram_gb <= 8.0,
        software_rendering: composer::software_rendering(),
        user_services: cfg!(target_os = "linux"),
    })
}

/// Your twyn as it is now: name, model and body (after switching models, say).
#[tauri::command]
fn look_now(t: State<'_, Arc<Twyn>>) -> serde_json::Value {
    let model = t.model();
    let (shape, color) = look(&model);
    serde_json::json!({"name": t.name(), "model": model, "model_label": label(&model), "shape": shape, "color": color, "auto_mode": !lockdown::enabled() && twyn::tools::auto(), "permission_mode":twyn::tools::permission_mode()})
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
fn use_model(
    app: AppHandle,
    t: State<'_, Arc<Twyn>>,
    lock: State<'_, Lock>,
    id: String,
) -> Res<()> {
    lock.require_active()?;
    t.use_model(&app, &id).map_err(text)
}

#[tauri::command]
fn network_servers(t: State<'_, Arc<Twyn>>) -> serde_json::Value {
    let saved = servers::app_of(&t.model()).and_then(servers::saved_for_review);
    serde_json::json!({"urls": servers::pending(), "warning": servers::DISCLOSURE,"saved":saved})
}

#[tauri::command]
async fn approve_server(t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>, url: String) -> Res<()> {
    lock.require_active()?;
    servers::approve(&url).map_err(text)?;
    if servers::detect(&t.http).await.iter().any(|f| f.url == url) {
        Ok(())
    } else {
        Err("Approved for this session, but no new models answered at that address.".into())
    }
}

#[tauri::command]
fn cancel_setup(t: State<'_, Arc<Twyn>>) -> Res<()> {
    t.unchoose().map_err(text)
}

#[tauri::command]
fn retry_setup(app: AppHandle, t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>) -> Res<()> {
    lock.require_active()?;
    if t.model().is_empty() || !lockdown::model_allowed(&t.model()) {
        return Err("Choose an available model in Models first.".into());
    }
    t.ensure_engine(&app);
    Ok(())
}

#[tauri::command]
async fn connect_local_port(
    app: AppHandle,
    t: State<'_, Arc<Twyn>>,
    lock: State<'_, Lock>,
    id: String,
    port: u16,
) -> Res<()> {
    lock.require_active()?;
    if t.model() != id || t.ready() {
        return Err("The selected model changed or is already connected.".into());
    }
    let found = servers::check_local_port(&id, port).await.map_err(text)?;
    if !lockdown::model_allowed(&id) {
        return Err("Choose a local model first.".into());
    }
    if t.model() != id || t.ready() {
        return Err("The selected model changed or is already connected.".into());
    }
    let mut known = store::known_servers(&t.db());
    known.retain(|(url, _)| url != &found.url);
    known.insert(0, (found.url, found.app.to_string()));
    known.truncate(8);
    servers::remember(known);
    // Only store a new address on disk after normal preparation succeeds.
    t.cancel_setup();
    t.ensure_engine(&app);
    Ok(())
}

/// The twyn is named: save who it is and finish the first run.
#[tauri::command]
fn finish_intro(t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>, name: String) -> Res<()> {
    lock.require_active()?;
    let name = name.trim();
    if name.is_empty() {
        return Err("Give your twyn a name".into());
    }
    persona::set_name(&t.model(), name).map_err(text)?;
    twyn::tour::dismiss(&t.db()).map_err(text)?;
    store::set(&t.db(), "intro_seen", "1").map_err(text)
}

#[tauri::command]
fn dismiss_tour(t: State<'_, Arc<Twyn>>) -> Res<()> {
    twyn::tour::dismiss(&t.db()).map_err(text)
}

#[tauri::command]
fn rename(t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>, name: String) -> Res<()> {
    lock.require_active()?;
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
    let best = models::recommended_id(&t.hw, &t.db());
    let installed = models::installed();
    let current = t.model();
    let mut rows: Vec<ModelRow> = models::catalog()
        .into_iter()
        .map(|m| ModelRow {
            installed: installed.iter().any(|i| i.name == m.id),
            fits: models::needed_gb(m.total_bytes()) <= budget,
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
            label: format!(
                "{} · {} · {} · {}",
                f.api_model,
                f.app,
                if f.local { "loopback" } else { "network" },
                f.url
            ),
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
    if let Some(provider) = servers::app_of(&current)
        && !rows.iter().any(|r| r.current)
    {
        rows.push(ModelRow {
            label: format!("{} · {provider}", current.split_once(':').unwrap().1),
            tier: String::new(),
            gb: 0.,
            installed: true,
            fits: true,
            recommended: false,
            current: true,
            served_by: Some(provider),
            id: current.clone(),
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
    if lockdown::enabled() {
        rows.retain(|r| r.installed && lockdown::model_allowed(&r.id));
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
        models::prune_helpers();
    }
    Ok(())
}

// ── Chats ────────────────────────────────────────────────────────────────────

#[tauri::command]
fn chats(t: State<'_, Arc<Twyn>>) -> Res<Vec<ChatItem>> {
    let db = t.db();
    let mut stmt = db
        .prepare("SELECT id,title,updated,pinned FROM chat ORDER BY updated DESC,id DESC")
        .map_err(text)?;
    stmt.query_map([], |r| {
        Ok(ChatItem {
            id: r.get(0)?,
            title: r.get(1)?,
            updated: r.get(2)?,
            pinned: r.get(3)?,
        })
    })
    .map_err(text)?
    .collect::<rusqlite::Result<_>>()
    .map_err(text)
}

#[tauri::command]
async fn search_chats(query: String, scope: Option<i64>) -> Res<Vec<store::ChatMatch>> {
    tokio::task::spawn_blocking(move || {
        let db = store::reopen().map_err(text)?;
        store::search_chats(&db, &query, scope).map_err(text)
    })
    .await
    .map_err(text)?
}

#[tauri::command]
fn save_draft(t: State<'_, Arc<Twyn>>, id: i64, draft: String) -> Res<()> {
    store::set_draft(&t.db(), id, &draft).map_err(text)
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
fn greet(app: AppHandle, t: State<'_, Arc<Twyn>>, chat: i64, turn: u64) -> Res<()> {
    t.send(&app, chat, None, turn).map_err(text)
}

#[tauri::command]
fn pin_chat(t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>, id: i64, pinned: bool) -> Res<()> {
    lock.require_active()?;
    store::pin_chat(&t.db(), id, pinned).map_err(text)
}

#[tauri::command]
fn delete_chat(t: State<'_, Arc<Twyn>>, id: i64) -> Res<()> {
    if t.running() {
        return Err("Stop the current reply before deleting a chat.".into());
    }
    let db = t.db();
    store::delete_chat(&db, id).map_err(text)?;
    #[cfg(target_os = "linux")]
    {
        let mut desktop = t.desktop_thread.lock().unwrap();
        if *desktop == Some(id) {
            *desktop = None;
        }
        companion::changed(-1);
    }
    Ok(())
}

#[tauri::command]
fn send(app: AppHandle, t: State<'_, Arc<Twyn>>, chat: i64, message: String, turn: u64) -> Res<()> {
    if message.trim().is_empty() {
        return Ok(());
    }
    t.send(&app, chat, Some(message), turn).map_err(text)
}

#[tauri::command]
fn tool_receipts(t: State<'_, Arc<Twyn>>, unresolved: bool) -> Res<Vec<String>> {
    twyn::activity::list(&t.db(), unresolved).map_err(text)
}

#[tauri::command]
async fn stop(t: State<'_, Arc<Twyn>>, chat: i64, turn: u64) -> Res<bool> {
    Ok(t.stop_turn(chat, turn).await)
}

#[tauri::command]
fn answer(t: State<'_, Arc<Twyn>>, id: u64, approve: bool) {
    t.answer_ask(id, approve);
}

#[tauri::command]
fn answer_routine(t: State<'_, Arc<Twyn>>, id: u64, approve: bool) -> Res<bool> {
    t.answer_routine(id, approve).map_err(text)
}

#[tauri::command]
fn list_routines(t: State<'_, Arc<Twyn>>) -> Res<serde_json::Value> {
    let db = t.db();
    Ok(serde_json::json!({
        "routines": twyn::routines::list(&db).map_err(text)?,
        "activity": twyn::routines::activity(&db, 10).map_err(text)?,
    }))
}

#[tauri::command]
fn pause_routine(t: State<'_, Arc<Twyn>>, id: i64, paused: bool) -> Res<()> {
    twyn::routines::set_paused(&t.db(), id, paused).map_err(text)
}

#[tauri::command]
fn delete_routine(t: State<'_, Arc<Twyn>>, id: i64) -> Res<()> {
    twyn::routines::delete(&t.db(), id).map_err(text)
}

// ── Me and Settings ──────────────────────────────────────────────────────────

#[tauri::command]
fn me() -> String {
    persona::me()
}

#[tauri::command]
fn save_me(lock: State<'_, Lock>, content: String) -> Res<()> {
    lock.require_active()?;
    persona::save_me(&content).map_err(text)
}

#[derive(Serialize)]
struct Settings {
    permission_mode: &'static str,
    research: twyn::research::Depth,
    lockdown: bool,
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
        permission_mode: if lockdown::enabled() {
            "safe"
        } else {
            twyn::tools::permission_mode()
        },
        research: twyn::research::current(),
        lockdown: lockdown::enabled(),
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
fn set_lockdown(app: AppHandle, t: State<'_, Arc<Twyn>>, on: bool) -> Res<()> {
    let saved = lockdown::set(on);
    t.sync_lockdown(&app);
    saved.map_err(text)
}

#[tauri::command]
fn set_research(t: State<'_, Arc<Twyn>>, depth: twyn::research::Depth) -> Res<()> {
    twyn::research::save(&t.db(), depth).map_err(text)
}

#[tauri::command]
fn abilities(t: State<'_, Arc<Twyn>>) -> Res<serde_json::Value> {
    let blocked: Vec<_> = twyn::tools::names()
        .filter(|n| !lockdown::allows_tool(n))
        .collect();
    let rules = twyn::tools::names()
        .map(|n| (n, twyn::abilities::mode(n)))
        .collect::<std::collections::BTreeMap<_, _>>();
    Ok(
        serde_json::json!({"blocked":blocked,"rules":rules,"skills":twyn::abilities::skills(&t.db()).map_err(text)?,"auto":!lockdown::enabled() && twyn::tools::auto()}),
    )
}

#[tauri::command]
fn preview_ability(t: State<'_, Arc<Twyn>>, name: String) {
    if !t.running() && lockdown::allows_tool(&name) {
        #[cfg(target_os = "linux")]
        companion::animate(twyn::tools::ToolKind::of(&name));
    }
}

#[tauri::command]
fn change_ability(t: State<'_, Arc<Twyn>>, name: String, mode: twyn::abilities::Mode) -> Res<()> {
    if !lockdown::allows_tool(&name) {
        return Err("This ability is paused in Lockdown.".into());
    }
    if t.running() {
        return Err("Wait for this answer to finish or stop it first.".into());
    }
    twyn::abilities::set(&t.db(), &name, mode).map_err(text)
}

#[tauri::command]
fn change_skill(t: State<'_, Arc<Twyn>>, action: String, value: String) -> Res<()> {
    twyn::abilities::update_skill(&t.db(), &action, &value).map_err(text)
}

#[tauri::command]
fn auto_warning(model: String) -> &'static str {
    twyn::tools::auto_warning(&model)
}

#[tauri::command]
fn set_auto_mode(t: State<'_, Arc<Twyn>>, model: String, mode: String) -> Res<()> {
    lockdown::require_online().map_err(text)?;
    if model != t.model() || model.is_empty() {
        return Err("Choose a model first.".into());
    }
    twyn::tools::save_permission_mode(&t.db(), &model, &mode).map_err(text)
}

#[tauri::command]
fn set_auto_update(t: State<'_, Arc<Twyn>>, on: bool) -> Res<()> {
    lockdown::require_online().map_err(text)?;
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
    lockdown::require_online().map_err(text)?;
    tauri_plugin_opener::open_url(report::feedback_url(), None::<&str>).map_err(text)
}

/// Open a link from a reply or a release page in the browser. Only web links.
#[tauri::command]
fn open_link(url: String) -> Res<()> {
    lockdown::require_online().map_err(text)?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only web links open from here".into());
    }
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(text)
}

#[tauri::command]
async fn factory_reset(t: State<'_, Arc<Twyn>>, lock: State<'_, Lock>) -> Res<()> {
    lock.require_active()?;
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
    if cfg!(target_os = "macos") {
        now.system_gpu = twyn::sensors::gpu().await.map(|g| g.load);
    } else {
        now.gpu = usage::gpu(&pids).await;
    }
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
    lockdown::require_online()?;
    let found = update::check(&t.http).await;
    lockdown::require_online()?;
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
    lockdown::require_online().map_err(text)?;
    let manifest = t
        .release
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|r| r.desktop_manifest.clone())
        .ok_or("No update to install. Check for updates first.")?;
    let url = manifest.parse().map_err(text)?;
    let updater = app
        .updater_builder()
        .endpoints(vec![url])
        .map_err(text)?
        .build()
        .map_err(text)?;
    let found = lockdown::online(updater.check())
        .await
        .map_err(text)?
        .map_err(text)?
        .ok_or("This version is already installed")?;
    let mut done = 0u64;
    let progress = app.clone();
    let bytes = lockdown::online(found.download(
        move |chunk, total| {
            done += chunk as u64;
            if let Some(p) = total.and_then(|t| (done * 100).checked_div(t)) {
                let _ = progress.emit("update_progress", p);
            }
        },
        || {},
    ))
    .await
    .map_err(text)?
    .map_err(|e| format!("Couldn't download the update: {e}"))?;
    lockdown::require_online().map_err(text)?;
    found
        .install(bytes)
        .map_err(|e| format!("Couldn't install the update: {e}"))?;
    t.shutdown();
    app.restart()
}

/// Holds the one-Twyn-at-a-time lock while the app runs (None when another copy has it).
struct Lock(Option<std::fs::File>);

impl Lock {
    fn require_active(&self) -> Res<()> {
        self.0
            .as_ref()
            .map(|_| ())
            .ok_or_else(|| "Twyn is already open elsewhere.".into())
    }
}

fn main() {
    // TEST only: isolate WebKitGTK from a session input method that can swallow
    // keystrokes even while the caret and mouse paste still work. Re-exec before
    // opening the profile or starting threads; never mutate the desktop session.
    #[cfg(all(target_os = "linux", debug_assertions))]
    if std::env::var_os("TWYN_PREVIEW").is_some()
        && std::env::var_os("TWYN_SYSTEM_INPUT").is_none()
        && std::env::var("GTK_IM_MODULE").as_deref() != Ok("gtk-im-context-simple")
    {
        use std::os::unix::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            let err = std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .env("GTK_IM_MODULE", "gtk-im-context-simple")
                .exec();
            eprintln!("Could not start with basic keyboard input: {err}");
        }
    }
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
            if cfg!(debug_assertions)
                && std::env::var_os("TWYN_PREVIEW").is_some()
                && let Some(window) = app.get_webview_window("main")
            {
                window.set_title("Twyn Desktop TEST")?;
            }
            // Only the copy holding the lock runs the engine and routines.
            if app.state::<Lock>().0.is_some() {
                state.watch(app.handle());
                #[cfg(target_os = "linux")]
                companion::connect(state.clone(), app.handle().clone());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            companion::scene,
            companion::set_world,
            companion::world_volume,
            companion::mirror_pose,
            companion::release_hud_focus,
            companion::open_worldpapers,
            abilities,
            preview_ability,
            change_ability,
            change_skill,
            resources::capacity,
            resources::pause_tabby,
            resources::start_tabby,
            resources::can_start_tabby,
            boot,
            intro,
            use_model,
            network_servers,
            approve_server,
            cancel_setup,
            retry_setup,
            connect_local_port,
            finish_intro,
            dismiss_tour,
            rename,
            model_list,
            remove_model,
            chats,
            search_chats,
            open_chat,
            save_draft,
            composer::focus_composer,
            new_chat,
            greet,
            delete_chat,
            pin_chat,
            send,
            tool_receipts,
            stop,
            answer,
            answer_routine,
            list_routines,
            pause_routine,
            delete_routine,
            me,
            save_me,
            settings,
            set_research,
            set_lockdown,
            set_auto_update,
            auto_warning,
            set_auto_mode,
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
                resources::restore();
            }
        }),
        Err(e) => {
            log_error(&anyhow::anyhow!("starting the window: {e}"));
            eprintln!("Twyn couldn't open its window: {e}");
            std::process::exit(1);
        }
    }
}
