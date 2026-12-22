//! Recheck free memory before loading, including restarts.
use crate::{Res, Twyn, text};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::State;
use twyn::{hardware::GB, models, servers};

fn shortage(need: f64, ram: f64, gpu: Option<(f64, f64)>) -> Option<String> {
    let available = (ram - 0.6).max(0.) + gpu.map_or(0., |(free, _)| (free - 0.5).max(0.));
    if need > available {
        Some(format!(
            "This model needs about {need:.1} GB. Only {available:.1} GB is available for it. Close other apps or choose a smaller model."
        ))
    } else if gpu.is_some_and(|(free, total)| need < total && free < need && total - free > 2.) {
        Some(
            "Your graphics card is busy. This model may run much more slowly using system memory."
                .into(),
        )
    } else {
        None
    }
}

pub async fn check(t: &Twyn, id: &str) -> (Option<String>, bool) {
    if servers::app_of(id).is_some() {
        return (None, false);
    }
    let bytes = models::catalog()
        .into_iter()
        .find(|m| m.id == id)
        .map(|m| m.total_bytes())
        .or_else(|| {
            models::installed()
                .into_iter()
                .find(|m| m.name == id)
                .map(|m| m.bytes)
        });
    let Some(bytes) = bytes else {
        return (None, false);
    };
    let gpu = if t.hw.unified() {
        None
    } else {
        twyn::sensors::gpu()
            .await
            .and_then(|g| Some((g.free? as f64 / 1024., g.total as f64 / 1024.)))
    };
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let ram = sys.available_memory() as f64 / GB;
    let need = models::needed_gb(bytes);
    let warning = shortage(need, ram, gpu);
    let blocked = need > (ram - 0.6).max(0.) + gpu.map_or(0., |(free, _)| (free - 0.5).max(0.));
    (warning, blocked)
}

const SERVER: &str = "tabbyapi.service";
const WAKER: &str = "tabbyapi-waker.service";
static PAUSED: Mutex<Vec<&str>> = Mutex::new(Vec::new());
fn service(action: &str, unit: &str) -> bool {
    !twyn::lockdown::enabled()
        && cfg!(target_os = "linux")
        && std::process::Command::new("systemctl")
            .args(["--user", "--no-ask-password", action, unit])
            .output()
            .is_ok_and(|o| o.status.success())
}
pub fn restore() {
    let mut units = PAUSED.lock().unwrap();
    units.reverse();
    units.retain(|u| !service("start", u));
    if !units.is_empty() {
        twyn::log_error(&anyhow::anyhow!("Could not restart TabbyAPI"));
    }
}

#[tauri::command]
pub async fn can_start_tabby(t: State<'_, Arc<Twyn>>) -> Res<bool> {
    if !cfg!(target_os = "linux") || servers::app_of(&t.model()) != Some("TabbyAPI") || t.ready() {
        return Ok(false);
    }
    let mut command = tokio::process::Command::new("/usr/bin/systemctl");
    command
        .args([
            "--user",
            "--no-ask-password",
            "show",
            SERVER,
            "--property=LoadState,ActiveState",
        ])
        .kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(2), command.output()).await
    else {
        return Ok(false);
    };
    let status = String::from_utf8_lossy(&output.stdout);
    Ok(output.status.success()
        && status.lines().any(|s| s == "LoadState=loaded")
        && status
            .lines()
            .any(|s| matches!(s, "ActiveState=inactive" | "ActiveState=failed")))
}

/// Only an explicit desktop confirmation can start the fixed, per-user unit.
#[tauri::command]
pub async fn start_tabby(
    app: tauri::AppHandle,
    t: State<'_, Arc<Twyn>>,
    lock: State<'_, crate::Lock>,
) -> Res<()> {
    lock.require_active()?;
    if !cfg!(target_os = "linux")
        || !twyn::lockdown::model_allowed(&t.model())
        || servers::app_of(&t.model()) != Some("TabbyAPI")
        || t.ready()
    {
        return Err("Start the selected model in its own app, then reconnect.".into());
    }
    let mut command = tokio::process::Command::new("/usr/bin/systemctl");
    command
        .args(["--user", "--no-ask-password", "--no-block", "start", SERVER])
        .kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(5), command.output()).await;
    if !matches!(result, Ok(Ok(output)) if output.status.success()) {
        return Err("Couldn't start the TabbyAPI user service. Start TabbyAPI manually, then choose Reconnect or set its local port.".into());
    }
    t.ensure_engine(&app);
    Ok(())
}

#[tauri::command]
pub async fn capacity(t: State<'_, Arc<Twyn>>, id: String) -> Res<Value> {
    if !twyn::lockdown::model_allowed(&id) {
        return Err("Lockdown requires a local model.".into());
    }
    // The old local server will be dropped before the next preflight. Don't
    // block a switch on memory Twyn itself is about to release.
    if t.engine_info()
        .is_some_and(|(model, ..)| servers::app_of(&model).is_none())
    {
        return Ok(json!({"message":null}));
    }
    let (message, blocked) = check(&t, &id).await;
    if message.is_none()
        && models::catalog()
            .iter()
            .any(|m| m.id == id && !m.responsive(&t.hw))
    {
        return Ok(
            json!({"message":"Replies may be slow on this computer. A smaller model is likely to respond faster.","blocked":false,"slow":true}),
        );
    }
    let served = servers::found().into_iter().find(|f| f.local && f.loaded);
    let pause = message.is_some() && service("is-active", SERVER);
    Ok(
        json!({"message":message,"blocked":blocked,"pause":pause,"served":served.map(|f|json!({"id":f.id,"label":f.api_model}))}),
    )
}

#[tauri::command]
pub async fn pause_tabby(t: State<'_, Arc<Twyn>>, id: String) -> Res<()> {
    twyn::lockdown::require_online().map_err(text)?;
    if t.running() || t.setting_up() || check(&t, &id).await.0.is_none() {
        return Err("Check again when Twyn is idle.".into());
    }
    tauri::async_runtime::spawn_blocking(|| {
        let mut units = PAUSED.lock().unwrap();
        if !units.is_empty() || !service("is-active", SERVER) {
            return Err("TabbyAPI is no longer available to pause.".to_string());
        }
        for unit in [WAKER, SERVER] {
            if unit == WAKER && !service("is-active", unit) {
                continue;
            }
            if !service("stop", unit) {
                drop(units);
                restore();
                return Err(
                    "Couldn’t pause TabbyAPI. Choose a smaller model or close it yourself.".into(),
                );
            }
            units.push(unit);
        }
        Ok(())
    })
    .await
    .map_err(text)??;
    for _ in 0..8 {
        if check(&t, &id).await.0.is_none() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    restore();
    Err("That didn’t free enough memory. Choose a smaller model.".into())
}

#[test]
fn accounts_for_live_memory() {
    assert!(shortage(14., 9., Some((0.8, 16.))).is_some());
    assert!(shortage(14., 9., Some((15., 16.))).is_none());
    assert!(shortage(2., 3., None).is_none());
}
