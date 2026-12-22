//! Isolated ready-state window for the keyboard regression. No profile, engine or tools.
#[path = "../src/composer.rs"]
mod composer;
use serde_json::{Value, json};
use tauri::Emitter;

#[tauri::command]
async fn boot(window: tauri::WebviewWindow) -> Value {
    eprintln!("Fixture boot");
    window.emit("asleep", "Waiting for fixture").unwrap();
    look_now()
}

#[tauri::command]
fn look_now() -> Value {
    json!({"model":"fixture","shape":"cube","color":"#ffffff","name":"Fixture",
           "software_rendering":composer::software_rendering()})
}

#[tauri::command]
fn chats() -> Value {
    eprintln!("Loading fixture history");
    json!([{"id":1,"title":"Fixture","updated":1}])
}

#[tauri::command]
fn open_chat(window: tauri::WebviewWindow) -> Value {
    eprintln!("Opening fixture chat");
    window.emit("ready", "fixture").unwrap();
    eprintln!("Fixture ready emitted");
    window
        .eval(
            r#"
        let attempts = 0;
        function locateComposer() {
            const field = document.querySelector('#message');
            const box = field.getBoundingClientRect();
            const form = field.form.getBoundingClientRect();
            const x = Math.round(box.left + box.width / 2);
            const edge = Math.round(form.bottom - 5);
            const center = Math.round(box.top + box.height / 2);
            if (++attempts === 30) {
                window.__TAURI__.core.invoke('ui_log', {message: JSON.stringify({
                    status: document.querySelector('.status')?.className, x, edge, center,
                    edgeTarget: document.elementFromPoint(x, edge)?.id,
                    centerTarget: document.elementFromPoint(x, center)?.id
                })});
            }
            if (!document.querySelector('.status.ready') || !box.width ||
                document.elementFromPoint(x, edge) !== field.form ||
                document.elementFromPoint(x, center) !== field) {
                requestAnimationFrame(locateComposer);
                return;
            }
            const search = document.querySelector('.history-search input').getBoundingClientRect();
            window.__TAURI__.core.invoke('located', {x, edge, center,
                sx:Math.round(search.left+search.width/2), sy:Math.round(search.top+search.height/2)});
        }
        requestAnimationFrame(locateComposer);
    "#,
        )
        .unwrap();
    json!({"id":1,"draft":"","turns":[["Hello","Ready for input."]]})
}

#[tauri::command]
fn located(x: i32, edge: i32, center: i32, sx: i32, sy: i32) {
    println!("Ready {x} {edge} {center} {sx} {sy}");
}

#[tauri::command]
fn search_chats(query: String) -> Value {
    if query == "search" {
        println!("Search typed");
    }
    json!([])
}

#[tauri::command]
fn new_chat() -> Value {
    json!({"id":2,"draft":"","turns":[]})
}

#[tauri::command]
fn greet(window: tauri::WebviewWindow, chat: i64, turn: u64) {
    window
        .emit(
            "run",
            json!({"chat":chat,"turn":turn,"event":{"kind":"no_greeting"}}),
        )
        .unwrap();
}

#[tauri::command]
fn send(window: tauri::WebviewWindow, chat: i64, turn: u64, message: String) {
    if chat == 1 && message == "first second" {
        window
            .emit(
                "run",
                json!({"chat":chat,"turn":turn,"event":{"kind":"reply","text":"Partial answer"}}),
            )
            .unwrap();
        println!("Streaming");
    } else if chat == 2 && message == "after greeting" {
        println!("Ready chat keyboard test passed");
    }
}

#[tauri::command]
fn scene() -> Value {
    json!({"preview":true})
}

#[tauri::command]
fn save_draft(window: tauri::WebviewWindow, draft: String) {
    if draft == "first" {
        println!("First draft");
    } else if draft == "first second" {
        window.eval("if (document.querySelector('.status.ready') && document.activeElement === document.querySelector('#message') && document.activeElement.value === 'first second') window.__TAURI__.core.invoke('refocused')").unwrap();
    } else if draft == "follow\nup" {
        window.eval("if(document.querySelector('#live .reply')?.textContent.includes('Partial answer')) window.__TAURI__.core.invoke('finish_stream')").unwrap();
    } else if draft == "follow\nup!" {
        static FOLLOW_UP: std::sync::Once = std::sync::Once::new();
        FOLLOW_UP.call_once(|| println!("Follow-up preserved"));
    } else if draft == "after greeting" {
        println!("New draft");
    }
}

#[tauri::command]
fn refocused() {
    println!("Refocused");
}

#[tauri::command]
fn finish_stream(window: tauri::WebviewWindow) {
    window.emit("run",json!({"chat":1,"turn":1,"event":{"kind":"done","chat":{"id":1,"draft":"","turns":[["first second","Final answer"]]}}})).unwrap();
    println!("Completed");
}

#[tauri::command]
fn world_volume() {}

#[tauri::command]
fn ui_log(message: String) {
    eprintln!("{message}");
}

fn main() {
    tauri::Builder::default()
        .on_page_load(|webview, payload| {
            eprintln!("Fixture page {:?}", payload.event());
            webview.eval(r#"
                setTimeout(() => window.__TAURI__.core.invoke('ui_log', {message:
                    `Document ${document.readyState}, visibility ${document.visibilityState}, scripts ${document.scripts.length}, app ${typeof enterApp}`
                }), 2000);
            "#).unwrap();
        })
        .invoke_handler(tauri::generate_handler![
            boot,
            look_now,
            chats,
            open_chat,
            located,
            search_chats,
            new_chat,
            greet,
            send,
            scene,
            save_draft,
            refocused,
            finish_stream,
            world_volume,
            ui_log,
            composer::focus_composer
        ])
        .run(tauri::generate_context!())
        .unwrap();
}
