//! Tested models, where they live on disk, and which one suits this machine.
use crate::{
    download::{self, Progress},
    engine::data_dir,
    hardware::{GB, Hardware},
};
use anyhow::Result;
use reqwest::Client;
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CatalogModel {
    pub id: String,
    pub label: String,
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
    /// Share of Twyn's tool-calling checks passed.
    pub tool_score: Option<f64>,
    /// How sure this model has to be of a remembered fact before it's worth showing, from
    /// Twyn's fact tests. None: it sounds just as sure when it's wrong.
    pub recall: Option<f64>,
    /// How it's introduced to new users: an epithet, a short description, its shape and color.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub blurb: String,
    #[serde(default)]
    pub shape: String,
    #[serde(default)]
    pub color: String,
    /// Independent general-intelligence rating (Artificial Analysis Intelligence Index).
    pub smarts: Option<f64>,
    /// Where the numbers come from.
    #[serde(default)]
    pub sources: String,
    /// Which class of computer it's meant for: tiny, small, mid, high or ultimate.
    #[serde(default)]
    pub tier: String,
    /// Parameters in billions, and how many are active per word for mixture-of-experts
    /// models (which run about as fast as a model that size).
    #[serde(default)]
    pub params: f64,
    pub active: Option<f64>,
    #[serde(default)]
    pub license: Option<String>,
    /// The Hugging Face repo, which also tells versions of the same model apart from others.
    #[serde(default)]
    pub repo: String,
    /// Big models come as several files that load together.
    #[serde(default)]
    pub parts: Vec<Part>,
    /// A small helper that drafts ahead so answers arrive sooner (identical answers).
    pub draft: Option<DraftFile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DraftFile {
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
    /// llama.cpp's --spec-type: draft-mtp, draft-dflash or draft-eagle3.
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Part {
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
}

impl CatalogModel {
    /// On a dedicated card don't depend on a favorable split of active
    /// layers between RAM and VRAM. A CPU-sized model can still qualify.
    pub fn responsive(&self, hw: &Hardware) -> bool {
        let gpu = hw.gpu_memory_gb();
        if !hw.unified() && gpu > 0. && needed_gb(self.total_bytes()) > gpu * 0.85 {
            let mut cpu = hw.clone();
            cpu.gpu = None;
            return estimate(&cpu, self).is_some_and(|s| s >= MIN_SPEED);
        }
        estimate(hw, self).is_some_and(|s| s >= MIN_SPEED)
    }

    pub fn total_bytes(&self) -> u64 {
        self.bytes
            .saturating_add(self.draft.as_ref().map_or(0, |d| d.bytes))
    }
    /// Every file to download, in order. The first one is what the engine opens.
    pub fn parts(&self) -> Vec<Part> {
        if self.parts.is_empty() {
            vec![Part {
                url: self.url.clone(),
                sha256: self.sha256.clone(),
                bytes: self.bytes,
            }]
        } else {
            self.parts.clone()
        }
    }
    fn file(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or(&self.id)
    }
    /// Effective size in billions: mixture-of-experts models are worth roughly the geometric
    /// mean of their total and active size.
    pub fn effective(&self) -> f64 {
        let params = if self.params > 0.0 {
            self.params
        } else {
            self.bytes as f64 / GB * 1.6
        };
        (params * params * self.active_share()).sqrt()
    }
    /// The share of the model that does the work for each word.
    pub fn active_share(&self) -> f64 {
        match self.active {
            Some(a) if self.params > 0.0 => (a / self.params).min(1.0),
            _ => 1.0,
        }
    }
}

fn file_name(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

/// For "name-00002-of-00003.gguf": the part number and count.
fn part_of(file: &str) -> Option<(u32, u32)> {
    let (head, tail) = file.strip_suffix(".gguf")?.rsplit_once("-of-")?;
    let n: u32 = tail.parse().ok()?;
    let i: u32 = head.rsplit('-').next()?.parse().ok()?;
    Some((i, n))
}

/// Curated, tested models. Kept as data so it can be updated without code changes.
pub fn catalog() -> Vec<CatalogModel> {
    serde_json::from_str(include_str!("../models.json")).expect("models.json is valid")
}

pub fn dir() -> PathBuf {
    data_dir().join("models")
}

/// A model on disk. Catalog models use their id; any other .gguf the user adds uses its file name.
#[derive(Debug, Clone)]
pub struct Installed {
    pub name: String,
    /// The file the engine opens (the first part of a split model).
    pub path: PathBuf,
    /// Every file, for removing it.
    pub files: Vec<PathBuf>,
    pub bytes: u64,
}

/// A model's helper files on disk, wherever they are downloaded to (here: its draft helper).
fn helper_paths(m: &CatalogModel) -> Vec<PathBuf> {
    m.draft
        .iter()
        .map(|d| dir().join(file_name(&d.url)))
        .collect()
}

/// Delete helper files that no installed model needs anymore, after a model is removed. A
/// helper two models share stays while either is installed.
pub fn prune_helpers() {
    let cat = catalog();
    let installed: Vec<String> = installed().into_iter().map(|m| m.name).collect();
    let needed: Vec<PathBuf> = cat
        .iter()
        .filter(|m| installed.contains(&m.id))
        .flat_map(helper_paths)
        .collect();
    for path in cat.iter().flat_map(helper_paths) {
        if !needed.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Every file of the model that `path` opens: all parts of a split model ("name-00001-of-00003.gguf"
/// and the rest), or just `path` itself.
pub fn files_of(path: &Path) -> Vec<PathBuf> {
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    match part_of(&file) {
        Some((1, n)) => (1..=n)
            .map(|i| path.with_file_name(file.replace("-00001-of-", &format!("-{i:05}-of-"))))
            .collect(),
        _ => vec![path.to_path_buf()],
    }
}

/// Bytes on disk of the model that `path` opens, counting every part of a split model. The
/// first part of a split model can be almost empty, so its own size says nothing.
pub fn size_on_disk(path: &Path) -> u64 {
    files_of(path)
        .iter()
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum()
}

pub fn installed() -> Vec<Installed> {
    let cat = catalog();
    // Helper files sit next to the models but aren't models of their own.
    let helpers: Vec<PathBuf> = cat.iter().flat_map(helper_paths).collect();
    std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension()? != "gguf" || helpers.contains(&path) {
                return None;
            }
            let file = path.file_name()?.to_string_lossy().to_string();
            // A split model is one model, listed by its first part and present only when
            // every part is.
            if part_of(&file).is_some_and(|(i, _)| i != 1) {
                return None;
            }
            let files = files_of(&path);
            if !files.iter().all(|f| f.is_file()) {
                return None;
            }
            let bytes = size_on_disk(&path);
            let name = cat.iter().find(|m| m.file() == file).map_or_else(
                || path.file_stem().unwrap().to_string_lossy().to_string(),
                |m| m.id.clone(),
            );
            Some(Installed {
                name,
                bytes,
                path,
                files,
            })
        })
        .collect()
}

pub async fn download(http: &Client, m: &CatalogModel, progress: &Progress) -> Result<()> {
    crate::lockdown::require_online()?;
    std::fs::create_dir_all(dir())?;
    let parts = m.parts();
    let have: u64 = parts
        .iter()
        .map(|p| {
            let f = dir().join(file_name(&p.url));
            f.metadata()
                .or_else(|_| f.with_extension("part").metadata())
                .map_or(0, |f| f.len())
        })
        .sum();
    let required = m.bytes.saturating_sub(have) + 256 * 1024 * 1024;
    let available = fs2::available_space(dir())?;
    anyhow::ensure!(
        available >= required,
        "Free up {} MB on the drive containing {} and retry",
        (required - available).div_ceil(1_000_000),
        dir().display()
    );
    // One progress bar across all parts, with the draft helper (if any) last.
    let mut parts = parts;
    if let Some(d) = &m.draft {
        parts.push(Part {
            url: d.url.clone(),
            sha256: d.sha256.clone(),
            bytes: d.bytes,
        });
    }
    let total = parts.iter().map(|p| p.bytes).sum::<u64>();
    let mut before = 0;
    for p in &parts {
        let file = dir().join(file_name(&p.url));
        if !file.is_file() {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<download::Step>();
            let out = progress.clone();
            let relay = tokio::spawn(async move {
                while let Some(s) = rx.recv().await {
                    let _ = out.send(download::Step {
                        done: before + s.done,
                        total,
                        ..s
                    });
                }
            });
            let got =
                download::fetch(http, &p.url, &p.sha256, &file, "Downloading the model", &tx).await;
            drop(tx);
            let _ = relay.await;
            got?;
        }
        before += p.bytes;
    }
    Ok(())
}

#[test]
fn split_files() {
    assert_eq!(
        part_of("Qwen4-35B-A3B-Q4_K_M-00002-of-00003.gguf"),
        Some((2, 3))
    );
    assert_eq!(part_of("Qwen3-1.7B-Q4_K_M.gguf"), None);
    let m = catalog().into_iter().find(|m| m.id == "qwen4-35b").unwrap();
    assert_eq!(m.parts().len(), 3);
    assert_eq!(m.parts().iter().map(|p| p.bytes).sum::<u64>(), m.bytes);
}

#[test]
fn helpers_are_not_models() {
    let home = std::env::temp_dir().join(format!("twyn-helpers-{}", std::process::id()));
    crate::engine::TEST_HOME.with(|h| *h.borrow_mut() = Some(home.clone()));
    std::fs::create_dir_all(dir()).unwrap();
    let m = catalog()
        .into_iter()
        .find(|m| m.draft.is_some() && m.parts.is_empty())
        .expect("a one-file model with a draft helper");
    let model = dir().join(m.file());
    let helper = helper_paths(&m).remove(0);
    for f in [&model, &helper] {
        std::fs::write(f, b"x").unwrap();
    }
    let names: Vec<String> = installed().into_iter().map(|i| i.name).collect();
    assert_eq!(names, vec![m.id.clone()]);
    // The helper stays while its model is installed, and goes with it.
    prune_helpers();
    assert!(helper.is_file());
    std::fs::remove_file(&model).unwrap();
    prune_helpers();
    assert!(!helper.exists());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn split_model_size_counts_every_part() {
    let dir = std::env::temp_dir().join(format!("twyn-split-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Like the catalog's big models: a tiny first part holding the header, then the weights.
    let sizes = [8_000_u64, 3_000_000, 2_000_000];
    for (i, len) in sizes.iter().enumerate() {
        let f =
            std::fs::File::create(dir.join(format!("Big-Q4-{:05}-of-00003.gguf", i + 1))).unwrap();
        f.set_len(*len).unwrap();
    }
    let first = dir.join("Big-Q4-00001-of-00003.gguf");
    assert_eq!(files_of(&first).len(), 3);
    assert_eq!(size_on_disk(&first), sizes.iter().sum::<u64>());
    // A single-file model is just itself.
    let single = dir.join("Small-Q4.gguf");
    std::fs::File::create(&single)
        .unwrap()
        .set_len(1_234)
        .unwrap();
    assert_eq!(files_of(&single), vec![single.clone()]);
    assert_eq!(size_on_disk(&single), 1_234);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Fetch a model's draft helper if it has one that isn't downloaded yet, so people who had
/// the model before helpers existed get the speed-up too. Best effort: Twyn runs without it.
pub async fn ensure_draft(http: &Client, id: &str, progress: &Progress) {
    if crate::lockdown::enabled() {
        return;
    }
    let Some(d) = catalog()
        .into_iter()
        .find(|m| m.id == id)
        .and_then(|m| m.draft)
    else {
        return;
    };
    let file = dir().join(file_name(&d.url));
    if file.is_file() || std::env::var_os("TWYN_NO_DRAFT").is_some() {
        return;
    }
    if let Err(e) = download::fetch(
        http,
        &d.url,
        &d.sha256,
        &file,
        "Adding a speed boost",
        progress,
    )
    .await
    {
        crate::log_error(&e.context("draft helper download"));
    }
}

/// The downloaded draft helper for a model, if it has one.
pub fn draft(id: &str) -> Option<crate::engine::Draft> {
    if std::env::var_os("TWYN_NO_DRAFT").is_some() {
        return None;
    }
    let d = catalog().into_iter().find(|m| m.id == id)?.draft?;
    let path = dir().join(file_name(&d.url));
    path.is_file()
        .then_some(crate::engine::Draft { path, kind: d.kind })
}

/// Memory a model needs while running: weights plus working memory for a 4k context.
pub fn needed_gb(bytes: u64) -> f64 {
    bytes as f64 / GB * 1.05 + 0.45
}

/// Estimated tokens per second on this machine, or None if it doesn't fit
/// comfortably. Each word reads the model's active weights once, so speed is memory speed
/// over active size; a model too big for the GPU runs partly from slower system memory.
/// "Comfortably" leaves room for the user's own programs: a model may take at most half the
/// RAM next to a GPU, and most but not all of it on a computer without one.
pub fn estimate(hw: &Hardware, m: &CatalogModel) -> Option<f64> {
    let need = needed_gb(m.total_bytes());
    let active = m.bytes as f64 / GB * m.active_share();
    let budget = hw.model_budget_gb().min(hw.available_for_model());
    let gpu = hw.gpu_memory_gb();
    if hw.unified() {
        return (need <= budget * 0.85).then(|| hw.gpu_bandwidth() * 0.6 / active);
    }
    if gpu > 0.0 {
        if budget < 1.0 || need > gpu + budget * 0.5 {
            return None;
        }
        let on_gpu = (gpu / need).min(1.0);
        let seconds =
            active * (on_gpu / (hw.gpu_bandwidth() * 0.6) + (1.0 - on_gpu) / hw.cpu_bandwidth());
        return Some(1.0 / seconds);
    }
    (need <= (budget * 0.7).max(budget - 4.0)).then(|| hw.cpu_bandwidth() / active)
}

/// Slower than this (about six words a second) feels broken in a chat.
const MIN_SPEED: f64 = 8.0;

/// How good a choice a model is for this machine: capability (effective size, corrected by
/// Twyn's own measured tool score), a bit for speed, a bit against a huge first download.
fn score(hw: &Hardware, m: &CatalogModel) -> Option<f64> {
    let speed = estimate(hw, m)?;
    // What it knows grows with its full size; how well it thinks per word, with what's active.
    let params = if m.params > 0.0 {
        m.params
    } else {
        m.bytes as f64 / GB * 1.6
    };
    let capability = 0.5 * params.ln() + 0.5 * m.effective().ln();
    // Twyn's tool test is a gate (failing models are filtered out before this) and a small
    // nudge: most good models pass it, so it can't tell a 4B from a 35B.
    let measured = m.tool_score.map_or(-0.1, |t| (t - 0.9) * 1.5);
    // Speed matters a lot: a twyn takes several steps per answer when it uses tools.
    // Past about 15 tokens a second it all feels instant; below 10 it starts to drag.
    let quick = (speed / 10.0).ln().clamp(-1.5, 0.4);
    let download = -0.15 * (m.bytes as f64 / GB / 10.0).ln().max(0.0);
    Some(capability + measured + quick + download)
}

/// The models this machine should be offered, best first: they fit, they're quick enough,
/// they didn't fail Twyn's tests, and only the best file of each model is kept.
fn ranked(hw: &Hardware) -> Vec<(f64, CatalogModel)> {
    let mut list: Vec<(f64, CatalogModel)> = catalog()
        .into_iter()
        .filter(|m| m.tool_score.is_none_or(|t| t >= 0.75))
        .filter(|m| m.responsive(hw))
        .filter_map(|m| score(hw, &m).map(|s| (s, m)))
        .collect();
    list.sort_by(|a, b| b.0.total_cmp(&a.0));
    // One file per model: the fullest quality that's still fast, else the best scoring.
    const FAST: f64 = 25.0;
    let key = |m: &CatalogModel| {
        if m.repo.is_empty() {
            m.id.clone()
        } else {
            m.repo.clone()
        }
    };
    let mut keep: Vec<(f64, CatalogModel)> = vec![];
    for (s, m) in list {
        match keep.iter_mut().find(|(_, k)| key(k) == key(&m)) {
            None => keep.push((s, m)),
            Some(slot) => {
                let fast = |x: &CatalogModel| estimate(hw, x).is_some_and(|v| v >= FAST);
                if fast(&m) && fast(&slot.1) && m.bytes > slot.1.bytes {
                    slot.1 = m;
                }
            }
        }
    }
    keep
}

/// Never label a slow or oversized fallback as recommended.
pub fn recommend(hw: &Hardware) -> Option<CatalogModel> {
    ranked(hw).into_iter().next().map(|(_, m)| m)
}

/// A previous local measurement can veto an optimistic hardware estimate.
/// Zero means the engine did not supply timing data.
pub fn slow(prompt: f64, generation: f64) -> bool {
    (prompt > 0. && prompt < 40.) || (generation > 0. && generation < MIN_SPEED)
}

pub fn recommended_id(hw: &Hardware, db: &rusqlite::Connection) -> String {
    ranked(hw)
        .into_iter()
        .map(|(_, m)| m.id)
        .find(|id| {
            let prompt = crate::store::get(db, &format!("prefill:{id}"))
                .and_then(|s| s.parse().ok())
                .unwrap_or_default();
            let bench = crate::store::get(db, &format!("bench:{id}"))
                .and_then(|s| serde_json::from_str::<crate::checks::Bench>(&s).ok());
            !slow(prompt, 0.) && !bench.is_some_and(|b| slow(b.prompt_tps, b.gen_tps))
        })
        .unwrap_or_default()
}

/// Up to three models for a new user to pick from, smallest first. The recommended one is
/// always among them.
pub fn choices(hw: &Hardware) -> Vec<CatalogModel> {
    let mut pick: Vec<CatalogModel> = ranked(hw).into_iter().map(|(_, m)| m).take(3).collect();
    pick.sort_by_key(|m| m.bytes);
    pick
}

/// Order installed models: tested ones that fit first (best score first), then the rest.
pub fn rank(hw: &Hardware, installed: &[Installed]) -> Vec<Installed> {
    let budget = hw.model_budget_gb();
    let cat = catalog();
    let mut ranked: Vec<(u8, f64, Installed)> = installed
        .iter()
        .map(|m| {
            let fits = needed_gb(m.bytes) <= budget;
            let score = cat
                .iter()
                .find(|c| c.id == m.name)
                .and_then(|c| c.tool_score);
            let tier = match (fits, score.is_some()) {
                (true, true) => 0,
                (true, false) => 1,
                _ => 2,
            };
            (tier, score.unwrap_or(0.0), m.clone())
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
    ranked.into_iter().map(|(_, _, m)| m).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::Gpu;

    fn hw(ram: f64, vram: Option<f64>) -> Hardware {
        Hardware {
            ram_gb: ram,
            available_gb: None,
            cores: 2,
            physical_cores: 2,
            avx2: false,
            gpu: vram.map(|v| Gpu {
                vendor: "AMD",
                name: None,
                driver: None,
                vram_gb: Some(v),
            }),
            cpu: String::new(),
        }
    }

    #[test]
    fn catalog_entries_are_well_formed() {
        for m in catalog() {
            assert_eq!(m.sha256.len(), 64, "{}", m.id);
            assert!(
                m.url.starts_with("https://") && m.file().ends_with(".gguf"),
                "{}",
                m.id
            );
        }
    }

    #[test]
    fn potato_gets_a_model_that_fits() {
        let m = recommend(&hw(4.0, None)).unwrap();
        assert!(
            needed_gb(m.bytes) <= hw(4.0, None).model_budget_gb(),
            "{m:?}"
        );
    }

    #[test]
    fn no_unsafe_fallback_when_memory_is_tight() {
        assert!(recommend(&hw(1.0, None)).is_none());
        let mut busy = hw(16.0, None);
        busy.available_gb = Some(2.0);
        assert!(choices(&busy).is_empty());
    }

    #[test]
    fn slow_local_timings_override_an_estimate() {
        let hw = machine(16., true, None);
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute("CREATE TABLE kv(k TEXT PRIMARY KEY, v TEXT)", [])
            .unwrap();
        let best = recommend(&hw).unwrap().id;
        assert_eq!(recommended_id(&hw, &db), best);
        crate::store::set(&db, &format!("prefill:{best}"), "12").unwrap();
        assert_ne!(recommended_id(&hw, &db), best);
        crate::store::set(&db, &format!("prefill:{best}"), "90").unwrap();
        assert_eq!(recommended_id(&hw, &db), best);
        crate::store::set(
            &db,
            &format!("bench:{best}"),
            r#"{"passed":5,"total":5,"gen_tps":2.0,"prompt_tps":100.0}"#,
        )
        .unwrap();
        assert_ne!(recommended_id(&hw, &db), best);
        assert!(!slow(0., 0.));
    }

    #[test]
    fn mainstream_cpu_prefers_responsive_models() {
        let cpu = machine(16.0, true, None);
        if cpu.unified() {
            return;
        }
        let pick = recommend(&cpu).unwrap();
        let gpu = machine(16., true, Some(("RTX 4060", Some(8.))));
        assert!(
            choices(&gpu)
                .iter()
                .all(|m| needed_gb(m.total_bytes()) <= gpu.gpu_memory_gb() * 0.85)
        );
        assert!(pick.params <= 2.0, "{}", pick.id);
        assert!(choices(&cpu).iter().all(|m| m.params <= 2.0));
        let four = catalog()
            .into_iter()
            .find(|m| m.id == "qwen3.5-4b")
            .unwrap();
        assert!(estimate(&cpu, &four).unwrap() < MIN_SPEED);
        assert!(
            estimate(&machine(16., true, Some(("RTX 4060", Some(8.)))), &four).unwrap()
                >= MIN_SPEED
        );
    }

    #[test]
    fn more_memory_never_picks_a_worse_model() {
        // Bigger machines get models at least as capable, and never one that failed Twyn's tests.
        let small = recommend(&hw(4.0, None)).unwrap();
        for big in [hw(16.0, None), hw(8.0, Some(24.0))] {
            let pick = recommend(&big).unwrap();
            assert!(pick.params >= small.params, "{}", pick.id);
            assert!(pick.tool_score.is_none_or(|t| t >= 0.75));
        }
    }

    #[test]
    fn untested_or_oversized_models_rank_last() {
        let m = |name: &str, gb: f64| Installed {
            name: name.into(),
            path: PathBuf::new(),
            files: vec![],
            bytes: (gb * GB) as u64,
        };
        let tested = catalog().into_iter().min_by_key(|m| m.bytes).unwrap().id;
        let ranked = rank(
            &hw(4.0, None),
            &[m("huge-70b", 40.0), m("custom-1b", 1.0), m(&tested, 0.6)],
        );
        assert_eq!(ranked[0].name, tested);
        assert_eq!(ranked[2].name, "huge-70b");
    }
}

#[test]
fn onboarding_offers_only_capable_twyns() {
    let hw = crate::hardware::Hardware {
        ram_gb: 3.8,
        cores: 2,
        physical_cores: 2,
        ..Default::default()
    };
    let ids: Vec<String> = choices(&hw).into_iter().map(|m| m.id).collect();
    assert!(!ids.contains(&"qwen3-0.6b".to_string()), "{ids:?}");
    assert!(ids.contains(&recommend(&hw).unwrap().id));
}

#[cfg(test)]
fn machine(ram: f64, avx2: bool, gpu: Option<(&str, Option<f64>)>) -> Hardware {
    Hardware {
        ram_gb: ram,
        available_gb: None,
        cores: 8,
        physical_cores: 8,
        avx2,
        gpu: gpu.map(|(name, vram)| crate::hardware::Gpu {
            vendor: "NVIDIA",
            name: Some(name.into()),
            driver: Some(590.0),
            vram_gb: vram,
        }),
        cpu: String::new(),
    }
}

/// What each kind of computer is offered: `cargo test -- --nocapture offers_by_machine`.
#[test]
fn offers_by_machine() {
    let machines = [
        ("old 4 GB laptop", machine(3.8, false, None)),
        ("8 GB laptop", machine(7.6, true, None)),
        ("16 GB laptop", machine(15.5, true, None)),
        (
            "16 GB + 8 GB GPU",
            machine(15.5, true, Some(("RTX 4060", Some(8.0)))),
        ),
        (
            "62 GB + 16 GB GPU",
            machine(61.0, true, Some(("RTX 5060 Ti", Some(16.0)))),
        ),
        (
            "RTX 5090 + 64 GB",
            machine(62.0, true, Some(("RTX 5090", Some(32.0)))),
        ),
        (
            "DGX Spark",
            machine(119.0, true, Some(("NVIDIA GB10", None))),
        ),
    ];
    for (name, hw) in &machines {
        let best = recommend(hw).unwrap();
        let offered: Vec<String> = choices(hw)
            .iter()
            .map(|m| {
                format!(
                    "{}{} ~{:.0}/s",
                    m.id,
                    if m.id == best.id { "*" } else { "" },
                    estimate(hw, m).unwrap_or(0.0)
                )
            })
            .collect();
        println!("{name:<26} {}", offered.join("  ·  "));
        assert!(!offered.is_empty());
        assert!(choices(hw).iter().any(|m| m.id == best.id));
    }
    // Small machines keep small, tested twyns; big ones get big ones.
    assert!(choices(&machines[0].1).iter().all(|m| m.tier == "tiny"));
    // Nothing offered would crowd out the user's own programs.
    let mid = &machines[4].1;
    assert!(!choices(mid).iter().any(|m| m.id == "gpt-oss-120b"));
    assert!(
        choices(&machines[6].1)
            .iter()
            .all(|m| m.bytes as f64 / GB > 10.0)
    );
}
