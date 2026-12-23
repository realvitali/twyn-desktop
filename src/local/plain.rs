//! Tool results in Twyn's own words. A small model often runs the right check and then words
//! the answer wrongly, so the result itself has to be able to stand in for the reply.
use super::{Evidence, evidence, process_command, system_checks};
use crate::tools::{self, arg};
use serde_json::Value;

/// The whole question is about an amount or a name that one built-in check returns. Any word
/// outside this list ("how much RAM does Chrome need?") leaves the question to the model.
pub(super) fn only_a_reading(t: &str) -> bool {
    const COMMON: &str = "how much many long what what's whats which is are am the a my this i me have has \
        got do does there of in on for it tell show check please right now currently left free \
        available used total ram memory disk drive hard storage space computer computer's laptop \
        laptop's pc machine machine's system os operating version running been name named called \
        hostname uptime ip address local cpu cores threads";
    const BUSY: &str = "something app apps program programs process processes using uses use eating eats \
        hogging hogs taking up all so most";
    let known = |list: &str, w: &str| list.split_whitespace().any(|k| k == w);
    let mut request = t;
    for polite in ["please ", "can you ", "could you "] {
        request = request.strip_prefix(polite).unwrap_or(request);
    }
    let words: Vec<_> = request
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    let busy = asks_what_is_busy(request);
    words
        .iter()
        .all(|w| known(COMMON, w) || (busy && known(BUSY, w)))
}

/// "Something is eating all my RAM, what is it?"
pub(super) fn asks_what_is_busy(t: &str) -> bool {
    let words: Vec<_> = t.split(|c: char| !c.is_alphanumeric()).collect();
    words.iter().any(|w| matches!(*w, "ram" | "memory"))
        && (words
            .iter()
            .any(|w| matches!(*w, "eating" | "eats" | "hogging" | "hogs"))
            || [
                "taking up",
                "using up",
                "using all",
                "using the most",
                "uses the most",
            ]
            .iter()
            .any(|s| t.contains(s)))
}

fn size(bytes: f64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    if bytes < GIB {
        return format!("{:.0} MiB", bytes / (1u64 << 20) as f64);
    }
    format!("{:.1} GiB", bytes / GIB)
}

/// "47G" and "11Gi" as df and free print them.
fn unit(v: &str) -> String {
    let v = v.trim_end_matches('i');
    match v.char_indices().last() {
        Some((i, u)) if "kmgt".contains(u) => format!("{} {}iB", &v[..i], u.to_ascii_uppercase()),
        _ => v.to_owned(),
    }
}

/// One built-in check as a sentence. None when its output isn't the expected shape.
pub(super) fn reading(cmd: &str, output: &str) -> Option<String> {
    reading_on(std::env::consts::OS, cmd, output)
}

fn reading_on(os: &str, cmd: &str, output: &str) -> Option<String> {
    let checks = system_checks(os);
    let one = output.trim();
    // Tables from PowerShell: a heading, a rule, then the rows.
    let rows = || {
        one.lines()
            .skip_while(|l| !l.trim_start().starts_with("--"))
            .skip(1)
            .filter(|l| !l.trim().is_empty())
    };
    let last_number = |l: &str| l.split_whitespace().last()?.parse::<f64>().ok();
    if cmd == process_command(os) {
        let top: Vec<_> = if os == "windows" {
            rows()
                .filter_map(|l| {
                    let (name, _) = l.trim().rsplit_once(char::is_whitespace)?;
                    Some(format!("- {}: {}", name.trim(), size(last_number(l)?)))
                })
                .take(5)
                .collect()
        } else {
            one.lines()
                .filter_map(|l| {
                    let (name, _) = l.split_once(": ")?;
                    let (_, mib) = l.rsplit_once('(')?;
                    Some(format!("- {name}: {}", mib.strip_suffix(')')?))
                })
                .take(5)
                .collect()
        };
        return (!top.is_empty())
            .then(|| format!("Using the most memory right now:\n\n{}", top.join("\n")));
    }
    let topic = checks.iter().position(|c| *c == cmd)?;
    match (topic, os) {
        (0, "windows") => {
            let drives: Vec<_> = rows()
                .filter_map(|l| {
                    let cols: Vec<_> = l.split_whitespace().collect();
                    let [name, used, free] = cols[..] else {
                        return None;
                    };
                    let (used, free): (f64, f64) = (used.parse().ok()?, free.parse().ok()?);
                    (used + free > 0.).then(|| {
                        format!(
                            "Drive {name}: {} free of {}.",
                            size(free),
                            size(used + free)
                        )
                    })
                })
                .collect();
            (!drives.is_empty()).then(|| drives.join("\n"))
        }
        (1, "windows") => {
            let cols: Vec<f64> = rows()
                .next()?
                .split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect();
            let [free, total] = cols[..] else {
                return None;
            };
            Some(format!(
                "Memory: {} free of {}.",
                size(free * 1024.),
                size(total * 1024.)
            ))
        }
        (0, _) | (1, "linux") => evidence::parse(cmd, output).iter().find_map(|r| {
            let get = |k| r.field(k).map(unit);
            if topic == 0 {
                Some(format!(
                    "Disk: {} free of {}.",
                    get("free").or_else(|| get("available"))?,
                    get("total")?
                ))
            } else {
                // "free" leaves out memory the system gives back on demand.
                Some(format!(
                    "Memory: {} available of {}.",
                    get("available")?,
                    get("total")?
                ))
            }
        }),
        (2, "linux") => Some(format!(
            "This computer has been on for {}.",
            one.strip_prefix("up ")?
        )),
        (3, "linux" | "macos") => {
            let ip = one.split_whitespace().next()?;
            ip.parse::<std::net::IpAddr>().ok()?;
            Some(format!("Local IP address: {ip}."))
        }
        (4, "linux") => one
            .lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map(|v| format!("This computer runs {}.", v.trim_matches('"'))),
        (4, "macos") => {
            let get = |k| Some(one.lines().find_map(|l| l.strip_prefix(k))?.trim());
            Some(format!(
                "This computer runs {} {}.",
                get("ProductName:")?,
                get("ProductVersion:")?
            ))
        }
        (4, "windows") => {
            let (name, version) = rows().next()?.trim().rsplit_once(char::is_whitespace)?;
            Some(format!("This computer runs {} ({version}).", name.trim()))
        }
        (5, _) if one.lines().count() == 1 => Some(format!("This computer is called {one}.")),
        (6, _) => Some(format!(
            "This computer has {} CPU threads.",
            one.parse::<u32>().ok()?
        )),
        _ => None,
    }
}

/// What any successful tool did or returned.
pub(super) fn outcome(name: &str, args: &Value, output: &str) -> Option<String> {
    let quoted = || {
        let mut lines = output.trim().lines();
        let mut shown: Vec<_> = lines.by_ref().take(12).collect();
        if lines.next().is_some() {
            shown.push("…");
        }
        format!("```\n{}\n```", shown.join("\n").replace("```", "'''"))
    };
    let cmd = arg(args, "command");
    Some(match name {
        "write_file" => format!("Saved `{}`.", arg(args, "path")),
        "remember" => "Got it, I’ll remember that.".into(),
        "read_file" => format!("Here is `{}`:\n\n{}", arg(args, "path"), quoted()),
        "run_command" => match (tools::removal_target(cmd), reading(cmd, output)) {
            (Some(path), _) => format!("Deleted `{path}`."),
            (_, Some(said)) => said,
            _ => format!("`{cmd}` returned:\n\n{}", quoted()),
        },
        _ => return None,
    })
}

impl Evidence {
    /// Everything confirmed this turn, for when the model's own summary can't be used.
    pub(super) fn summary(&self) -> Option<String> {
        if self.outcomes.is_empty() {
            return None;
        }
        let mut said = self.outcomes.join("\n\n");
        if self.failed {
            said.push_str("\n\nAnother step didn’t finish. Activity has the details.");
        }
        Some(said)
    }
}

#[test]
fn only_whole_questions_about_a_reading_skip_the_model() {
    for (asked, check) in [
        ("How much disk space do I have left?", Some("df -h /")),
        ("how much ram is free", Some("free -h")),
        ("What's my computer's name?", Some("hostname")),
        ("How many CPU cores does this computer have?", Some("nproc")),
        (
            "Something is eating all my RAM, what is it?",
            Some(process_command("linux")),
        ),
        (
            "Which app is using the most memory?",
            Some(process_command("linux")),
        ),
        ("How much RAM does Chrome need?", None),
        ("How much memory can my laptop take?", None),
        ("How much space do my photos use on this disk?", None),
        (
            "How much disk space do I have and what's the weather?",
            None,
        ),
        ("Don't check my RAM", None),
        ("What is the best laptop name?", None),
    ] {
        assert_eq!(super::machine_probe(asked, None, "linux"), check, "{asked}");
    }
}

#[test]
fn readings_become_sentences() {
    let say = |os, topic: usize, out| reading_on(os, system_checks(os)[topic], out);
    for (os, topic, out, said) in [
        (
            "linux",
            0,
            "Filesystem Size Used Avail Use% Mounted on\n/dev/sda1 252G 21G 47G 31% /",
            "Disk: 47 GiB free of 252 GiB.",
        ),
        (
            "linux",
            1,
            "      total used free shared buff/cache available\nMem:  15Gi 3.0Gi 11Gi 1Mi 1Gi 12Gi\nSwap: 0B 0B 0B",
            "Memory: 12 GiB available of 15 GiB.",
        ),
        (
            "linux",
            2,
            "up 2 hours, 5 minutes",
            "This computer has been on for 2 hours, 5 minutes.",
        ),
        (
            "linux",
            3,
            "192.168.1.7 fd00::1",
            "Local IP address: 192.168.1.7.",
        ),
        (
            "linux",
            4,
            "NAME=\"Mint\"\nPRETTY_NAME=\"Linux Mint 22\"",
            "This computer runs Linux Mint 22.",
        ),
        (
            "macos",
            4,
            "ProductName:\t\tmacOS\nProductVersion:\t\t14.5\nBuildVersion:\t\t23F79",
            "This computer runs macOS 14.5.",
        ),
        (
            "windows",
            0,
            "\r\nName         Used         Free\r\n----         ----         ----\r\nC    107374182400 26843545600\r\nD               0\r\n",
            "Drive C: 25.0 GiB free of 125.0 GiB.",
        ),
        (
            "windows",
            1,
            "\nFreePhysicalMemory TotalVisibleMemorySize\n------------------ ----------------------\n           1048576                4194304\n",
            "Memory: 1.0 GiB free of 4.0 GiB.",
        ),
        (
            "windows",
            4,
            "\nCaption                  Version\n-------                  -------\nMicrosoft Windows 11 Home 10.0.22631\n",
            "This computer runs Microsoft Windows 11 Home (10.0.22631).",
        ),
    ] {
        assert_eq!(say(os, topic, out).as_deref(), Some(said));
    }
    let busy = reading_on(
        "windows",
        process_command("windows"),
        "\nName   WorkingSet64\n----   ------------\nchrome    536870912\n",
    );
    assert_eq!(
        busy.as_deref(),
        Some("Using the most memory right now:\n\n- chrome: 512 MiB")
    );
    assert_eq!(say("linux", 0, "df: command not found"), None);
}
