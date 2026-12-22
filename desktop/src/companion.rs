//! Worldpapers owns the object, input, rendering and HUD. Twyn only answers
//! private session-bus messages from the Cinnamon process hosting that object.
use crate::{Res, text};
#[cfg(target_os = "linux")]
use gtk::{gio, gio::prelude::*, glib};
use serde_json::{Value, json};

#[cfg(target_os = "linux")]
const UUID: &str = "twyn@worldpapers";

// Share the app's own physics and sound with the Cinnamon process. Only the
// current user's runtime directory is used. No model or chat data goes here.
#[cfg(target_os = "linux")]
fn assets() -> Res<()> {
    let dir = glib::user_runtime_dir().join("twyn-worldpapers");
    std::fs::create_dir_all(&dir).map_err(text)?;
    glib::file_set_contents(dir.join("twynSpin.js"), include_bytes!("../ui/spin.js"))
        .map_err(text)?;
    glib::file_set_contents(dir.join("twynText.js"), include_bytes!("../ui/text.js"))
        .map_err(text)?;
    glib::file_set_contents(
        dir.join("touch.wav"),
        include_bytes!("../ui/sounds/touch.wav"),
    )
    .map_err(text)
}

#[tauri::command]
pub fn world_volume(volume: f64) -> Res<()> {
    #[cfg(target_os = "linux")]
    {
        let dir = glib::user_runtime_dir().join("twyn-worldpapers");
        if dir.is_dir() {
            let gain = (volume.clamp(0., 1.) * 0.5 * 65536.).round() as u32;
            glib::file_set_contents(dir.join("volume"), gain.to_string().as_bytes())
                .map_err(text)?;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = volume;
    Ok(())
}

#[cfg(target_os = "linux")]
fn cinnamon() -> Option<gio::Settings> {
    if !std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_lowercase()
        .contains("cinnamon")
    {
        return None;
    }
    let schemas = gio::SettingsSchemaSource::default()?;
    schemas.lookup("org.cinnamon", true)?;
    schemas.lookup("org.cinnamon.desktop.background", true)?;
    Some(gio::Settings::new("org.cinnamon"))
}

#[cfg(target_os = "linux")]
fn active() -> Option<String> {
    let data = glib::home_dir().join(".local/share");
    let root = data.join("worldpaper");
    let bg = gio::Settings::new("org.cinnamon.desktop.background");
    let photo = gio::File::for_uri(&bg.string("picture-uri")).path()?;
    let folder = photo.parent()?.canonicalize().ok()?;
    if folder.parent()? != root.join("presets").canonicalize().ok()? {
        return None;
    }
    let key = folder.file_name()?.to_str()?;
    let selected: Value =
        serde_json::from_slice(&std::fs::read(root.join("active.json")).ok()?).ok()?;
    if selected["world"] != key || key.starts_with('.') || !photo.is_file() {
        return None;
    }
    let collision: Value =
        serde_json::from_slice(&std::fs::read(folder.join("collision.json")).ok()?).ok()?;
    if !collision["floor"].is_object() || !collision["depthGrid"]["data"].is_array() {
        return None;
    }
    Some(key.into())
}

pub fn surroundings(hud: bool) -> String {
    let surface = if hud {
        "Worldpapers desktop HUD"
    } else {
        "Twyn desktop app"
    };
    let result = format!(
        " Current interface: {surface}. The HUD has inline approval but no Settings or Abilities. Administrator requests require desktop review. In the Twyn desktop app: Recent and Me on the left, Abilities and Debug on the right. To enable a tool, open the right sidebar → Abilities, then change Off to Ask first or Automatic. web_search is Web search; fetch_url is Web reading. Desktop Settings: General for model and research depth; Access for Lockdown and permissions; Integrations for Worldpapers placement on Cinnamon (twyn.chat and DeCloud are coming soon); Sound & display for performance; Updates for release notes; Help for reports and reset. Support Twyn at the bottom lets you star or share the GitHub project."
    );
    #[cfg(target_os = "linux")]
    let mut result = result;
    #[cfg(target_os = "linux")]
    if !twyn::lockdown::enabled()
        && let Some(settings) = cinnamon()
        && settings
            .strv("enabled-desklets")
            .iter()
            .any(|r| r.starts_with("twyn@worldpapers:"))
        && let Some(key) = active()
    {
        let folder = glib::home_dir()
            .join(".local/share/worldpaper/presets")
            .join(&key);
        let read = |p: &str| -> Value {
            let file = folder.join(p);
            if file.is_symlink()
                || !file.is_file()
                || file.metadata().is_ok_and(|m| m.len() > 512_000)
            {
                return Value::Null;
            }
            std::fs::read(file)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        };
        let pos = read("positions/twyn@worldpapers.json");
        result.push_str(" Your glass companion is enabled in Worldpapers. Saved object locations relative to you, not live vision:");
        if let Some(items) = read("layout.json")["items"].as_object() {
            for (key, item) in items.iter().take(24) {
                if item["visible"] == false
                    || !key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    continue;
                }
                let kind = match item["template"].as_str().unwrap_or("") {
                    "memo" => "sticky note",
                    "instant" => "photo",
                    "note" => "note",
                    "crate" => "Metal crate",
                    "led" => "clock",
                    "switch" => "button",
                    "wood" => "shortcut",
                    k @ ("radio" | "ball" | "speaker" | "globe" | "mailbox") => k,
                    _ => continue,
                };
                let saved = read(&format!("positions/{key}.json"));
                let at = if saved.is_null() {
                    &item["placement"]
                } else {
                    &saved
                };
                let at = if at.is_object() {
                    if at["open"] == true {
                        &at["desk"]
                    } else {
                        &at["pin"]
                    }
                } else {
                    at
                };
                let side = match at[0].as_f64().zip(pos[0].as_f64()) {
                    Some((x, px)) if x < px - 80. => "left",
                    Some((x, px)) if x > px + 80. => "right",
                    Some(_) => "center",
                    None => "position unknown",
                };
                result.push_str(&format!(" {kind} ({side});"));
            }
        }
    }
    result
}

#[test]
fn hud_directs_settings_changes_to_desktop() {
    let context = surroundings(true);
    assert!(context.contains("no Settings or Abilities"));
    assert!(context.contains("right sidebar → Abilities"));
    assert!(context.contains("web_search is Web search"));
    assert!(context.contains("Integrations for Worldpapers"));
}

#[tauri::command]
pub fn scene() -> Value {
    let preview = cfg!(debug_assertions) && std::env::var_os("TWYN_PREVIEW").is_some();
    let info = json!({"preview":preview, "lockdown":twyn::lockdown::enabled()});
    #[cfg(target_os = "linux")]
    let mut info = info;
    #[cfg(target_os = "linux")]
    if let Some(settings) = cinnamon() {
        let data = glib::home_dir().join(".local/share");
        let desk = data.join("cinnamon/desklets");
        info["installed"] = json!(data.join("worldpaper/manager.py").is_file());
        let bundled = data.join("worldpaper/cinnamon-runtime").join(UUID);
        let installed = desk.join(UUID);
        let available = |dir: &std::path::Path| {
            ["metadata.json", "desklet.js", "glass.glsl"]
                .iter()
                .all(|f| dir.join(f).is_file())
        };
        info["link"] = json!(!installed.exists() && available(&bundled));
        info["runtime"] = json!(
            [
                "worldSpace.js",
                "worldSun.js",
                "worldGroundPhysics.js",
                "worldMaterial.js",
                "worldTooltip.js"
            ]
            .iter()
            .all(|f| desk.join(f).is_file())
                && (available(&installed) || info["link"] == true)
        );
        info["world"] = json!(active());
        info["enabled"] = json!(
            settings
                .strv("enabled-desklets")
                .iter()
                .any(|row| row.starts_with("twyn@worldpapers:"))
        );
    }
    info
}

#[tauri::command]
pub fn set_world(window: tauri::WebviewWindow, enable: bool) -> Res<()> {
    #[cfg(target_os = "linux")]
    {
        let settings = cinnamon().ok_or("Open Worldpapers on Cinnamon first.")?;
        let mut rows: Vec<String> = settings
            .strv("enabled-desklets")
            .iter()
            .map(ToString::to_string)
            .collect();
        let old = rows.len();
        rows.retain(|r| !r.starts_with("twyn@worldpapers:"));
        if enable {
            assets()?;
            let info = scene();
            if info["runtime"] != true || !info["world"].is_string() {
                return Err("Apply a scanned Worldpapers world first.".into());
            }
            if info["link"] == true {
                let data = glib::home_dir().join(".local/share");
                std::os::unix::fs::symlink(
                    data.join("worldpaper/cinnamon-runtime").join(UUID),
                    data.join("cinnamon/desklets").join(UUID),
                )
                .map_err(text)?;
            }
            if old == rows.len() {
                let id = settings.int("next-desklet-id");
                settings.set_int("next-desklet-id", id + 1).map_err(text)?;
                rows.push(format!("{UUID}:{id}:0:0"));
                settings.set_strv("enabled-desklets", rows).map_err(text)?;
            }
            window.minimize().map_err(text)?;
        } else if old != rows.len() {
            settings.set_strv("enabled-desklets", rows).map_err(text)?;
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (window, enable);
        Err("Worldpapers requires Cinnamon.".into())
    }
}

#[tauri::command]
pub fn open_worldpapers() -> Res<()> {
    twyn::lockdown::require_online().map_err(text)?;
    if cfg!(target_os = "linux")
        && std::process::Command::new("gtk-launch")
            .arg("worldpaper")
            .status()
            .map_err(text)?
            .success()
    {
        Ok(())
    } else {
        Err("Open Worldpapers from your applications menu.".into())
    }
}

#[cfg(target_os = "linux")]
pub fn animate(tool: twyn::tools::ToolKind) {
    notify("Activity", json!(tool).as_str().unwrap_or("other"));
}

#[cfg(target_os = "linux")]
fn notify(name: &str, value: &str) {
    use glib::variant::ToVariant;
    if !cinnamon().is_some_and(|s| {
        s.strv("enabled-desklets")
            .iter()
            .any(|r| r.starts_with("twyn@worldpapers:"))
    }) {
        return;
    }
    if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        let _ = bus.emit_signal(
            Some("org.Cinnamon"),
            "/chat/twyn/Worldpapers",
            "chat.twyn.Worldpapers",
            name,
            Some(&(value,).to_variant()),
        );
    }
}

#[cfg(target_os = "linux")]
pub fn changed(id: i64) {
    notify("ChatChanged", &id.to_string());
}

#[cfg(target_os = "linux")]
pub struct Activity<'a> {
    window: &'a tauri::AppHandle,
    hud: bool,
    last: std::sync::Mutex<String>,
    stream: Option<(u64, i64)>,
}

#[cfg(target_os = "linux")]
impl<'a> Activity<'a> {
    pub fn new(
        window: &'a tauri::AppHandle,
        hud: bool,
        turn: u64,
        chat: Option<i64>,
        question: Option<&str>,
    ) -> Self {
        let stream = chat
            .filter(|_| {
                question.is_some_and(|q| !q.is_empty())
                    && cinnamon().is_some_and(|settings| {
                        settings
                            .strv("enabled-desklets")
                            .iter()
                            .any(|s| s.starts_with("twyn@worldpapers:"))
                    })
                    && active().is_some()
            })
            .map(|id| (turn, id));
        let activity = Self {
            window,
            hud,
            last: Default::default(),
            stream,
        };
        activity.send("start", question.unwrap_or_default());
        activity.set("thinking");
        activity
    }
    fn send(&self, kind: &str, text: &str) {
        use tauri::Emitter;
        let Some((turn, chat)) = self.stream else {
            return;
        };
        let data = json!({"turn":turn,"chat":chat,"kind":kind,"text":text});
        if self.hud {
            let _ = self.window.emit("hud_stream", data);
        } else {
            notify("Stream", &data.to_string());
        }
    }
    fn set(&self, kind: &str) {
        use tauri::Emitter;
        let mut last = self.last.lock().unwrap();
        if *last == kind {
            return;
        }
        *last = kind.into();
        if self.hud {
            let _ = self.window.emit("hud_activity", kind);
        } else {
            notify("State", kind);
        }
    }
    pub fn event(&self, event: &crate::state::RunEvent) {
        use crate::state::RunEvent::*;
        match event {
            Reply { text } => self.send("delta", text),
            Clear => self.send("clear", ""),
            _ => {}
        }
        match event {
            Reply { text } if !text.trim().is_empty() => self.set("speaking"),
            Ask { .. } | Routine { .. } => self.set("waiting"),
            Tool {
                tool,
                phase: twyn::local::Phase::Start,
                ..
            } => self.set(json!(tool).as_str().unwrap_or("thinking")),
            Tool { .. } | Clear => self.set("thinking"),
            Waiting => self.set("waking"),
            _ => {}
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Activity<'_> {
    fn drop(&mut self) {
        self.send("end", "");
        self.set("idle");
    }
}

// Only numeric renderer state crosses this channel. The desklet requests
// frames while mapped; the webview stops publishing when that lease expires.
#[tauri::command]
pub fn release_hud_focus() {
    #[cfg(target_os = "linux")]
    notify("DesktopFocus", "");
}

#[tauri::command]
pub fn mirror_pose(frame: [f64; 13]) {
    #[cfg(target_os = "linux")]
    if frame.iter().all(|v| v.is_finite()) {
        notify("Pose", &json!(frame).to_string());
    }
    #[cfg(not(target_os = "linux"))]
    let _ = frame;
}

#[cfg(target_os = "linux")]
fn history(t: &crate::Twyn, requested: &str) -> anyhow::Result<Value> {
    use twyn::store;
    let db = t.db();
    let desktop = *t.desktop_thread.lock().unwrap();
    let id = match requested {
        "desktop" => desktop,
        "hud" => None,
        _ => requested
            .parse::<i64>()
            .ok()
            .filter(|id| Some(*id) == desktop),
    };
    let saved = id.or(store::hud_chat_id(&db)?);
    let mut turns = Vec::new();
    if let Some(saved) = saved {
        for (q, a) in store::turns(&db, saved)?.into_iter().rev().take(3) {
            let text = twyn::local::without_trail(&a);
            turns.push((
                q.chars().take(4096).collect::<String>(),
                text.chars().take(9000).collect::<String>(),
            ));
        }
        turns.reverse();
    }
    Ok(
        json!({"thread":id.unwrap_or_default().to_string(),"desktop":desktop.is_some(),"turns":turns}),
    )
}

#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq)]
enum Choice {
    Allow,
    Decline,
    Review,
}

#[cfg(target_os = "linux")]
fn decision(value: &str, pending: u64, password: bool) -> Option<Choice> {
    let (action, id) = value.split_once(':')?;
    if id != pending.to_string() {
        return None;
    }
    match action {
        "allow" if !password => Some(Choice::Allow),
        "review" if password => Some(Choice::Review),
        "decline" => Some(Choice::Decline),
        _ => None,
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn hud_decisions_are_scoped_and_never_supply_a_password() {
    assert_eq!(decision("allow:41", 42, false), None);
    assert_eq!(decision("allow:42", 42, true), None);
    assert_eq!(decision("review:42", 42, true), Some(Choice::Review));
    assert_eq!(decision("allow:42", 42, false), Some(Choice::Allow));
    assert_eq!(decision("decline:42", 42, true), Some(Choice::Decline));
    assert_eq!(decision("allow:42:extra", 42, false), None);
}

// The user-enabled HUD stays on the local session bus in both modes.
#[cfg(target_os = "linux")]
pub fn sync_connection() {
    thread_local! {
        static OWNER: std::cell::RefCell<Option<gio::OwnerId>> = const { std::cell::RefCell::new(None) };
    }
    OWNER.with_borrow_mut(|owner| {
        if owner.is_none()
            && cinnamon().is_some()
            && let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        {
            if let Err(e) = assets() {
                twyn::log_error(&anyhow::anyhow!("Worldpapers: {e}"));
            }
            *owner = Some(gio::bus_own_name_on_connection(
                &bus,
                "chat.twyn.Worldpapers",
                gio::BusNameOwnerFlags::DO_NOT_QUEUE,
                |_, _| {},
                |_, _| {},
            ));
        }
    });
}

#[cfg(target_os = "linux")]
pub fn connect(t: std::sync::Arc<crate::Twyn>, app: tauri::AppHandle) {
    use crate::state::RunEvent;
    use glib::variant::ToVariant;
    use tauri::{Emitter, Manager};
    if cinnamon().is_none() {
        return;
    }
    const BUS: &str = "chat.twyn.Worldpapers";
    const PATH: &str = "/chat/twyn/Worldpapers";
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };
    sync_connection();
    type Pending = (u64, bool, tokio::sync::oneshot::Sender<Choice>);
    let current = std::sync::Arc::new(tokio::sync::Mutex::new((String::new(), None::<Pending>)));
    bus.signal_subscribe(
        Some("org.Cinnamon"),
        Some(BUS),
        None,
        Some(PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |bus, from, _, _, signal, params| {
            let Some((id, question)) = params.get::<(String, String)>() else {
                return;
            };
            if signal == "Mirror" {
                if id == "ready" && active().is_some() {
                    // The webview suspends pose updates when minimized.
                    let light = if t.ready() {
                        "ready"
                    } else if t.setting_up() {
                        "waking"
                    } else {
                        "asleep"
                    };
                    notify("Light", light);
                    let _ = app.emit("mirror_ready", ());
                } else if id == "touch" && question.is_empty() && active().is_some() {
                    let _ = app.emit("mirror_touch", ());
                } else if id == "spin"
                    && question.len() < 256
                    && let Ok(pose) = serde_json::from_str::<[f64; 4]>(&question)
                    && pose.iter().all(|v| v.is_finite() && v.abs() < 1e7)
                {
                    let _ = app.emit("mirror_spin", pose);
                }
                return;
            }
            let current = current.clone();
            if matches!(signal, "Cancel" | "Decision") {
                let cancel = signal == "Cancel";
                if !cancel
                    && (active().is_none()
                        || !cinnamon().is_some_and(|s| {
                            s.strv("enabled-desklets")
                                .iter()
                                .any(|r| r.starts_with("twyn@worldpapers:"))
                        }))
                {
                    return;
                }
                let t = t.clone();
                tauri::async_runtime::spawn(async move {
                    let mut active = current.lock().await;
                    if id.is_empty() || active.0 != id {
                        return;
                    }
                    if cancel {
                        active.1 = None;
                        t.stop_hud();
                    } else if let Some((pending, password, _)) = &active.1
                        && let Some(choice) = decision(&question, *pending, *password)
                        && let Some((_, _, tx)) = active.1.take()
                    {
                        let _ = tx.send(choice);
                    }
                });
                return;
            }
            if !matches!(signal, "Ask" | "AskChat" | "History")
                || id.is_empty()
                || question.trim().is_empty()
                || question.len() > 4096
                || id.len() > 80
                || active().is_none()
                || !cinnamon().is_some_and(|s| {
                    s.strv("enabled-desklets")
                        .iter()
                        .any(|r| r.starts_with("twyn@worldpapers:"))
                })
            {
                return;
            }
            if signal == "History" {
                if let Ok(data) = history(&t, &question) {
                    let _ = bus.emit_signal(
                        Some(from),
                        PATH,
                        BUS,
                        "History",
                        Some(&(id, data.to_string()).to_variant()),
                    );
                }
                return;
            }
            let thread = if signal == "AskChat" {
                let selected = id.split_once(':').and_then(|(s, _)| s.parse::<i64>().ok());
                if selected.is_none() || selected != *t.desktop_thread.lock().unwrap() {
                    let _ = bus.emit_signal(
                        Some(from),
                        PATH,
                        BUS,
                        "Answer",
                        Some(&(id, "This chat changed. Reopen the HUD to continue.").to_variant()),
                    );
                    return;
                }
                selected
            } else {
                None
            };
            let (bus, from, t, app) = (bus.clone(), from.to_owned(), t.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                let send = |signal: &str, message: &str| {
                    let _ = bus.emit_signal(
                        Some(&from),
                        PATH,
                        BUS,
                        signal,
                        Some(&(id.as_str(), message).to_variant()),
                    );
                };
                let mut guard = current.lock().await;
                if !guard.0.is_empty() {
                    return send("Answer", "I'm still answering. Try again in a moment.");
                }
                let mut events = match t.send_hud(&app, question, thread) {
                    Ok(rx) => rx,
                    Err(e) => return send("Answer", &e.to_string()),
                };
                guard.0 = id.clone();
                drop(guard);
                send("Progress", r#"{"kind":"thinking"}"#);
                let mut answer = "Stopped.".to_string();
                while let Some(event) = events.recv().await {
                    match event {
                        RunEvent::HudDone { text } => {
                            answer = text;
                            break;
                        }
                        RunEvent::Failed { message } => {
                            answer = message;
                            break;
                        }
                        RunEvent::Ask { id: key, .. } | RunEvent::Routine { id: key, .. } => {
                            let password = matches!(event, RunEvent::Ask { password: true, .. });
                            let (tx, rx) = tokio::sync::oneshot::channel();
                            let until =
                                tokio::time::Instant::now() + std::time::Duration::from_secs(120);
                            current.lock().await.1 = Some((key, password, tx));
                            send(
                                "Progress",
                                &json!({"kind":"approval","prompt":event}).to_string(),
                            );
                            // A missing client, stale dialog or timeout never grants permission.
                            let choice = tokio::time::timeout_at(until, rx).await;
                            current.lock().await.1 = None;
                            if twyn::lockdown::enabled() || !t.running() {
                                t.expire_approval(key);
                                answer = "Permission request closed. Nothing approved.".into();
                                break;
                            }
                            if !matches!(choice, Ok(Ok(_))) || tokio::time::Instant::now() >= until
                            {
                                // Release only this sender. Let the worker record an
                                // interruption and finish the turn normally.
                                t.expire_approval(key);
                                send("Progress", r#"{"kind":"thinking"}"#);
                                continue;
                            }
                            if !matches!(choice, Ok(Ok(Choice::Review))) {
                                let allow = matches!(choice, Ok(Ok(Choice::Allow)));
                                if matches!(event, RunEvent::Routine { .. }) {
                                    if let Err(e) = t.answer_routine(key, allow) {
                                        t.expire_approval(key);
                                        answer = e.to_string();
                                        break;
                                    }
                                } else {
                                    t.answer_ask(key, allow);
                                }
                            } else if let Some(window) = app.get_webview_window("main")
                                && window.show().is_ok()
                                && window.unminimize().is_ok()
                                && window.emit("world_approval", &event).is_ok()
                            {
                                let _ = window.set_focus();
                                send(
                                    "Progress",
                                    &json!({"kind":"password","pid":std::process::id()})
                                        .to_string(),
                                );
                            } else {
                                t.expire_approval(key);
                                answer =
                                    "Couldn’t open Twyn for approval. Nothing approved.".into();
                                break;
                            }
                        }
                        RunEvent::Tool { tool, phase, .. } => send(
                            "Progress",
                            &json!({"kind":"tool","tool":tool,"phase":phase}).to_string(),
                        ),
                        RunEvent::Reply { .. } | RunEvent::Clear | RunEvent::Waiting => {
                            send("Progress", &json!(event).to_string())
                        }
                        _ => {}
                    }
                }
                let _ = app.emit("world_approval", json!({"kind":"closed"}));
                current.lock().await.0.clear();
                send("Answer", &answer);
            });
        },
    );
}
