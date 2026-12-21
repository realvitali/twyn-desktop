//! What the app itself uses right now, for Settings → Display's performance-mode estimate:
//! its own process and its web view's, never the model engine (that runs the same whatever
//! the window looks like).
use serde::Serialize;
use std::{collections::HashSet, time::Duration};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// How the web view's helper processes are named, lowercased. Linux shortens process names
/// to 15 characters, so these are prefixes.
const WEB_VIEW: &str = if cfg!(windows) {
    "msedgewebview2"
} else if cfg!(target_os = "macos") {
    "com.apple.webkit."
} else {
    "webkit"
};

#[derive(Serialize)]
pub struct Usage {
    /// Share of the whole processor since the last reading, in percent.
    pub cpu: f32,
    pub memory_mb: f64,
    /// Share of the graphics card, where the system reports it per process (NVIDIA).
    pub gpu: Option<f32>,
    /// Whether the web view's processes were found; without them this is the app alone.
    pub web_view: bool,
}

/// Keeps the previous reading: processor use is measured between two readings.
pub struct Meter(System);

impl Meter {
    pub fn new() -> Self {
        Meter(System::new())
    }

    /// The app's processes and their use since the last call. The graphics card is read
    /// separately (`gpu`), as that takes a moment.
    pub fn sample(&mut self) -> (HashSet<u32>, Usage) {
        let sys = &mut self.0;
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let me = sysinfo::get_current_pid().ok();
        let started = me
            .and_then(|p| sys.process(p))
            .map_or(0, |p| p.start_time());
        // Linux lists threads alongside processes; they share their process's numbers.
        let is_web_view = |p: &sysinfo::Process| {
            p.thread_kind().is_none()
                && p.name()
                    .to_string_lossy()
                    .to_lowercase()
                    .starts_with(WEB_VIEW)
        };
        let mut ours: HashSet<Pid> = me.into_iter().collect();
        // The web view's processes descend from the app. Walk down until nothing new joins.
        loop {
            let more: Vec<Pid> = sys
                .processes()
                .iter()
                .filter(|(pid, p)| {
                    !ours.contains(pid)
                        && p.parent().is_some_and(|parent| ours.contains(&parent))
                        && is_web_view(p)
                })
                .map(|(pid, _)| *pid)
                .collect();
            if more.is_empty() {
                break;
            }
            ours.extend(more);
        }
        // macOS starts WebKit's processes for the app itself, not as its children: count the
        // ones that started with the app (within a minute), not other apps' older ones.
        if cfg!(target_os = "macos") {
            ours.extend(
                sys.processes()
                    .iter()
                    .filter(|(_, p)| {
                        is_web_view(p) && (started..started + 60).contains(&p.start_time())
                    })
                    .map(|(pid, _)| *pid),
            );
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
        let (mut cpu, mut memory) = (0.0, 0);
        for p in ours.iter().filter_map(|pid| sys.process(*pid)) {
            cpu += p.cpu_usage();
            memory += p.memory();
        }
        let web_view = ours.len() > 1;
        let pids = ours.iter().map(|p| p.as_u32()).collect();
        let usage = Usage {
            cpu: cpu / cores,
            memory_mb: memory as f64 / 1_048_576.0,
            gpu: None,
            web_view,
        };
        (pids, usage)
    }
}

/// The processes' share of the graphics card, from one `nvidia-smi pmon` sample. None when
/// the system can't say (no NVIDIA card or driver).
pub async fn gpu(pids: &HashSet<u32>) -> Option<f32> {
    let mut cmd = tokio::process::Command::new("nvidia-smi");
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd.args(["pmon", "-c", "1", "-s", "u"]).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(gpu_share(&String::from_utf8_lossy(&out.stdout), pids))
}

/// Adds up the "sm" column for the given processes. Processes the card isn't serving don't
/// appear at all, which means they use none of it.
fn gpu_share(pmon: &str, pids: &HashSet<u32>) -> f32 {
    pmon.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            let pid: u32 = cols.get(1)?.parse().ok()?;
            pids.contains(&pid)
                .then(|| cols.get(3)?.parse::<f32>().ok())?
        })
        .sum()
}

#[test]
fn reads_this_apps_share_of_the_card() {
    let pmon = "# gpu         pid   type     sm    mem    enc    dec    jpg    ofa    command\n\
                # Idx           #    C/G      %      %      %      %      %      %    name\n\
                    0       4242     G      7      2      -      -      -      -    twyn-desktop\n\
                    0       4243     G      -      -      -      -      -      -    WebKitWebProces\n\
                    0        999     C     80     40      -      -      -      -    llama-server\n";
    let ours = HashSet::from([4242, 4243]);
    assert_eq!(gpu_share(pmon, &ours), 7.0);
}
