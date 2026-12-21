//! Live readings for the debug screens: the graphics card, and how much of the model's
//! context the last request used.
use std::time::Duration;

/// The graphics card right now (NVIDIA cards, through nvidia-smi).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Gpu {
    pub name: String,
    /// Busy share, in percent.
    pub load: f32,
    /// Memory in MB.
    pub used: f32,
    pub total: f32,
    pub free: Option<f32>,
    pub temp: String,
    pub power: String,
}
pub async fn gpu() -> Option<Gpu> {
    let mut cmd = tokio::process::Command::new("nvidia-smi");
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let output=tokio::time::timeout(Duration::from_secs(2),cmd.kill_on_drop(true).args(["--query-gpu=name,utilization.gpu,memory.used,memory.total,memory.free,temperature.gpu,power.draw","--format=csv,noheader,nounits"]).output()).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let g: Vec<_> = text.lines().next()?.split(',').map(str::trim).collect();
    let [name, load, used, total, free, temp, power] = g.as_slice() else {
        return None;
    };
    let unit = |v: &str, u: &str| {
        v.parse::<f32>()
            .map_or("—".into(), |x| format!("{x:.0}{u}"))
    };
    let total = total.parse::<f32>().ok()?;
    if total <= 0. {
        return None;
    }
    Some(Gpu {
        name: name.replace("NVIDIA GeForce ", ""),
        load: load.parse().ok()?,
        used: used.parse().ok()?,
        total,
        free: free.parse().ok(),
        temp: unit(temp, "°C"),
        power: unit(power, "W"),
    })
}

/// Tokens of context the last request used, from the engine's numbers.
/// Tabby usage includes cached prompt tokens; llama timings split them out.
pub fn context_tokens(t: &serde_json::Value) -> Option<u64> {
    let input = t["input"]
        .as_u64()
        .or_else(|| t["prompt_n"].as_u64()?.checked_add(t["cache_n"].as_u64()?))?;
    input.checked_add(t["predicted_n"].as_u64()?)
}

#[test]
fn context_includes_cache_once() {
    use serde_json::json;
    assert_eq!(
        context_tokens(&json!({"input":120,"cache_n":80,"predicted_n":12})),
        Some(132)
    );
    assert_eq!(
        context_tokens(&json!({"prompt_n":40,"cache_n":80,"predicted_n":12})),
        Some(132)
    );
    assert_eq!(context_tokens(&json!({"predicted_n":12})), None);
}
