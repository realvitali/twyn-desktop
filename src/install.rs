//! One double-click to get going on Windows: Twyn copies itself into its own folder, adds
//! Desktop and Start menu shortcuts, and reopens in Windows Terminal (which draws its shapes
//! and glow properly) when it's there. Every step is best effort: if one fails, Twyn simply
//! runs from where it is.
use crate::engine::data_dir;
use std::path::PathBuf;

/// Where Twyn lives once installed. Kept by factory reset, since it's the program itself.
pub const BIN_DIR: &str = "bin";

/// Passed when Twyn reopens itself in Windows Terminal, so it never does it twice.
pub const IN_TERMINAL: &str = "--in-terminal";

pub fn installed_exe() -> PathBuf {
    data_dir()
        .join(BIN_DIR)
        .join(if cfg!(windows) { "twyn.exe" } else { "twyn" })
}

/// Install on first run and move into a good terminal. Returns true when Twyn reopened itself
/// elsewhere and this copy should quit.
pub fn setup(args: &[String]) -> bool {
    if !cfg!(windows) || std::env::var_os("TWYN_NO_INSTALL").is_some() {
        return false;
    }
    let exe = install().unwrap_or_else(|| std::env::current_exe().unwrap_or_default());
    shortcuts(&exe);
    let in_terminal =
        args.iter().any(|a| a == IN_TERMINAL) || std::env::var_os("WT_SESSION").is_some();
    // Only for a plain double-click: commands like `twyn report` stay where they were typed.
    if !in_terminal && args.len() <= 1 {
        return reopen_in_terminal(&exe);
    }
    false
}

/// Copy this program to Twyn's folder (updating an older copy). Returns the installed path.
fn install() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let target = installed_exe();
    if me == target {
        return Some(target);
    }
    std::fs::create_dir_all(target.parent()?).ok()?;
    let same = std::fs::metadata(&target)
        .ok()
        .zip(std::fs::metadata(&me).ok())
        .is_some_and(|(a, b)| {
            a.len() == b.len() && std::fs::read(&target).ok() == std::fs::read(&me).ok()
        });
    if !same {
        // Fails if the installed copy is running right now; then this copy just runs as is.
        std::fs::copy(&me, &target).ok()?;
    }
    Some(target)
}

/// A "Twyn" shortcut on the Desktop and in the Start menu, made once.
fn shortcuts(exe: &std::path::Path) {
    let start_menu = dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs"));
    for dir in [dirs::desktop_dir(), start_menu].into_iter().flatten() {
        let link = dir.join("Twyn.lnk");
        if link.exists() || !dir.is_dir() {
            continue;
        }
        let ps = format!(
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');\
             $s.TargetPath='{}';$s.WorkingDirectory='{}';$s.Description='Twyn, your local AI';$s.Save()",
            quote(&link),
            quote(exe),
            quote(&exe.parent().map(PathBuf::from).unwrap_or_default()),
        );
        let _ = hidden(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", &ps],
        );
    }
}

/// Remove the Desktop and Start menu shortcuts, for factory reset on Windows.
pub fn remove_shortcuts() {
    if !cfg!(windows) {
        return;
    }
    let start_menu = dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs"));
    for dir in [dirs::desktop_dir(), start_menu].into_iter().flatten() {
        let _ = std::fs::remove_file(dir.join("Twyn.lnk"));
    }
}

/// Reopen in Windows Terminal if it's installed. True when that worked.
fn reopen_in_terminal(exe: &std::path::Path) -> bool {
    let exe = exe.display().to_string();
    hidden("wt.exe", &["--title", "Twyn", &exe, IN_TERMINAL]).is_ok_and(|s| s.success())
}

/// PowerShell single-quoted string contents.
fn quote(p: &std::path::Path) -> String {
    p.display().to_string().replace('\'', "''")
}

fn hidden(bin: &str, args: &[&str]) -> std::io::Result<std::process::ExitStatus> {
    let mut c = std::process::Command::new(bin);
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.status()
}
