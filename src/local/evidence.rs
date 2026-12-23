//! Turn-local checks on proposed prose. Never send parsed private rows back to
//! the model: the tool message may deliberately have withheld them.
use super::{Evidence, claims_action, gpu_command, gpu_topic, process_command};

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Disk,
    Folder,
    Gpu,
    Ram,
    Swap,
    Process,
    Other,
}

pub(super) struct Reading {
    source: Source,
    row: String,
    fields: Vec<(String, String)>,
}

fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| !c.is_alphanumeric() && !"/._-%\\~".contains(c))
        .map(|w| w.trim_matches('.'))
        .filter(|w| !w.is_empty() && *w != "-")
        .collect()
}

fn field(word: &str) -> Option<&'static str> {
    Some(match word {
        "uses" | "used" | "using" | "usage" | "occupied" | "consumed" | "utilized" => "used",
        "free" | "left" | "remaining" | "unused" => "free",
        "available" | "avail" => "available",
        "total" | "capacity" | "size" => "total",
        "shared" => "shared",
        "buff/cache" | "cache" | "cached" => "cache",
        _ => return None,
    })
}

fn unit(w: &str) -> bool {
    matches!(
        w,
        "bytes"
            | "b"
            | "kb"
            | "kib"
            | "mb"
            | "mib"
            | "gb"
            | "gib"
            | "tb"
            | "tib"
            | "ki"
            | "mi"
            | "gi"
            | "ti"
            | "k"
            | "m"
            | "g"
            | "t"
            | "%"
    )
}

fn compact(s: &str) -> String {
    s.split_whitespace().collect()
}

pub(super) fn parse(cmd: &str, output: &str) -> Vec<Reading> {
    use Source::*;
    let cmd = cmd.strip_prefix("sudo ").unwrap_or(cmd);
    let program = cmd.split_whitespace().next().unwrap_or("");
    let fixed = |probe: fn(&str) -> &'static str| {
        ["linux", "windows", "macos"]
            .iter()
            .any(|os| probe(os) == cmd)
    };
    let mut source = match program {
        "df" | "Get-PSDrive" | "Get-Volume" => Disk,
        "du" => Folder,
        "free" | "vm_stat" => Ram,
        "nvidia-smi" | "lspci" => Gpu,
        _ if fixed(gpu_command) => Gpu,
        _ if fixed(process_command) => Process,
        _ if cmd.contains("FreePhysicalMemory") => Ram,
        _ => Other,
    };
    // The CSV column order comes from the query, even when headers are omitted.
    let query = cmd
        .split_once("--query-gpu=")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or("name,memory.total,memory.used,memory.free");
    let mut rows = Vec::new();
    for line in output.lines() {
        let row = line.trim().to_ascii_lowercase();
        let cols: Vec<_> = row.split_whitespace().collect();
        let Some(&first) = cols.first() else { continue };
        let mut fields = Vec::new();
        let mut add = |key: &str, value: &str| {
            if value.trim().starts_with(|c: char| c.is_ascii_digit()) {
                fields.push((key.to_owned(), compact(value)));
            }
        };
        match first {
            "filesystem" => source = Disk,
            "mem:" => source = Ram,
            "swap:" => source = Swap,
            _ => {}
        }
        match source {
            Gpu => {
                for (key, value) in query.split(',').zip(row.split(',')) {
                    if let Some(key) = key.strip_prefix("memory.").and_then(field) {
                        add(key, value);
                    }
                }
            }
            Disk if program == "Get-PSDrive" && cols.len() >= 3 => {
                add("used", cols[1]);
                add("free", cols[2]);
            }
            Disk if first == "disk:" && cols.len() == 3 => {
                if let Some(key) = field(cols[2]) {
                    add(key, cols[1]);
                }
            }
            Disk => {
                // df: [filesystem] size used avail [use% ...] mount
                let offset = usize::from(!first.starts_with(|c: char| c.is_ascii_digit()));
                if let [size, used, free, rest @ ..] = &cols[offset..] {
                    add("total", size);
                    add("used", used);
                    add("free", free);
                    if let Some(percent) = rest.first().filter(|w| w.ends_with('%')) {
                        add("used", percent);
                    }
                }
            }
            Ram if cmd.contains("FreePhysicalMemory") && cols.len() == 2 => {
                add("free", first);
                add("total", cols[1]);
            }
            Ram | Swap if matches!(first, "mem:" | "swap:") => {
                let keys = ["total", "used", "free", "shared", "cache", "available"];
                for (key, value) in keys.into_iter().zip(&cols[1..]) {
                    add(key, value);
                }
            }
            Folder => add("used", first),
            _ => {}
        }
        rows.push(Reading {
            source,
            row,
            fields,
        });
    }
    rows
}

impl Reading {
    pub(super) fn field(&self, name: &str) -> Option<&str> {
        let (_, value) = self.fields.iter().find(|(key, _)| key == name)?;
        Some(value)
    }

    pub(super) fn supports(&self, line: &str) -> bool {
        use Source::*;
        let actual = words(&self.row);
        let claimed = words(line);
        if (gpu_topic(line) && self.source != Gpu)
            || (claimed
                .iter()
                .any(|w| matches!(*w, "disk" | "storage" | "filesystem"))
                && !matches!(self.source, Disk | Folder))
            || (claimed.contains(&"swap") && self.source != Swap)
            || (claimed.contains(&"ram") && !matches!(self.source, Ram | Process))
            || (claimed.contains(&"memory") && matches!(self.source, Disk | Folder))
            || (self.source == Disk
                && claimed
                    .iter()
                    .any(|w| matches!(*w, "folder" | "directory" | "downloads" | "cache")))
        {
            return false;
        }
        if matches!(self.source, Folder | Process)
            && !actual.iter().any(|w| {
                !w.starts_with(|c: char| c.is_ascii_digit()) && !unit(w) && claimed.contains(w)
            })
        {
            return false;
        }
        if claimed.iter().any(|w| {
            (w.starts_with('/')
                || w.contains('\\')
                || w.starts_with("~/")
                || matches!(
                    *w,
                    "nvidia"
                        | "geforce"
                        | "rtx"
                        | "gtx"
                        | "radeon"
                        | "amd"
                        | "intel"
                        | "arc"
                        | "ti"
                ))
                && !actual.contains(w)
        }) {
            return false;
        }
        // Keep a single target for all figures on a line. Within it, bind
        // labels in order for both "used: X, free: Y" and "X used, Y free".
        let mut labels = Vec::new();
        let mut values = Vec::new();
        for (i, &word) in claimed.iter().enumerate() {
            if word == "of"
                && !values.is_empty()
                && claimed
                    .get(i + 1)
                    .is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()))
                && !claimed.get(i + 2).is_some_and(|w| *w == "total")
                && !claimed.get(i + 3).is_some_and(|w| *w == "total")
            {
                labels.push("total");
            } else if let Some(key) = field(word) {
                labels.push(key);
            } else if word.starts_with(|c: char| c.is_ascii_digit()) {
                let next = claimed.get(i + 1).copied().filter(|w| unit(w));
                let value = format!("{word}{}", next.unwrap_or(""));
                if self.fields.iter().any(|(_, v)| *v == value) {
                    values.push(value);
                } else if !actual.contains(&word)
                    || next.is_some_and(|u| !actual.windows(2).any(|p| p == [word, u]))
                    || (!self.fields.is_empty() && (self.source != Gpu || next.is_some()))
                {
                    return false;
                }
            }
        }
        if values.is_empty() {
            return labels.is_empty()
                || (self.source == Process && labels.iter().all(|&key| key == "used"));
        }
        if labels.is_empty() && self.source == Folder {
            return true;
        }
        labels.len() == values.len()
            && labels.iter().zip(values).all(|(&label, value)| {
                self.fields.iter().any(|(key, v)| {
                    *v == value
                        && (key == label
                            || (key == "free" && label == "available" && self.source != Ram))
                })
            })
    }
}

pub(super) fn unsupported_property(text: &str, rows: &[Reading]) -> bool {
    let hardware = rows
        .iter()
        .any(|r| matches!(r.source, Source::Disk | Source::Gpu))
        || ((gpu_topic(text) || text.contains("disk"))
            && [
                "your ",
                "this ",
                "looks ",
                "is healthy",
                "is fine",
                "is normal",
                "health:",
                "temperature is",
                "°c",
            ]
            .iter()
            .any(|w| text.contains(w)));
    let text = text.replace('’', "'");
    text.split(['.', '!', ';', '\n', ','])
        .flat_map(|s| s.split(" but "))
        .any(|part| {
            let unknown = [
                "unknown",
                "unclear",
                "unavailable",
                "not measured",
                "not shown",
                "not checked",
                "not reported",
                "not enough",
                "can't",
                "cannot",
                "couldn't",
                "doesn't show",
                "doesn't tell",
                "does not show",
                "does not tell",
                "no data",
                "no information",
                "didn't check",
                "not verified",
                "doesn't establish",
                "does not establish",
                "doesn't indicate",
                "doesn't measure",
                "not included",
                "not provided",
                "not available",
                "didn't measure",
                "doesn't report",
            ]
            .iter()
            .any(|s| part.contains(s));
            if part.trim_end().ends_with('?') {
                return false;
            }
            if unknown {
                return hardware
                    && part.split_once(" and ").is_some_and(|(a, b)| {
                        ["looks healthy", "is healthy", "looks good", "is normal"]
                            .iter()
                            .any(|s| a.contains(s) || b.contains(s))
                    });
            }
            let ranking = [
                "largest",
                "biggest",
                "most space",
                "top offender",
                "taking up the most",
            ]
            .iter()
            .any(|s| part.contains(s))
                && (text.contains("folder")
                    || text.contains("director")
                    || text.contains('/')
                    || rows.iter().any(|r| r.source == Source::Disk));
            ranking
                || (hardware
                    && [
                        "healthy",
                        "health is",
                        "health:",
                        "health looks",
                        "temperature",
                        "temp:",
                        "°c",
                        "overheat",
                        "running hot",
                        "running cool",
                        "looks good",
                        "looks fine",
                        "is fine",
                        "working fine",
                        "working well",
                        "good shape",
                        "good condition",
                        "no issues",
                        "no problems",
                        "normal",
                        "operating correctly",
                        "running smoothly",
                        "running well",
                        "running fine",
                        "working properly",
                        "in good health",
                        "health seems",
                    ]
                    .iter()
                    .any(|s| part.contains(s)))
        })
}

// Tokenize prose, preserving quoted paths (including spaces and punctuation).
// Compare targets case-sensitively; never look for a matching substring.
fn tokens(sentence: &str) -> Vec<&str> {
    sentence
        .split('`')
        .enumerate()
        .flat_map(|(i, part)| {
            if i % 2 == 1 {
                vec![part]
            } else {
                part.split(|c: char| c.is_whitespace() || ",;\"".contains(c))
                    .map(|s| {
                        s.trim_matches(['*', '\'', '!', '(', ')'])
                            .trim_end_matches('.')
                    })
                    .filter(|s| !s.is_empty())
                    .collect()
            }
        })
        .collect()
}

fn unsupported_clause(e: &Evidence, sentence: &str) -> bool {
    let parts = tokens(sentence);
    let lower: Vec<_> = parts.iter().map(|w| w.to_ascii_lowercase()).collect();
    let action = claims_action(sentence);
    let path = sentence.contains('`') || parts.iter().any(|s| s.contains(['/', '\\', '.']));
    let routine = lower.iter().any(|w| w == "routine")
        || e.scheduled.iter().any(|action| lower.contains(action));
    let mut routine_claim = false;
    let mut verified = false;
    let mut targets = Vec::new();
    for (i, w) in lower.iter().enumerate() {
        let before = lower[..i].last().map(String::as_str);
        if matches!(
            before,
            Some("not" | "never" | "nothing" | "wasn't" | "weren't" | "isn't")
        ) || (before == Some("was") && i >= 2 && lower[i - 2] == "nothing")
        {
            continue;
        }
        let asserted = verified
            || action
            || i == 0
            || matches!(
                before,
                Some("i" | "i've" | "and" | "also" | "just" | "have" | "then")
            )
            || (matches!(before, Some("was" | "were" | "been" | "is"))
                && (path
                    || routine
                    || lower
                        .iter()
                        .any(|w| matches!(w.as_str(), "file" | "report" | "reminder" | "it"))
                    || !e.writes.is_empty()
                    || !e.removals.is_empty()));
        let allowed = match w.trim_end_matches(':') {
            "saved" | "created" if routine && !path && asserted => {
                if e.scheduled.is_empty()
                    || routine_claim
                    || !lower.iter().all(|w| {
                        matches!(
                            w.as_str(),
                            "i" | "i've"
                                | "have"
                                | "your"
                                | "a"
                                | "the"
                                | "routine"
                                | "saved"
                                | "created"
                                | "was"
                                | "has"
                                | "been"
                                | "in"
                                | "twyn"
                        ) || e.scheduled.contains(w)
                    })
                {
                    return true;
                }
                routine_claim = true;
                verified = true;
                continue;
            }
            "removed" | "deleted" => &e.removals,
            "saved" | "created" | "written" | "wrote" | "updated" | "overwritten" => &e.writes,
            "scheduled" => {
                if e.scheduled.is_empty() || !routine || routine_claim {
                    return true;
                }
                routine_claim = true;
                verified = true;
                continue;
            }
            "installed" | "uninstalled" | "moved" | "copied" | "renamed" | "cleared" | "freed"
            | "emptied" | "cleaned" | "executed" | "ran" | "sent" | "uploaded" | "downloaded"
            | "restarted" | "enabled" | "disabled" | "changed" | "modified" | "backed"
            | "emailed" | "launched" | "unlocked" => {
                if asserted {
                    return true;
                }
                continue;
            }
            _ => continue,
        };
        if !asserted && !path {
            continue;
        }
        // Each verb needs an adjacent matching object (or passive subject).
        // A path elsewhere in the response cannot vouch for this verb.
        let object = (i + 1..parts.len()).find(|&j| {
            allowed.iter().any(|p| p == parts[j])
                || !matches!(
                    lower[j].as_str(),
                    "the"
                        | "your"
                        | "file"
                        | "report"
                        | "to"
                        | "as"
                        | "at"
                        | "in"
                        | "it"
                        | "successfully"
                )
        });
        let subject = (0..i).rev().find(|&j| {
            !matches!(
                lower[j].as_str(),
                "has" | "was" | "been" | "is" | "successfully"
            )
        });
        let target = if matches!(before, Some("was" | "been" | "is"))
            || (before == Some("successfully") && i >= 2 && lower[i - 2] == "been")
        {
            subject
        } else {
            object
        };
        let Some(j) = target.filter(|&j| allowed.iter().any(|p| p == parts[j])) else {
            return true;
        };
        targets.push(j);
        verified = true;
    }
    if sentence
        .to_ascii_lowercase()
        .contains("i set up the reminder")
    {
        return true;
    }
    if !verified {
        return action;
    }
    // Reject additional objects, including bare names in "saved A and B".
    parts.iter().enumerate().any(|(i, w)| {
        !targets.contains(&i)
            && (w.contains(['/', '\\', '.'])
                || sentence.contains(&format!("`{w}`"))
                || (i > 0
                    && targets.contains(&(i - 1))
                    && !matches!(
                        lower[i].as_str(),
                        "and" | "was" | "is" | "has" | "successfully" | "for" | "with" | "then"
                    ))
                || (i > 0
                    && matches!(lower[i - 1].as_str(), "and" | "plus" | "&")
                    && !matches!(
                        lower[i].as_str(),
                        "i" | "saved" | "wrote" | "created" | "deleted" | "removed" | "scheduled"
                    )))
    })
}

pub(super) fn unsupported_effect(e: &Evidence, text: &str) -> bool {
    let text = text.replace('’', "'");
    text.split(['\n', ';', '!'])
        .flat_map(|s| s.split(". "))
        .any(|s| unsupported_clause(e, s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn probe(command: &str, output: &str) -> Evidence {
        let mut e = Evidence::default();
        e.success("run_command", &json!({"command":command}), output);
        e
    }

    fn replies(e: &Evidence, good: &[&str], bad: &[&str]) {
        for reply in good {
            assert!(!e.unsupported(reply), "rejected: {reply}");
        }
        for reply in bad {
            assert!(e.unsupported(reply), "accepted: {reply}");
        }
    }

    #[test]
    fn macos_df_available_is_not_size() {
        let e = probe(
            "df -h",
            "Filesystem Size Used Avail Capacity iused ifree %iused Mounted on\n/dev/disk3s1s1 117Gi 15Gi 36Gi 30% 401k 375M 0% /",
        );
        replies(
            &e,
            &["Disk: 36Gi free."],
            &["Disk: 117Gi free.", "You have 117Gi available."],
        );
    }

    #[test]
    fn filesystem_columns_and_folder_scope() {
        let e = probe(
            "df -h /",
            "Filesystem Size Used Avail Use% Mounted on\n/dev/test 100G 60G 40G 60% /",
        );
        replies(
            &e,
            &[
                "Your disk has 40G free.",
                "Disk: 60G used, 40G available.",
                "Used: 60G. Free: 40G.",
                "I can't tell which folder is largest.",
            ],
            &[
                "Disk: 60G free.",
                "40G used, 60G free.",
                "Disk: 60% free.",
                "Disk: 100G used.",
                "RAM: 40G free.",
                "The biggest directory is the cache.",
                "Your Downloads folder takes up the most space.",
                "Disk looks healthy.",
                "40G free on `/other`.",
                "Disk: 40 GB free.",
            ],
        );
        let du = probe("du -sh /data", "40G /data");
        replies(
            &du,
            &["`/data` uses 40G."],
            &["`/data` has 40G free.", "`/other` uses 40G."],
        );
    }

    #[test]
    fn memory_free_and_available_are_distinct() {
        let e = probe(
            "free -h",
            "Mem: 32Gi 20Gi 4Gi 1Gi 8Gi 11Gi\nSwap: 2Gi 0B 2Gi",
        );
        replies(
            &e,
            &["RAM: 4Gi free, 11Gi available.", "Swap: 2Gi free."],
            &[
                "RAM: 11Gi free.",
                "RAM: 4Gi available.",
                "Swap: 20Gi used.",
                "RAM: 2Gi free.",
            ],
        );
    }

    #[test]
    fn process_and_file_targets_stay_separate_from_measurements() {
        let out = super::super::process_rows("RSS COMMAND\n524288 editor\n1024 viewer");
        let mut e = probe(process_command(std::env::consts::OS), &out);
        e.success("write_file", &json!({"path":"report-2.txt"}), "Saved");
        replies(
            &e,
            &["The editor uses 512 MiB.\nI saved `report-2.txt`."],
            &[
                "The viewer uses 512 MiB.",
                "The editor uses 512 GB.",
                "The editor uses 512 MiB.\nI saved `report-3.txt`.",
            ],
        );
    }

    #[test]
    fn gpu_memory_does_not_diagnose_health() {
        let e = probe(
            gpu_command(std::env::consts::OS),
            "name, memory.total [MiB], memory.used [MiB], memory.free [MiB]\nNVIDIA RTX 4000, 8192 MiB, 3072 MiB, 5120 MiB",
        );
        replies(
            &e,
            &[
                "Your NVIDIA RTX 4000 has 5120 MiB free.",
                "VRAM: 3072 MiB used and 5120 MiB free.",
                "GPU health and temperature are unknown.",
                "I can't assess GPU health from this reading.",
            ],
            &[
                "Your GPU looks healthy.",
                "Looks healthy!",
                "GPU temperature is normal.",
                "The GPU is healthy, with 5120 MiB free.",
                "GPU: 3072 MiB free.",
                "Used: 5120 MiB, free: 3072 MiB.",
                "RTX 5000: 5120 MiB free.",
                "GPU: 8192 MiB used.",
                "VRAM: 5120 GB free.",
            ],
        );
        let reordered = probe(
            "nvidia-smi --query-gpu=memory.free,memory.used --format=csv",
            "24 MiB, 16 MiB",
        );
        replies(&reordered, &["GPU: 24 MiB free."], &["GPU: 16 MiB free."]);
    }

    #[test]
    fn changes_bind_each_operation_to_its_own_target() {
        let mut e = Evidence::default();
        e.success("write_file", &json!({"path":"A.txt"}), "Saved");
        e.removals.push("old.txt".into());
        replies(
            &e,
            &[
                "I saved `A.txt`.",
                "I wrote the report to A.txt.",
                "`A.txt` was saved.",
                "Saved A.txt and removed old.txt.",
                "I saved `A.txt`. I couldn't save `B.txt`.",
            ],
            &[
                "Saved B.txt.",
                "Saved a.txt.",
                "I saved `A.txt` and `B.txt`.",
                "I saved A.txt, B.txt.",
                "I saved A.txt, then installed an update.",
                "I saved A.txt. I also deleted B.txt.",
                "I saved old.txt and removed A.txt.",
                "I saved A.txt and scheduled the reminder.",
                "I copied A.txt.",
                "I saved B.txt after reading A.txt.",
                "I saved A.txt and freed space.",
            ],
        );
    }

    #[test]
    fn a_routine_does_not_verify_a_file_or_an_extra_action() {
        let mut e = Evidence::default();
        e.success("schedule", &json!({"action":"reminder"}), "Saved");
        replies(
            &e,
            &["I scheduled your reminder.", "The routine was saved."],
            &[
                "I scheduled a report.",
                "I saved `note.txt`.",
                "I scheduled a reminder and installed an update.",
            ],
        );
        e.success("write_file", &json!({"path":"A"}), "Saved");
        replies(
            &e,
            &["I saved A."],
            &["Saved A, B.", "I saved .A.", "I saved A. I backed it up."],
        );
    }
}
