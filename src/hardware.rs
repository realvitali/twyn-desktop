//! What this computer can run, and which model fits it best.

pub const GB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, Default)]
pub struct Hardware {
    pub ram_gb: f64,
    /// Reclaimable memory at the scan, before loading the model.
    pub available_gb: Option<f64>,
    pub cores: usize,
    /// Physical cores, for people (`cores` counts threads, for the engine).
    pub physical_cores: usize,
    /// Fast matrix instructions; without them models run roughly half as fast.
    pub avx2: bool,
    pub gpu: Option<Gpu>,
    /// The processor's marketing name, like "AMD Ryzen 7 5800X".
    pub cpu: String,
}

#[derive(Debug, Clone)]
pub struct Gpu {
    pub vendor: &'static str,
    /// The card's name when the driver reports it, like "NVIDIA GeForce RTX 4070".
    pub name: Option<String>,
    /// NVIDIA driver version (like 595.0): decides which CUDA engine can run.
    pub driver: Option<f64>,
    /// None when the card's memory can't be read; such a GPU is not counted on.
    pub vram_gb: Option<f64>,
}

impl Hardware {
    pub fn detect() -> Self {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        sys.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
        let cpu = sys
            .cpus()
            .first()
            .map(|c| c.brand().split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Hardware {
            physical_cores: sysinfo::System::physical_core_count().unwrap_or(cores),
            cpu,
            ram_gb: sys.total_memory() as f64 / GB,
            available_gb: Some(sys.available_memory() as f64 / GB),
            cores,
            avx2: avx2(),
            gpu: gpu(),
        }
    }

    /// Memory a model may use: dedicated VRAM when there is enough, otherwise system RAM
    /// minus room for the OS and the user's own programs.
    pub fn model_budget_gb(&self) -> f64 {
        let ram = (self.ram_gb - (1.0 + self.ram_gb * 0.1)).max(0.0);
        let vram = self
            .gpu
            .as_ref()
            .and_then(|g| g.vram_gb)
            .map_or(0.0, |v| v - 0.5);
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            // Apple Silicon shares memory between CPU and GPU.
            return ram;
        }
        ram.max(vram)
    }

    pub fn summary(&self) -> String {
        let gpu = match &self.gpu {
            Some(Gpu {
                vendor,
                vram_gb: Some(v),
                ..
            }) => format!(" · {vendor} GPU {v:.0} GB"),
            Some(Gpu {
                vendor,
                vram_gb: None,
                ..
            }) => format!(" · {vendor} GPU"),
            None => String::new(),
        };
        format!(
            "{:.0} GB RAM · {} cores{}{gpu}",
            self.ram_gb,
            self.cores,
            if self.avx2 { "" } else { " (older CPU)" }
        )
    }
}

impl Hardware {
    /// Chips where the GPU shares the computer's memory (Apple Silicon, NVIDIA's GB10 in the
    /// DGX Spark): models can use most of RAM at GPU speed.
    pub fn unified(&self) -> bool {
        cfg!(all(target_os = "macos", target_arch = "aarch64"))
            || self
                .gpu
                .as_ref()
                .and_then(|g| g.name.as_deref())
                .is_some_and(|n| n.contains("GB10"))
    }

    /// GPU memory a model can use; on unified chips that's the RAM budget.
    pub fn gpu_memory_gb(&self) -> f64 {
        if self.unified() {
            return self.model_budget_gb();
        }
        self.gpu
            .as_ref()
            .and_then(|g| g.vram_gb)
            .filter(|v| *v >= 2.0)
            .map_or(0.0, |v| v - 0.5)
    }

    /// Conservative effective throughput for quantized CPU decoding. These are
    /// planning assumptions, not measured DRAM bandwidth or prompt ingest rates.
    pub fn cpu_bandwidth(&self) -> f64 {
        match (self.avx2, self.physical_cores.min(self.cores)) {
            (_, 0..=1) => 5.0,
            (false, _) | (_, 2) => 9.0,
            (_, 3..=4) => 12.0,
            _ => 16.0,
        }
    }

    pub fn available_for_model(&self) -> f64 {
        let reserve = (self.ram_gb * 0.1).clamp(0.75, 3.0);
        (self.available_gb.unwrap_or(self.ram_gb) - reserve).max(0.0)
    }

    pub fn gpu_bandwidth(&self) -> f64 {
        if self.unified() {
            return 200.0;
        }
        match self.gpu_memory_gb() + 0.5 {
            v if v >= 30.0 => 1500.0, // 5090-class
            v if v >= 22.0 => 900.0,
            v if v >= 15.0 => 450.0,
            v if v >= 11.0 => 360.0,
            v if v >= 7.0 => 270.0,
            _ => 200.0,
        }
    }

    /// What this computer is, in a few plain sentences anyone can follow.
    pub fn plain(&self) -> Vec<String> {
        let mut out = vec![];
        out.push(match (self.physical_cores.max(1), self.avx2) {
            (c, false) => format!(
                "Your processor has {c} cores and is on the older side, so answers take their time."
            ),
            (c, true) if c <= 4 => {
                format!("Your processor has {c} cores: modest, but up to the job.")
            }
            (c, true) if c <= 8 => format!("Your processor has {c} cores: a solid, modern chip."),
            (c, true) => format!("Your processor has {c} cores: plenty of muscle."),
        });
        let ram = self.ram_gb.round();
        out.push(if ram <= 6.0 {
            format!("You have {ram:.0} GB of memory. That's snug, so your twyn will be a small, light one.")
        } else if ram <= 12.0 {
            format!("You have {ram:.0} GB of memory, enough for a capable small twyn.")
        } else {
            format!("You have {ram:.0} GB of memory. Twyn also checks how much is free and how fast replies may be.")
        });
        out.push(match self.gpu.as_ref().and_then(|g| g.vram_gb.map(|v| (g, v))) {
            Some((g, v)) if v >= 2.0 => format!(
                "Your {} graphics card has {v:.0} GB of its own memory, so your twyn will think on it and answer quickly.",
                g.name.as_deref().unwrap_or(g.vendor)
            ),
            _ if cfg!(target_os = "macos") => {
                if cfg!(target_arch = "x86_64") {
                    "This Mac has an Intel chip. Twyn has no engine build for Intel Macs yet, so it can't run here.".into()
                } else {
                    "Your Mac shares its memory with its graphics chip, which suits AI well.".into()
                }
            }
            _ => "There's no graphics card for AI, so your twyn will think on the processor. Slower, but it works.".into(),
        });
        out
    }

    /// A card that costs more than most computers deserves a reaction.
    pub fn flex(&self) -> bool {
        const BIG: &[&str] = &[
            "5090", "PRO 6000", "RTX 6000", "A6000", "A100", "H100", "H200", "H800", "B100",
            "B200", "B300", "GB10", "GB200", "GH200", "DGX", "L40", "MI300", "MI325", "MI350",
            "W7900",
        ];
        let name = self
            .gpu
            .as_ref()
            .and_then(|g| g.name.clone())
            .unwrap_or_default();
        BIG.iter().any(|b| name.to_uppercase().contains(b))
    }
}

fn avx2() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        true // ARM chips have their own fast vector units
    }
}

/// Best-effort GPU discovery. Only cards with readable memory size are trusted for model sizing.
fn gpu() -> Option<Gpu> {
    let mut best: Option<Gpu> = None;
    let mut consider = |g: Gpu| {
        if best
            .as_ref()
            .is_none_or(|b| g.vram_gb.unwrap_or(0.0) > b.vram_gb.unwrap_or(0.0))
        {
            best = Some(g)
        }
    };
    if let Ok(out) = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.total,name,driver_version",
            "--format=csv,noheader,nounits",
        ])
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut f = line.split(',').map(str::trim);
            let (mb, name, driver) = (
                f.next().unwrap_or(""),
                f.next().unwrap_or(""),
                f.next().unwrap_or(""),
            );
            // The DGX Spark's GB10 shares memory and reports no total: it's still a GPU.
            let vram = mb.parse::<f64>().ok().map(|mb| mb / 1024.0);
            if vram.is_some() || !name.is_empty() {
                consider(Gpu {
                    vendor: "NVIDIA",
                    name: Some(name.to_string()).filter(|n| !n.is_empty()),
                    driver: driver.split('.').next().and_then(|d| d.parse().ok()),
                    vram_gb: vram,
                });
            }
        }
    }
    #[cfg(target_os = "linux")]
    for card in std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
    {
        let dev = card.path().join("device");
        let vendor = std::fs::read_to_string(dev.join("vendor")).unwrap_or_default();
        let vendor = match vendor.trim() {
            "0x1002" => "AMD",
            "0x8086" => "Intel",
            _ => continue, // NVIDIA is read above; virtual cards are ignored
        };
        let vram = std::fs::read_to_string(dev.join("mem_info_vram_total"))
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|b| b / GB)
            .filter(|v| *v >= 1.0); // integrated GPUs report a tiny carve-out
        let name = std::fs::read_to_string(dev.join("product_name"))
            .ok()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        consider(Gpu {
            vendor,
            name,
            driver: None,
            vram_gb: vram,
        });
    }
    best
}

#[test]
fn plain_words_and_flex() {
    let mut hw = Hardware {
        ram_gb: 3.8,
        cores: 2,
        physical_cores: 2,
        avx2: false,
        ..Default::default()
    };
    let words = hw.plain().join(" ");
    assert!(words.contains("older side") && words.contains("4 GB"));
    // Without a card, each platform explains its own graphics (a Mac shares its memory).
    let graphics = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "shares its memory with its graphics chip"
    } else if cfg!(target_os = "macos") {
        "Intel chip"
    } else {
        "no graphics card"
    };
    assert!(words.contains(graphics), "{words}");
    assert!(!hw.flex());
    hw.gpu = Some(Gpu {
        vendor: "NVIDIA",
        name: Some("NVIDIA GeForce RTX 5090".into()),
        driver: Some(595.0),
        vram_gb: Some(32.0),
    });
    assert!(
        hw.flex()
            && hw
                .plain()
                .join(" ")
                .contains("RTX 5090 graphics card has 32 GB")
    );
}
