//! What the first run shows, whichever app draws it: the computer scanned line by line, the
//! twyns that fit it, and each twyn's skills on this computer.
use crate::{
    engine,
    hardware::{GB, Hardware},
    models::{self, CatalogModel},
    servers,
};

/// One line of the hardware scan.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ScanItem {
    pub label: &'static str,
    pub value: String,
    /// A graphics card worth more than most computers, which earns a small reaction.
    pub flex: bool,
}

/// The computer, one fact at a time.
pub fn scan(hw: &Hardware) -> Vec<ScanItem> {
    let item = |label, value: String, flex| ScanItem { label, value, flex };
    let mut items = vec![];
    if !hw.cpu.is_empty() {
        items.push(item("processor", hw.cpu.clone(), false));
    }
    items.push(item(
        "cores",
        if hw.cores > hw.physical_cores && hw.physical_cores > 0 {
            format!("{} ({} threads)", hw.physical_cores, hw.cores)
        } else {
            hw.cores.to_string()
        },
        false,
    ));
    items.push(item("memory", format!("{:.0} GB", hw.ram_gb), false));
    items.push(match &hw.gpu {
        Some(g) => item(
            "graphics",
            format!(
                "{}{}",
                g.name
                    .clone()
                    .unwrap_or_else(|| format!("{} GPU", g.vendor)),
                g.vram_gb
                    .map(|v| format!(" · {v:.0} GB"))
                    .unwrap_or_default()
            ),
            hw.flex(),
        ),
        // Apple Silicon's graphics are built into the chip and share its memory.
        None if hw.unified() => item(
            "graphics",
            format!("{} graphics · shares the memory", hw.cpu.trim()),
            false,
        ),
        None => item("graphics", "none for AI".into(), false),
    });
    // AVX2 is an Intel/AMD feature; ARM chips (Apple Silicon included) have their own.
    let fast_math = match (cfg!(target_arch = "x86_64"), hw.avx2) {
        (true, true) => "yes (AVX2)",
        (true, false) => "no, older chip",
        (false, _) => "yes, built into the chip",
    };
    items.push(item("fast math", fast_math.into(), false));
    items.push(item(
        "room for AI",
        format!("{:.1} GB", hw.model_budget_gb()),
        false,
    ));
    // How Twyn will run on this machine (shown as the engine, not as promises).
    let variant = engine::variants(hw).into_iter().next();
    items.push(item(
        "engine",
        engine::describe(variant.as_deref().unwrap_or("cpu")).to_string(),
        false,
    ));
    items
}

/// The twyns offered on this computer, and which one Twyn recommends.
pub fn choices(hw: &Hardware) -> (Vec<CatalogModel>, String) {
    let mut choices = models::choices(hw);
    let mut recommended = models::recommend(hw).map(|m| m.id).unwrap_or_default();
    // A model the user already runs comes first: ready now, nothing to download.
    if let Some(f) = servers::best() {
        // Don't also offer a download of the very model they already run.
        let family = |id: &str| id.to_lowercase().replace(['-', '_', '.', ':'], "");
        choices.retain(|m| {
            let stem = family(&m.id).replace("q8", "");
            !family(&f.api_model).contains(&stem)
        });
        if choices.len() >= 3 {
            let drop = choices
                .iter()
                .position(|m| m.id != recommended)
                .unwrap_or(0);
            choices.remove(drop);
        }
        // A server being reachable says nothing about how fast it answers.
        if !choices.iter().any(|m| m.id == recommended) {
            recommended.clear();
        }
        choices.insert(0, servers::as_choice(&f));
    }
    (choices, recommended)
}

/// One skill bar: how strong a twyn is at something on this computer, from 0 to 1.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Skill {
    pub name: &'static str,
    pub value: f64,
    /// What the bar means, in plain words.
    pub what: String,
}

/// A twyn's skills on this computer. Empty for a model another app serves, where Twyn can't
/// measure them up front (see `served_facts`).
pub fn skills(hw: &Hardware, m: &CatalogModel) -> Vec<Skill> {
    if servers::get(&m.id).is_some() {
        return vec![];
    }
    let need = models::needed_gb(m.total_bytes());
    let speed = models::estimate(hw, m).unwrap_or(0.0);
    let memory = hw.ram_gb + hw.gpu_memory_gb() * f64::from(!hw.unified());
    vec![
        Skill {
            name: "Mind",
            value: ((m.effective() + 1.0).ln() / 41f64.ln()).min(1.0),
            what: "how much it knows and how well it reasons".into(),
        },
        Skill {
            name: "Handiness",
            value: m.tool_score.unwrap_or(0.0),
            what: match m.tool_score {
                Some(t) => format!("passed {:.0}% of Twyn's hands-on tests", t * 100.0),
                None => "not tested by Twyn yet".into(),
            },
        },
        Skill {
            name: "Speed",
            value: (speed / 60.0).min(1.0),
            what: format!(
                "estimated {:.0} words a second after the reply starts",
                speed * 0.75
            ),
        },
        Skill {
            name: "Weight",
            value: (need / memory.max(1.0)).min(1.0),
            what: format!(
                "{need:.1} GB of your {memory:.0} GB · {:.1} GB download",
                m.total_bytes() as f64 / GB
            ),
        },
    ]
}

/// For a model another app serves: (label, what it means here) pairs instead of skill bars.
pub fn served_facts(m: &CatalogModel) -> Vec<(&'static str, String)> {
    let Some(found) = servers::get(&m.id) else {
        return vec![];
    };
    vec![
        ("Server", found.url),
        (
            "Download",
            if found.local {
                "none, it's already on this computer"
            } else {
                "none, it uses a network address"
            }
            .into(),
        ),
        ("Handiness", "Twyn checks it as you use it".into()),
    ]
}

/// "This is a gaming-tier computer." The tier of the twyn recommended here.
pub fn tier_line(hw: &Hardware) -> Option<String> {
    let tier = models::recommend(hw)?.tier;
    if tier.is_empty() {
        return None;
    }
    let article = if tier.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    Some(format!("This is {article} {tier}-tier computer."))
}
