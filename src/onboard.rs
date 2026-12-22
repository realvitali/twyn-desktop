//! First run: scan the machine, a dramatic welcome, the machine in plain words, then choose
//! and name your twyn while it downloads. Drawn in twyn.chat's look whatever the app theme:
//! black, cool silver, soft white bloom, and each twyn's own color.
use crate::{hardware::Hardware, intro, models::CatalogModel};
use ratatui::{
    prelude::*,
    symbols::Marker,
    widgets::{
        Paragraph, Wrap,
        canvas::{Canvas, Circle, Line as Seg},
    },
};
use std::time::Instant;

const BG: Color = Color::Rgb(0, 0, 0);
const WHITE: Color = Color::Rgb(0xf2, 0xf5, 0xf8);
const SILVER: Color = Color::Rgb(0xcf, 0xd6, 0xdd);
const DIM: Color = Color::Rgb(0x7d, 0x87, 0x91);
const FAINT: Color = Color::Rgb(0x2c, 0x31, 0x37);
const PINK: Color = Color::Rgb(0xff, 0x8f, 0xd6);
const RED: Color = Color::Rgb(0xff, 0x65, 0x44);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    Scan,
    Welcome,
    Machine,
    Choose,
    Name,
}

pub struct Onboard {
    pub stage: Stage,
    since: Instant,
    choices: Vec<CatalogModel>,
    recommended: String,
    pick: usize,
    pub name: String,
    /// The user gave a name and is waiting for their twyn to finish loading.
    pub named: bool,
}

/// What a key press asks the app to do.
pub enum Action {
    None,
    /// Download and start this model.
    Start(Box<CatalogModel>),
    /// Choose from the full model list instead.
    Manual,
    /// The user named their twyn.
    Named,
    /// Stop downloading or loading the chosen twyn (a download resumes later).
    Cancel,
    /// Try setting up the chosen model again after a failure.
    Retry,
}

/// What the app knows that the onboarding shows.
pub struct View<'a> {
    pub hw: &'a Hardware,
    /// Setup stage and percent while the model downloads and loads.
    pub progress: Option<(&'a str, Option<u64>)>,
    pub ready: bool,
    pub error: &'a str,
}

// Timeline (seconds) of the scripted stages.
const SCAN_STEP: f32 = 0.75;
const SCAN_HOLD: f32 = 1.8;
const WELCOME_LEN: f32 = 6.2;
const MACHINE_STEP: f32 = 1.1;

impl Onboard {
    pub fn new(hw: &Hardware) -> Self {
        let (choices, recommended) = intro::choices(hw);
        let pick = choices
            .iter()
            .position(|m| m.id == recommended)
            .unwrap_or(0);
        Onboard {
            stage: Stage::Scan,
            since: Instant::now(),
            choices,
            recommended,
            pick,
            name: String::new(),
            named: false,
        }
    }

    fn t(&self) -> f32 {
        self.since.elapsed().as_secs_f32()
    }

    fn go(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
    }

    /// A model picked from the full list instead of the three: name it next.
    pub fn pick(&mut self, m: CatalogModel) {
        self.pick = match self.choices.iter().position(|c| c.id == m.id) {
            Some(i) => i,
            None => {
                self.choices.push(m);
                self.choices.len() - 1
            }
        };
        self.named = false;
        self.go(Stage::Name);
    }

    pub fn chosen(&self) -> Option<&CatalogModel> {
        self.choices.get(self.pick)
    }

    /// Scripted stages move on by themselves.
    pub fn tick(&mut self, hw: &Hardware) {
        let t = self.t();
        match self.stage {
            Stage::Scan if t > intro::scan(hw).len() as f32 * SCAN_STEP + SCAN_HOLD => {
                self.go(Stage::Welcome)
            }
            Stage::Welcome if t > WELCOME_LEN => self.go(Stage::Machine),
            _ => {}
        }
    }

    pub fn key(&mut self, key: crossterm::event::KeyCode, hw: &Hardware) -> Action {
        use crossterm::event::KeyCode as K;
        match self.stage {
            // Any key skips ahead, for people who have seen it before.
            Stage::Scan => self.go(Stage::Welcome),
            Stage::Welcome => self.go(Stage::Machine),
            Stage::Machine => {
                let all_shown = self.t() > hw.plain().len() as f32 * MACHINE_STEP + 0.3;
                if all_shown {
                    self.go(Stage::Choose);
                } else {
                    // Show every line at once.
                    self.since -= std::time::Duration::from_secs(30);
                }
            }
            Stage::Choose if self.choices.is_empty() => {
                if matches!(key, K::Enter | K::Char('m' | 'M')) {
                    return Action::Manual;
                }
            }
            Stage::Choose => match key {
                K::Left | K::Up | K::BackTab => {
                    self.pick = (self.pick + self.choices.len() - 1) % self.choices.len().max(1)
                }
                K::Right | K::Down | K::Tab => {
                    self.pick = (self.pick + 1) % self.choices.len().max(1)
                }
                K::Char('m' | 'M') => return Action::Manual,
                K::Enter => {
                    if let Some(m) = self.chosen().cloned() {
                        self.go(Stage::Name);
                        return Action::Start(Box::new(m));
                    }
                }
                _ => {}
            },
            Stage::Name => match key {
                K::Char(c) if !c.is_control() && self.name.chars().count() < 24 && !self.named => {
                    self.name.push(c)
                }
                K::Backspace if !self.named => {
                    self.name.pop();
                }
                K::Enter if self.named || self.name.trim().is_empty() => return Action::Retry,
                K::Enter => {
                    self.named = true;
                    return Action::Named;
                }
                K::Esc => {
                    self.named = false;
                    self.go(Stage::Choose);
                    return Action::Cancel;
                }
                _ => {}
            },
        }
        Action::None
    }

    pub fn draw(&self, f: &mut Frame, view: &View) {
        let area = f.area();
        f.buffer_mut()
            .set_style(area, Style::new().bg(BG).fg(SILVER));
        match self.stage {
            Stage::Scan => self.scan(f, area, view.hw),
            Stage::Welcome => self.welcome(f, area),
            Stage::Machine => self.machine(f, area, view.hw),
            Stage::Choose => self.choose(f, area, view.hw),
            Stage::Name => self.naming(f, area, view),
        }
        // The welcome stays pure black for drama; the sky comes out after it.
        if !matches!(self.stage, Stage::Scan | Stage::Welcome) {
            crate::ui::stars(f, area, BG);
        }
    }

    // ── 1. Scanning the hardware ─────────────────────────────────────────────

    fn scan(&self, f: &mut Frame, area: Rect, hw: &Hardware) {
        let t = self.t();
        let items = intro::scan(hw);
        let width = area.width.min(78);
        let height = (items.len() as u16 + 6).max(12).min(area.height);
        let r = centered(area, width, height);
        // A spinning wireframe being scanned, left.
        let shape = Rect {
            width: 22.min(r.width),
            height: 10.min(r.height),
            ..r
        };
        let shape = Rect {
            y: r.y + (r.height.saturating_sub(shape.height)) / 2,
            ..shape
        };
        polyhedron(f, shape, "icosahedron", t * 1.6, SILVER, 1.0, None);
        // The scan line sweeping over it.
        let sweep = ((t * 1.4).sin() * 0.5 + 0.5) * shape.height.saturating_sub(1) as f32;
        let y = shape.y + sweep as u16;
        for x in shape.x..shape.right() {
            if let Some(c) = f.buffer_mut().cell_mut((x, y)) {
                if c.symbol() == " " {
                    c.set_char('─');
                }
                c.set_fg(mix(SILVER, WHITE, 0.6));
            }
        }
        let text = Rect {
            x: shape.right() + 4,
            width: r.width.saturating_sub(shape.width + 4),
            ..r
        };
        let spin = ["◐", "◓", "◑", "◒"][((t * 6.0) as usize) % 4];
        let done = t > items.len() as f32 * SCAN_STEP + 0.3;
        let mut lines = vec![
            Line::from(vec![
                if done {
                    "✓ ".fg(WHITE)
                } else {
                    format!("{spin} ").fg(SILVER)
                },
                if done {
                    "scan complete".fg(WHITE).bold()
                } else {
                    "scanning your computer".fg(SILVER).bold()
                },
            ]),
            Line::default(),
        ];
        for (i, intro::ScanItem { label, value, flex }) in items.iter().enumerate() {
            let at = 0.4 + i as f32 * SCAN_STEP;
            if t < at {
                break;
            }
            // Values type themselves out.
            let typed = ((t - at) / 0.35 * value.chars().count() as f32) as usize;
            let shown: String = value.chars().take(typed).collect();
            let glow = (1.0 - (t - at) / 0.8).clamp(0.0, 1.0);
            let mut spans = vec![
                format!("{label:<12}").fg(DIM),
                shown.fg(mix(SILVER, WHITE, glow)).bold(),
            ];
            // A card worth more than most computers gets a small reaction, briefly.
            let since = t - at - 0.5;
            if *flex && (0.0..1.6).contains(&since) {
                let a = (since / 0.2).min(1.0).min((1.6 - since) / 0.3);
                spans.push("  dayum".fg(mix(BG, PINK, a)).italic());
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), text);
    }

    // ── 2. Welcome ───────────────────────────────────────────────────────────

    fn welcome(&self, f: &mut Frame, area: Rect) {
        let t = self.t();
        // Black, then "welcome to", then the logo blooms, holds, and everything fades out.
        let out = ((WELCOME_LEN - 0.4 - t) / 1.0).clamp(0.0, 1.0);
        let small = ((t - 0.7) / 1.0).clamp(0.0, 1.0) * out;
        let big = ((t - 1.6) / 1.4).clamp(0.0, 1.0) * out;
        let logo_h = LOGO_ROWS as u16 / 2;
        let logo_w = logo_width() as u16;
        let top = area.y + area.height.saturating_sub(logo_h + 3) / 2;
        f.render_widget(
            Paragraph::new("welcome to".fg(mix(BG, DIM, small))).centered(),
            Rect {
                y: top,
                height: 1,
                ..area
            },
        );
        let logo = Rect {
            x: area.x + area.width.saturating_sub(logo_w) / 2,
            y: top + 2,
            width: logo_w.min(area.width),
            height: logo_h,
        };
        logo_draw(f, logo, big, t);
    }

    // ── 3. The machine, in plain words ───────────────────────────────────────

    fn machine(&self, f: &mut Frame, area: Rect, hw: &Hardware) {
        let t = self.t();
        let plain = hw.plain();
        let width = area.width.min(70);
        let r = centered(area, width, (plain.len() as u16) * 3 + 6);
        let mut lines = vec![
            Line::from("here's your computer".fg(mix(BG, DIM, (t / 0.6).min(1.0)))).centered(),
            Line::default(),
        ];
        for (i, s) in plain.iter().enumerate() {
            let a = ((t - 0.4 - i as f32 * MACHINE_STEP) / 0.7).clamp(0.0, 1.0);
            lines.push(Line::from(s.clone().fg(mix(BG, SILVER, a))).centered());
            lines.push(Line::default());
        }
        let end = 0.4 + plain.len() as f32 * MACHINE_STEP;
        if t > end {
            let n = self.choices.len();
            let a = ((t - end) / 0.6).min(1.0);
            let pulse = 0.75 + 0.25 * ((t - end) * 3.0).sin();
            if let Some(tier) = intro::tier_line(hw) {
                lines.push(Line::from(tier.fg(mix(BG, SILVER, a))).centered());
            }
            lines.push(
                Line::from(
                    if n == 0 {
                        "No model met the speed and memory checks."
                    } else {
                        "Here are your model options."
                    }
                    .fg(mix(BG, WHITE, a)),
                )
                .centered(),
            );
            lines.push(Line::default());
            lines.push(Line::from("enter ›".fg(mix(BG, DIM, a * pulse))).centered());
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), r);
    }

    // ── 4. Choose your twyn ──────────────────────────────────────────────────

    fn choose(&self, f: &mut Frame, area: Rect, hw: &Hardware) {
        let t = self.t();
        let width = area.width.min(104);
        let r = centered(area, width, area.height.min(36));
        let [head, below, stage, names, _, info] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(12.min(r.height.saturating_sub(14).max(6))),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Min(8),
        ])
        .areas(r);
        f.render_widget(
            Paragraph::new("choose your twyn".fg(WHITE).bold()).centered(),
            head,
        );
        f.render_widget(
            Paragraph::new(Line::from(vec![
                "m ".fg(DIM),
                "select manually (not recommended)".fg(FAINT.lighten()),
            ]))
            .right_aligned(),
            // Beside the title only where there's room for both.
            if r.width < 88 { below } else { head },
        );
        if self.choices.is_empty() {
            f.render_widget(Paragraph::new("No model met the speed and memory checks.\nClose other apps and restart Twyn, or press Enter to browse all models. Replies may be slow.").centered().wrap(Wrap { trim:true }), stage);
            return;
        }
        let n = self.choices.len() as u16;
        let col_w = stage.width / n;
        for (i, m) in self.choices.iter().enumerate() {
            let selected = i == self.pick;
            let color = hex(&m.color).unwrap_or(SILVER);
            let col = Rect {
                x: stage.x + i as u16 * col_w,
                width: col_w,
                ..stage
            };
            let speed = if selected { 1.1 } else { 0.35 };
            let shade = if selected { color } else { DIM };
            let orb = selected.then_some((color, t));
            polyhedron(
                f,
                col,
                &m.shape,
                t * speed + i as f32 * 1.7,
                shade,
                if selected { 1.0 } else { 0.55 },
                orb,
            );
            let name_col = Rect {
                y: names.y,
                height: names.height,
                ..col
            };
            let mut lines = vec![
                Line::from(if selected {
                    m.title.clone().fg(color).bold()
                } else {
                    m.title.clone().fg(DIM)
                })
                .centered(),
            ];
            lines.push(
                Line::from(
                    m.label
                        .clone()
                        .fg(if selected { SILVER } else { FAINT.lighten() }),
                )
                .centered(),
            );
            if m.id == self.recommended {
                lines.push(
                    Line::from(
                        "recommended"
                            .fg(if selected { WHITE } else { DIM })
                            .italic(),
                    )
                    .centered(),
                );
            }
            f.render_widget(Paragraph::new(lines), name_col);
        }
        if let Some(m) = self.chosen() {
            self.details(f, info, m, hw);
        }
        let hint = "← →  look around   ·   enter  choose";
        f.render_widget(
            Paragraph::new(hint.fg(DIM)).centered(),
            Rect {
                y: area.bottom().saturating_sub(1),
                height: 1,
                ..area
            },
        );
    }

    /// The selected twyn's description and its skills, the way a game describes a race.
    fn details(&self, f: &mut Frame, area: Rect, m: &CatalogModel, hw: &Hardware) {
        let color = hex(&m.color).unwrap_or(SILVER);
        let width = area.width.min(74);
        let r = Rect {
            x: area.x + (area.width - width) / 2,
            width,
            ..area
        };
        let served = intro::served_facts(m);
        if !served.is_empty() {
            let mut lines = vec![Line::from(m.blurb.clone().fg(SILVER)), Line::default()];
            for (label, what) in served {
                lines.push(Line::from(vec![
                    format!("{label:<11}").fg(WHITE),
                    what.fg(DIM),
                ]));
            }
            lines.push(Line::default());
            lines.push(Line::from(m.sources.clone().fg(FAINT.lighten()).italic()));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), r);
            return;
        }
        let skills = intro::skills(hw, m);
        let mut lines = vec![Line::from(m.blurb.clone().fg(SILVER)), Line::default()];
        let bar_w = 20usize;
        for intro::Skill { name, value, what } in skills {
            let fill = (value * bar_w as f64).round() as usize;
            lines.push(Line::from(vec![
                format!("{name:<11}").fg(WHITE),
                "━".repeat(fill).fg(color),
                "─".repeat(bar_w - fill.min(bar_w)).fg(FAINT),
                format!("  {what}").fg(DIM),
            ]));
        }
        lines.push(Line::default());
        lines.push(Line::from(m.sources.clone().fg(FAINT.lighten()).italic()));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), r);
    }

    // ── 5. Name it while it downloads ────────────────────────────────────────

    fn naming(&self, f: &mut Frame, area: Rect, view: &View) {
        let t = self.t();
        let Some(m) = self.chosen() else { return };
        let color = hex(&m.color).unwrap_or(SILVER);
        let width = area.width.min(64);
        let r = centered(area, width, area.height.min(24));
        let [shape, _, ask, field, _, progress] = Layout::vertical([
            Constraint::Length(11.min(r.height.saturating_sub(10).max(5))),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .areas(r);
        polyhedron(f, shape, &m.shape, t * 1.1, color, 1.0, Some((color, t)));
        let question = if self.named {
            format!("{} is waking up…", self.name.trim())
        } else {
            "What will you call your twyn?".into()
        };
        f.render_widget(Paragraph::new(question.fg(WHITE).bold()).centered(), ask);
        // The name field: a glassy box with a lit top edge and a blinking cursor.
        let field = Rect {
            x: field.x + 8,
            width: field.width.saturating_sub(16),
            ..field
        };
        let cursor = if !self.named && ((t * 2.0) as u32).is_multiple_of(2) {
            "▍"
        } else {
            " "
        };
        let edge = mix(FAINT, color, 0.5 + 0.3 * (t * 2.0).sin());
        let block = ratatui::widgets::Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(edge))
            .style(Style::new().bg(Color::Rgb(0x0b, 0x0d, 0x10)));
        f.render_widget(
            Paragraph::new(Line::from(vec![
                self.name.clone().fg(WHITE).bold(),
                cursor.fg(color),
            ]))
            .centered()
            .block(block),
            field,
        );
        let mut lines = vec![];
        if !view.error.is_empty() {
            lines.push(Line::from(view.error.to_string().fg(RED)).centered());
            lines.push(Line::from("enter  try again".fg(DIM)).centered());
        } else if view.ready {
            lines.push(
                Line::from(vec![
                    "✓ ".fg(color),
                    format!("{} is ready", m.title).fg(SILVER),
                ])
                .centered(),
            );
            if !self.named {
                lines.push(Line::from("type a name, then enter".fg(DIM)).centered());
            }
        } else {
            let (stage, pct) = view.progress.unwrap_or(("Getting ready", None));
            let bar_w = 30usize;
            let fill = pct.map_or(((t * 8.0) as usize) % bar_w, |p| p as usize * bar_w / 100);
            lines.push(Line::from(stage.to_string().fg(DIM)).centered());
            lines.push(
                Line::from(vec![
                    "━".repeat(fill).fg(color),
                    "─".repeat(bar_w - fill.min(bar_w)).fg(FAINT),
                    pct.map(|p| format!("  {p}%")).unwrap_or_default().fg(DIM),
                ])
                .centered(),
            );
            if !self.named {
                lines.push(
                    Line::from(
                        "name it while you wait · esc cancels and goes back".fg(FAINT.lighten()),
                    )
                    .centered(),
                );
            }
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), progress);
    }
}

#[test]
fn the_choose_title_is_clear_at_80_columns() {
    let hw = Hardware::detect();
    let mut onboard = Onboard::new(&hw);
    onboard.go(Stage::Choose);
    let mut screen = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    let view = View {
        hw: &hw,
        progress: None,
        ready: false,
        error: "",
    };
    screen.draw(|f| onboard.draw(f, &view)).unwrap();
    let shown = screen.backend().to_string();
    assert!(shown.contains("choose your twyn"), "{shown}");
    assert!(shown.contains("m select manually"), "{shown}");
}

#[test]
fn a_long_setup_error_is_shown_whole() {
    let hw = Hardware::default();
    let mut onboard = Onboard::new(&hw);
    onboard.pick(twyn::models::catalog().remove(0));
    let mut screen = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    let view = View {
        hw: &hw,
        progress: None,
        ready: false,
        error: "Free up 40816 MB on the drive containing /home/someone/.local/share/twyn/models \
                before downloading · Ctrl+R to retry",
    };
    screen.draw(|f| onboard.draw(f, &view)).unwrap();
    let shown = screen.backend().to_string();
    assert!(shown.contains("Ctrl+R to retry"), "{shown}");
    assert!(shown.contains("enter  try again"), "{shown}");
}

// ── The logo: "twyn" in a geometric half-block font with a soft bloom ────────

const LOGO_ROWS: usize = 10;
const LOGO: [&[&str; LOGO_ROWS]; 4] = [
    &[
        "..##..", "..##..", "######", "..##..", "..##..", "..##..", "..##..", "...###", "......",
        "......",
    ],
    &[
        "...........",
        "...........",
        "##.......##",
        "##.......##",
        "##...#...##",
        "##..###..##",
        ".##.#.#.##.",
        "..##...##..",
        "...........",
        "...........",
    ],
    &[
        ".......", ".......", "##...##", "##...##", "##...##", "##...##", ".######", ".....##",
        ".....##", "######.",
    ],
    &[
        ".......", ".......", "######.", "##...##", "##...##", "##...##", "##...##", "##...##",
        ".......", ".......",
    ],
];
const LOGO_GAP: usize = 2;

#[test]
fn logo_is_drawable_everywhere() {
    for y in 0..LOGO_ROWS {
        for x in 0..logo_width() + 4 {
            logo_pixel(x, y);
        }
    }
}

fn logo_width() -> usize {
    LOGO.iter().map(|g| g[0].len()).sum::<usize>() + LOGO_GAP * (LOGO.len() - 1)
}

fn logo_pixel(x: usize, y: usize) -> bool {
    let mut left = 0;
    for g in LOGO {
        let w = g[0].len();
        if x < left + w {
            return g[y].as_bytes()[x - left] == b'#';
        }
        left += w + LOGO_GAP;
        if x < left {
            return false; // the gap between letters
        }
    }
    false
}

/// Draw the logo at brightness `a` (0..1): silver to white top to bottom, a light sweep
/// across, and a faint halo around the letters.
fn logo_draw(f: &mut Frame, r: Rect, a: f32, t: f32) {
    if a <= 0.0 {
        return;
    }
    let w = logo_width();
    let buf = f.buffer_mut();
    // Halo: cells near the letters get a dim background, fading with distance.
    for cy in 0..(LOGO_ROWS / 2 + 2) as i32 {
        for cx in -3..(w as i32 + 3) {
            let (x, y) = (r.x as i32 + cx, r.y as i32 + cy - 1);
            if x < 0 || y < 0 {
                continue;
            }
            let mut near = 99.0f32;
            for py in 0..LOGO_ROWS as i32 {
                for px in 0..w as i32 {
                    if logo_pixel(px as usize, py as usize) {
                        let dx = (px - cx) as f32;
                        let dy = (py as f32 / 2.0) - (cy as f32 - 1.0);
                        near = near.min((dx * dx * 0.25 + dy * dy).sqrt());
                    }
                }
            }
            let glow = (1.0 - near / 3.0).clamp(0.0, 1.0) * 0.14 * a;
            if let Some(c) = buf.cell_mut((x as u16, y as u16)) {
                c.set_bg(mix(BG, WHITE, glow));
            }
        }
    }
    for cy in 0..LOGO_ROWS / 2 {
        for cx in 0..w {
            let (top, bottom) = (logo_pixel(cx, cy * 2), logo_pixel(cx, cy * 2 + 1));
            let ch = match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                _ => continue,
            };
            let shine = (1.0 - ((cx as f32 - (t - 1.6) * 18.0).abs() / 6.0)).clamp(0.0, 1.0);
            let base = mix(SILVER, WHITE, cy as f32 / (LOGO_ROWS / 2) as f32);
            let color = mix(BG, mix(base, WHITE, shine), a);
            if let Some(c) = buf.cell_mut((r.x + cx as u16, r.y + cy as u16)) {
                c.set_char(ch).set_fg(color);
            }
        }
    }
}

// ── Spinning wireframes ──────────────────────────────────────────────────────

/// Unit-radius vertices of a Platonic solid; edges join nearest neighbours.
fn solid(name: &str) -> Vec<[f32; 3]> {
    let phi = (1.0 + 5f32.sqrt()) / 2.0;
    let v: Vec<[f32; 3]> = match name {
        "tetrahedron" => vec![[1., 1., 1.], [1., -1., -1.], [-1., 1., -1.], [-1., -1., 1.]],
        "cube" => (0..8)
            .map(|i| {
                [
                    (i & 1) as f32 * 2. - 1.,
                    (i >> 1 & 1) as f32 * 2. - 1.,
                    (i >> 2 & 1) as f32 * 2. - 1.,
                ]
            })
            .collect(),
        "octahedron" => vec![
            [1., 0., 0.],
            [-1., 0., 0.],
            [0., 1., 0.],
            [0., -1., 0.],
            [0., 0., 1.],
            [0., 0., -1.],
        ],
        "dodecahedron" => {
            let r = 1.0 / phi;
            let mut v: Vec<[f32; 3]> = (0..8)
                .map(|i| {
                    [
                        (i & 1) as f32 * 2. - 1.,
                        (i >> 1 & 1) as f32 * 2. - 1.,
                        (i >> 2 & 1) as f32 * 2. - 1.,
                    ]
                })
                .collect();
            for a in [-1., 1.] {
                for b in [-1., 1.] {
                    v.push([0., a * r, b * phi]);
                    v.push([a * r, b * phi, 0.]);
                    v.push([b * phi, 0., a * r]);
                }
            }
            v
        }
        _ => {
            let mut v = vec![];
            for a in [-1., 1.] {
                for b in [-phi, phi] {
                    v.push([0., a, b]);
                    v.push([a, b, 0.]);
                    v.push([b, 0., a]);
                }
            }
            v
        }
    };
    v.into_iter()
        .map(|p| {
            let n = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            [p[0] / n, p[1] / n, p[2] / n]
        })
        .collect()
}

fn edges(v: &[[f32; 3]]) -> Vec<(usize, usize)> {
    let d = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>();
    let min = (0..v.len())
        .flat_map(|i| (i + 1..v.len()).map(move |j| (i, j)))
        .map(|(i, j)| d(&v[i], &v[j]))
        .fold(f32::MAX, f32::min);
    (0..v.len())
        .flat_map(|i| (i + 1..v.len()).map(move |j| (i, j)))
        .filter(|&(i, j)| d(&v[i], &v[j]) < min * 1.01)
        .collect()
}

/// A rotating wireframe solid, nearer edges brighter. With `orb`, a glowing orb of that
/// color pulses at its heart.
fn polyhedron(
    f: &mut Frame,
    area: Rect,
    shape: &str,
    turn: f32,
    color: Color,
    scale: f32,
    orb: Option<(Color, f32)>,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }
    let verts = solid(shape);
    let lines = edges(&verts);
    let (sa, ca) = turn.sin_cos();
    let (sb, cb) = (turn * 0.6 + 0.5).sin_cos();
    let p: Vec<[f32; 3]> = verts
        .iter()
        .map(|v| {
            let (x, z) = (v[0] * ca + v[2] * sa, -v[0] * sa + v[2] * ca);
            let (y, z) = (v[1] * cb - z * sb, v[1] * sb + z * cb);
            [x * 0.82 * scale, y * 0.82 * scale, z]
        })
        .collect();
    let mut sorted = lines.clone();
    sorted.sort_by(|a, b| (p[a.0][2] + p[a.1][2]).total_cmp(&(p[b.0][2] + p[b.1][2])));
    let aspect = (area.width as f64 * 2.0) / (area.height as f64 * 4.0);
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .background_color(BG)
        .x_bounds([-aspect, aspect])
        .y_bounds([-1.0, 1.0])
        .paint(move |ctx| {
            if let Some((c, t)) = orb {
                // Bloom: wide faint rings inward to a bright core.
                let pulse = 1.0 + 0.12 * (t * 2.4).sin() as f64;
                let steps = 18;
                for k in 0..steps {
                    let f = k as f32 / steps as f32;
                    let radius = (0.42 - 0.4 * f as f64) * pulse;
                    let glow = f.powf(1.6);
                    ctx.draw(&Circle {
                        x: 0.0,
                        y: 0.0,
                        radius,
                        color: mix(BG, mix(c, WHITE, (f - 0.7).max(0.0) * 1.5), glow),
                    });
                }
                ctx.layer();
            }
            for &(i, j) in &sorted {
                let depth = ((p[i][2] + p[j][2]) / 2.0 + 1.0) / 2.0; // 0 back .. 1 front
                ctx.draw(&Seg {
                    x1: p[i][0] as f64,
                    y1: p[i][1] as f64,
                    x2: p[j][0] as f64,
                    y2: p[j][1] as f64,
                    color: mix(mix(BG, color, 0.3), color, depth),
                });
            }
        });
    f.render_widget(canvas, area);
}

// ── Small helpers ────────────────────────────────────────────────────────────

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let (w, h) = (w.min(area.width), h.min(area.height));
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

fn hex(s: &str) -> Option<Color> {
    let s = s.strip_prefix('#')?;
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
            let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
            Color::Rgb(m(r1, r2), m(g1, g2), m(b1, b2))
        }
        _ => {
            if t < 0.5 {
                a
            } else {
                b
            }
        }
    }
}

trait Lighten {
    fn lighten(self) -> Color;
}
impl Lighten for Color {
    fn lighten(self) -> Color {
        mix(self, SILVER, 0.25)
    }
}
