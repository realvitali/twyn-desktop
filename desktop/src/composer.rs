// Mesa can emulate the complete shader pipeline on the CPU. In an explicitly
// software-only session, keep the animation on the 2D path from the first frame.
pub fn software_rendering() -> bool {
    cfg!(target_os = "linux")
        && std::env::var("LIBGL_ALWAYS_SOFTWARE")
            .is_ok_and(|s| matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

// The native window and its embedded WebKit widget have separate focus.
// Only an explicit click in the composer asks for both.
#[tauri::command]
pub async fn focus_composer(webview: tauri::Webview) -> Result<(), String> {
    let window = webview.window();
    if cfg!(target_os = "linux") || !window.is_focused().map_err(|e| e.to_string())? {
        window.set_focus().map_err(|e| e.to_string())?;
    }
    webview.set_focus().map_err(|e| e.to_string())
}
