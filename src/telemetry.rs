//! Local hardware and stream telemetry, only sampled while the panel is open.
use crate::{
    App,
    hardware::GB,
    sensors::{Gpu, context_tokens, gpu},
    ui::fit,
};
use ratatui::{
    prelude::*,
    widgets::{Block, Clear, Paragraph, canvas::Canvas},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
const BG: Color = Color::Rgb(8, 8, 19);
const GRID: Color = Color::Rgb(55, 54, 87);
const ICE: Color = Color::Rgb(153, 173, 255);
const VIOLET: Color = Color::Rgb(189, 157, 255);
const DIM: Color = Color::Rgb(157, 154, 186);
const WHITE: Color = Color::Rgb(238, 235, 255);

#[derive(Default)]
pub struct Samples {
    last: Option<Instant>,
    disk: Option<(u64, u64)>,
    disk_at: Option<Instant>,
    cpu: VecDeque<(Instant, f32)>,
    graphics: VecDeque<(Instant, f32)>,
    gpu: Option<Gpu>,
    pending: Option<tokio::sync::oneshot::Receiver<Option<Gpu>>>,
    next: Option<Instant>,
    model: String,
    params: Option<tokio::sync::oneshot::Receiver<serde_json::Value>>,
    info: serde_json::Value,
}
impl Samples {
    pub fn sample(&mut self, sys: &mut sysinfo::System, engine: Option<&crate::engine::Server>) {
        let model = engine.map_or("", |e| e.model.as_str());
        if model != self.model {
            self.model = model.into();
            self.params = None;
            self.info = serde_json::Value::Null;
            if let Some(e) = engine.filter(|e| e.variant.eq_ignore_ascii_case("tabbyapi")) {
                let (tx, rx) = tokio::sync::oneshot::channel();
                self.params = Some(rx);
                let url = format!("{}/v1/model", e.url);
                let id = e.api_model.clone();
                tokio::spawn(async move {
                    if let Ok(res) = reqwest::Client::new()
                        .get(url)
                        .timeout(Duration::from_secs(3))
                        .send()
                        .await
                        && let Ok(v) = res.json::<serde_json::Value>().await
                        && v["id"] == id
                    {
                        let _ = tx.send(v["parameters"].clone());
                    }
                });
            }
        }
        if let Some(rx) = &mut self.params
            && let Ok(v) = rx.try_recv()
        {
            self.info = v;
            self.params = None;
        }
        if let Some(rx) = &mut self.pending
            && let Ok(g) = rx.try_recv()
        {
            if let Some(card) = &g {
                self.graphics.push_back((Instant::now(), card.load));
                if self.graphics.len() > 64 {
                    self.graphics.pop_front();
                }
            } else {
                self.graphics.clear();
            }
            self.next =
                Some(Instant::now() + Duration::from_millis(if g.is_some() { 650 } else { 30000 }));
            self.gpu = g;
            self.pending = None;
        }
        if self.pending.is_none() && self.next.is_none_or(|t| Instant::now() >= t) {
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.pending = Some(rx);
            tokio::spawn(async move {
                let _ = tx.send(gpu().await);
            });
        }
        if self
            .last
            .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        if self
            .disk_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            let path = crate::engine::data_dir();
            self.disk = fs2::free_space(&path)
                .ok()
                .zip(fs2::total_space(&path).ok())
                .filter(|(free, total)| free <= total && *total > 0);
            self.disk_at = Some(Instant::now());
        }
        sys.refresh_memory();
        sys.refresh_cpu_usage();
        let now = Instant::now();
        if self.last.replace(now).is_some() && !sys.cpus().is_empty() {
            self.cpu.push_back((now, sys.global_cpu_usage()));
            if self.cpu.len() > 64 {
                self.cpu.pop_front();
            }
        }
    }
}

fn row(f: &mut Frame, r: Rect, y: u16, text: impl Into<String>, color: Color) {
    if y < r.height {
        f.render_widget(
            Paragraph::new(text.into()).centered().fg(color),
            Rect::new(r.x, r.y + y, r.width, 1),
        );
    }
}

fn track(
    f: &mut Frame,
    r: Rect,
    y: u16,
    label: &str,
    value: Option<f32>,
    detail: String,
    color: Color,
) {
    let pct = value.map_or("—".into(), |v| {
        if v > 0. && v < 1. {
            "<1%".into()
        } else {
            format!("{v:.0}%")
        }
    });
    let detail = fit(&detail, r.width as usize - 10);
    let line = Line::from(vec![
        format!("{label:<5}").fg(color),
        format!("{pct:>4}").fg(WHITE).bold(),
        format!("{detail:>width$}", width = r.width as usize - 9).fg(DIM),
    ]);
    f.render_widget(line, Rect::new(r.x, r.y + y, r.width, 1));
    let tip = value.map(|v| (v.clamp(0., 100.) * (r.width - 1) as f32 / 100.).round() as u16);
    for i in 0..r.width {
        let c = &mut f.buffer_mut()[(r.x + i, r.y + y + 1)];
        let active = tip.is_some_and(|t| i < t);
        let point = tip == Some(i);
        c.set_char(if point {
            '✧'
        } else if active {
            '⠒'
        } else {
            '·'
        })
        .set_fg(if point {
            WHITE
        } else if active {
            color
        } else {
            GRID
        });
    }
    // Terminal cells are roughly twice as tall as they are wide.
    if let Some(t) = tip {
        let cy = y + 1;
        for j in cy.saturating_sub(2)..=(cy + 2).min(r.height - 1) {
            for i in t.saturating_sub(7)..=(t + 7).min(r.width - 1) {
                let dx = i.abs_diff(t) as f32;
                let dy = j.abs_diff(cy) as f32 * 2.0;
                let d2 = dx * dx + dy * dy;
                let light = 0.11 * (-d2 / 9.).exp() + 0.10 * (-d2 / 1.5).exp();
                let cell = &mut f.buffer_mut()[(r.x + i, r.y + j)];
                cell.set_bg(crate::ui::mix(cell.bg, color, light));
            }
        }
    }
}

fn trace(f: &mut Frame, r: Rect, y: u16, chart_h: u16, hist: &VecDeque<(Instant, f32)>) -> f32 {
    let count = hist.len().min(r.width as usize);
    let points: Vec<_> = hist
        .iter()
        .skip(hist.len() - count)
        .enumerate()
        .map(|(i, (_, v))| (i as f64, *v as f64))
        .collect();
    let span = hist
        .get(hist.len() - count)
        .zip(hist.back())
        .map_or(0., |(a, b)| (b.0 - a.0).as_secs_f32());
    if count > 0 {
        f.render_widget(
            Canvas::default()
                .background_color(BG)
                .marker(ratatui::symbols::Marker::Braille)
                .x_bounds([0., (r.width - 1) as f64])
                .y_bounds([0., 100.])
                .paint(|ctx| {
                    let offset = (r.width as usize - count) as f64;
                    for pair in points.windows(2) {
                        let (x, y) = pair[0];
                        ctx.draw(&ratatui::widgets::canvas::Line {
                            x1: x + offset,
                            y1: y,
                            x2: x + offset + 1.,
                            y2: pair[1].1,
                            color: crate::ui::mix(GRID, ICE, (x as f32 + 1.) / count as f32),
                        });
                    }
                    ctx.draw(&ratatui::widgets::canvas::Points {
                        coords: &[((r.width - 1) as f64, points[count - 1].1)],
                        color: WHITE,
                    });
                }),
            Rect::new(r.x, r.y + y + 1, r.width, chart_h),
        );
    }
    span
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let d = &app.debug;
    let sys = &app.sys;
    let samples = &d.telemetry;
    let gpu = samples.gpu.as_ref();
    let hist = if gpu.is_some() {
        &samples.graphics
    } else {
        &samples.cpu
    };
    f.render_widget(Clear, area);
    f.render_widget(Block::default().bg(BG), area);
    let r = area.inner(Margin {
        horizontal: 2,
        vertical: 0,
    });
    for y in 0..area.height {
        for x in 0..area.width {
            let u = x as f32 / area.width as f32;
            let v = (y as f32 - 5.) / 6.;
            let glow = (-((u - 0.25).abs().min((u - 0.75).abs()) * 4.).powi(2) - v * v).exp();
            let hue = crate::ui::mix(ICE, VIOLET, u);
            let c = &mut f.buffer_mut()[(area.x + x, area.y + y)];
            c.set_bg(crate::ui::mix(
                BG,
                hue,
                0.075 * glow + if x == 0 { 0.08 } else { 0. },
            ));
            if (x as u32 * 71 + y as u32 * 31) % 137 == 1 {
                c.set_char('·').set_fg(GRID);
            }
        }
    }
    let state = if app.setup.is_some() {
        "LOADING"
    } else if app.run.is_some() {
        "ACTIVE"
    } else if app.engine.is_some() {
        "IDLE"
    } else {
        "OFFLINE"
    };
    let head = format!(
        "✦  D E B U G{:>width$}",
        state,
        width = r.width.saturating_sub(12) as usize
    );
    f.render_widget(
        Paragraph::new(head).fg(VIOLET),
        Rect::new(r.x, r.y, r.width, 1),
    );
    let total = sys.total_memory() as f64 / GB;
    let used = total - sys.available_memory() as f64 / GB;
    let cpu = samples.cpu.back().map(|(_, v)| *v);
    let ram = (total > 0.).then(|| (used / total * 100.) as f32);
    let bottom = r.height - 1;
    let roomy = r.height >= 27;
    let gap = if roomy { 3 } else { 2 };
    let mut y = 2;
    let chart_h = bottom.saturating_sub(y + 4 * gap + 9).min(6);
    if let Some(g) = gpu {
        let width = r.width as usize - 9;
        let name = fit(&g.name, width - 1);
        f.render_widget(
            Line::from(vec![
                "GPU  ".fg(ICE),
                format!("{:>3.0}%", g.load).bold().fg(WHITE),
                format!("{name:>width$}").fg(WHITE),
            ]),
            Rect::new(r.x, r.y + y, r.width, 1),
        );
        if chart_h > 0 {
            let span = trace(f, r, y, chart_h, hist);
            y += chart_h + 1;
            row(
                f,
                r,
                y,
                format!("{span:.0}s  ·  {}  ·  {}", g.temp, g.power),
                DIM,
            );
        } else {
            row(f, r, y + 1, format!("{}  ·  {}", g.temp, g.power), DIM);
            y += 1;
        }
        y += if roomy { 2 } else { 1 };
        track(
            f,
            r,
            y,
            "VRAM",
            Some(100. * g.used / g.total),
            format!("{:.1} / {:.1} GiB", g.used / 1024., g.total / 1024.),
            VIOLET,
        );
        if roomy && let Some(free) = g.free {
            row(f, r, y + 2, format!("{:.2} GiB free", free / 1024.), DIM);
        }
        y += gap;
    } else if let Some(name) = app.hw.gpu.as_ref().and_then(|g| g.name.as_ref()) {
        row(f, r, y, fit(name, r.width as usize), DIM);
        y += gap;
    }
    let brand = app
        .hw
        .cpu
        .split_whitespace()
        .take_while(|w| !w.ends_with("-Core") && *w != "@" && *w != "CPU")
        .collect::<Vec<_>>()
        .join(" ")
        .replace("(R)", "")
        .replace("(TM)", "");
    if gpu.is_none() && chart_h > 0 {
        let span = trace(f, r, y, chart_h, hist);
        row(
            f,
            r,
            y,
            format!("CPU  ·  {span:.0}s  ·  {} threads", sys.cpus().len()),
            DIM,
        );
        y += chart_h + 2;
    }
    track(f, r, y, "CPU", cpu, brand, ICE);
    y += gap;
    track(
        f,
        r,
        y,
        "RAM",
        ram,
        format!("{used:.1} / {total:.1} GiB"),
        VIOLET,
    );
    y += gap;
    if let Some((free, size)) = samples.disk {
        let used = size - free;
        track(
            f,
            r,
            y,
            "DISK",
            Some(100. * used as f32 / size as f32),
            format!("{:.0} / {:.0} GiB", used as f64 / GB, size as f64 / GB),
            ICE,
        );
        y += gap;
    }
    let model = app
        .model
        .split_once(':')
        .map_or(app.model.as_str(), |(_, id)| id);
    row(f, r, y, fit(model, r.width as usize), WHITE);
    let info = &samples.info;
    let mut capacity = info["max_seq_len"].as_u64().filter(|v| *v > 0);
    if let Some(e) = &app.engine {
        let mut backend = e.variant.clone();
        if e.api_model.is_empty() {
            capacity = Some(e.context as u64);
        }
        if let Some(mode) = info["cache_mode"].as_str() {
            backend += &format!("  ·  KV {mode}");
        }
        row(f, r, y + 1, fit(&backend, r.width as usize), VIOLET);
    }
    y += if roomy { 3 } else { 2 };
    let stats = d.last.as_ref();
    let tokens = stats.and_then(context_tokens);
    let fmt = |n: Option<u64>| n.map_or("—".into(), |x| x.to_string());
    track(
        f,
        r,
        y,
        "CTX",
        tokens
            .zip(capacity)
            .map(|(n, max)| 100. * n as f32 / max as f32),
        format!("{} / {} tok", fmt(tokens), fmt(capacity)),
        VIOLET,
    );
    if y + 2 < bottom {
        let mut fields = Vec::new();
        if let Some(t) = stats {
            if let Some(rate) = t["predicted_per_second"].as_f64() {
                fields.push(format!("{rate:.1} tok/s"));
            }
            if let Some(n) = t["cache_n"].as_u64() {
                fields.push(format!("{n} cached"));
            }
        }
        row(f, r, y + 2, fields.join("  ·  "), ICE);
    }
    row(f, r, bottom, "PgDn details   Ctrl+D close", DIM);
}
