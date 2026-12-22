//! Everything Twyn draws. Only single-width symbols are used so layouts line up in every terminal.
use crate::{App, Browse, Screen, engine, hardware::GB, input, now};
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// A color scheme. `bg`/`text` of `Color::Reset` mean "use the terminal's own colors".
pub struct Theme {
    pub name: &'static str,
    pub accent: Color,
    pub dim: Color,
    pub text: Color,
    pub user: Color,
    pub warn: Color,
    pub bad: Color,
    pub bg: Color,
    pub raised: Color,
    pub panel: Color,
    /// Frosted cards with a lit top edge and a slow sheen.
    pub glass: bool,
    /// A slowly drifting, twinkling starfield behind everything, like the twyn world.
    pub stars: bool,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

pub const THEMES: &[Theme] = &[
    // twyn.chat's look: black, cool silver, a cyan glow and frosted glass.
    Theme {
        name: "twyn",
        accent: rgb(159, 224, 255),
        dim: rgb(125, 135, 145),
        text: rgb(207, 214, 221),
        user: rgb(242, 245, 248),
        warn: rgb(255, 209, 102),
        bad: rgb(255, 101, 68),
        bg: rgb(0, 0, 0),
        raised: rgb(14, 16, 20),
        panel: rgb(9, 10, 13),
        glass: true,
        stars: true,
    },
    Theme {
        name: "mint",
        accent: rgb(130, 233, 195),
        dim: rgb(120, 134, 160),
        text: rgb(226, 232, 240),
        user: rgb(137, 180, 250),
        warn: rgb(249, 226, 175),
        bad: rgb(243, 139, 168),
        bg: rgb(20, 25, 39),
        raised: rgb(30, 37, 56),
        panel: rgb(16, 20, 32),
        glass: false,
        stars: false,
    },
    Theme {
        name: "paper",
        accent: rgb(196, 92, 58),
        dim: rgb(100, 93, 82),
        text: rgb(46, 42, 38),
        user: rgb(52, 101, 164),
        warn: rgb(176, 120, 20),
        bad: rgb(190, 50, 60),
        bg: rgb(247, 243, 235),
        raised: rgb(236, 229, 216),
        panel: rgb(240, 235, 225),
        glass: false,
        stars: false,
    },
    Theme {
        name: "dusk",
        accent: rgb(255, 183, 148),
        dim: rgb(150, 130, 160),
        text: rgb(240, 228, 240),
        user: rgb(200, 170, 255),
        warn: rgb(255, 214, 120),
        bad: rgb(255, 120, 140),
        bg: rgb(33, 22, 42),
        raised: rgb(50, 34, 62),
        panel: rgb(27, 18, 35),
        glass: false,
        stars: false,
    },
    Theme {
        name: "amber",
        accent: rgb(255, 176, 0),
        dim: rgb(130, 130, 130),
        text: rgb(220, 220, 220),
        user: rgb(255, 214, 120),
        warn: rgb(255, 214, 120),
        bad: rgb(255, 99, 71),
        bg: rgb(14, 14, 14),
        raised: rgb(32, 32, 32),
        panel: rgb(20, 20, 20),
        glass: false,
        stars: false,
    },
    Theme {
        name: "amber-glass",
        accent: rgb(255, 176, 0),
        dim: rgb(130, 130, 130),
        text: rgb(225, 222, 215),
        user: rgb(255, 214, 120),
        warn: rgb(255, 214, 120),
        bad: rgb(255, 99, 71),
        bg: rgb(14, 14, 14),
        raised: rgb(34, 31, 27),
        panel: rgb(20, 20, 20),
        glass: true,
        stars: false,
    },
    Theme {
        name: "terminal",
        accent: Color::Green,
        dim: Color::DarkGray,
        text: Color::Reset,
        user: Color::Cyan,
        warn: Color::Yellow,
        bad: Color::Red,
        bg: Color::Reset,
        raised: Color::DarkGray,
        panel: Color::Reset,
        glass: false,
        stars: false,
    },
    // NO_COLOR: plain text in the terminal's own colors, no glass or stars.
    Theme {
        name: "plain",
        accent: Color::Reset,
        dim: Color::Reset,
        text: Color::Reset,
        user: Color::Reset,
        warn: Color::Reset,
        bad: Color::Reset,
        bg: Color::Reset,
        raised: Color::Reset,
        panel: Color::Reset,
        glass: false,
        stars: false,
    },
];

static THEME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Switch theme, live; unknown names fall back to the first. NO_COLOR wins.
pub fn set_theme(name: &str) {
    if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        THEME.store(THEMES.len() - 1, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    let i = THEMES.iter().position(|t| t.name == name).unwrap_or(0);
    THEME.store(i, std::sync::atomic::Ordering::Relaxed);
}

/// TWYN_REDUCED_MOTION: calmer screen, fewer redraws, no twinkling sky.
pub fn reduced_motion() -> bool {
    std::env::var_os("TWYN_REDUCED_MOTION").is_some_and(|v| !v.is_empty())
}

pub fn theme_name() -> &'static str {
    th().name
}

/// Where the sheen is in its sweep (0 to 1), or None between sweeps.
fn sheen() -> Option<f32> {
    let t = now_ms() % 6000;
    (th().glass && t < 1500).then(|| t as f32 / 1500.0)
}

/// How soon the next frame is needed for the sheen, so idle redraws happen only while it moves.
pub fn next_frame() -> Option<Duration> {
    if reduced_motion() {
        return Some(Duration::from_secs(1));
    }
    if th().stars {
        return Some(Duration::from_millis(200));
    }
    if !th().glass {
        return None;
    }
    let t = (now_ms() % 6000) as u64;
    Some(Duration::from_millis(if t < 1500 { 50 } else { 6000 - t }))
}

/// The twyn world's sky: a few faint stars per screen in three depth layers drifting slowly
/// left (nearer ones faster and brighter), each twinkling at its own pace. Drawn only on
/// empty background cells, so it never touches text or cards.
pub fn stars(f: &mut Frame, area: Rect, bg: Color) {
    if reduced_motion() {
        return;
    }
    // Seconds since Twyn started: small enough for f32 to keep the motion smooth.
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t = START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32();
    let hash = |a: i64, b: i64, c: i64| -> u32 {
        let mut h = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
            ^ (c as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
        h ^= h >> 31;
        h = h.wrapping_mul(0xD6E8_FEB8_6659_FD93);
        (h >> 32) as u32
    };
    // (speed in cells per second, share of cells with a star, brightness)
    const LAYERS: [(f32, u32, f32); 3] = [(0.15, 9, 0.35), (0.4, 5, 0.6), (0.9, 2, 0.95)];
    let white = rgb(242, 245, 248);
    let buf = f.buffer_mut();
    for y in area.top()..area.bottom() {
        // Only open sky: outside the stretch of each line that holds text, and off its edges.
        let ink = |x: u16| {
            buf.cell((x, y)).is_some_and(|c| {
                c.symbol() != " "
                    && !c
                        .symbol()
                        .chars()
                        .all(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch))
            })
        };
        let first = (area.left()..area.right()).find(|&x| ink(x));
        let last = (area.left()..area.right()).rev().find(|&x| ink(x));
        for x in area.left()..area.right() {
            if let (Some(a), Some(b)) = (first, last)
                && x + 1 >= a
                && x <= b + 1
            {
                continue;
            }
            let Some(cell) = buf.cell_mut((x, y)) else {
                continue;
            };
            if cell.symbol() != " " || (cell.bg != bg && cell.bg != Color::Reset) {
                continue;
            }
            for (layer, (speed, per_thousand, light)) in LAYERS.iter().enumerate() {
                let sx = x as i64 + (t * speed) as i64;
                let h = hash(sx, y as i64, layer as i64);
                if h % 1000 >= *per_thousand {
                    continue;
                }
                // Twinkle like the world's sky: 0.78 + 0.22·sin(t·speed + phase).
                let phase = (h >> 10) as f32 / 4_194_304.0 * std::f32::consts::TAU;
                let rate = 0.4 + ((h >> 4) % 90) as f32 / 100.0;
                let twinkle = 0.78 + 0.22 * (t * rate + phase).sin();
                // A few stars are brighter; most are faint.
                let bright = if (h >> 20) % 12 == 0 { 1.0 } else { 0.55 };
                let dot = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80][(h >> 7) as usize % 8];
                cell.set_char(char::from_u32(0x2800 + dot).unwrap_or(' '))
                    .set_fg(mix(bg, white, light * bright * twinkle));
                break;
            }
        }
    }
}

/// Make a bordered card look like frosted glass: tinted inside, lit along the top,
/// shaded along the bottom, with a highlight sweeping the top edge now and then.
pub fn frost(f: &mut Frame, area: Rect, edge: Color) {
    if !th().glass || area.height < 2 || area.width < 2 {
        return;
    }
    let white = rgb(255, 250, 240);
    let lit = mix(edge, white, 0.35);
    let shade = mix(edge, th().bg, 0.6);
    let side = mix(edge, th().bg, 0.3);
    let glint = sheen().map(|s| area.x as f32 - 6.0 + s * (area.width as f32 + 12.0));
    let buf = f.buffer_mut();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let Some(cell) = buf.cell_mut((x, y)) else {
                continue;
            };
            cell.set_bg(th().raised);
            if y == area.top() {
                let c = match glint {
                    Some(g) => mix(lit, white, (1.0 - (x as f32 - g).abs() / 5.0).max(0.0)),
                    None => lit,
                };
                cell.set_fg(c);
            } else if y == area.bottom() - 1 {
                cell.set_fg(shade);
            } else if x == area.left() || x == area.right() - 1 {
                cell.set_fg(side);
            }
        }
    }
}

pub fn th() -> &'static Theme {
    &THEMES[THEME
        .load(std::sync::atomic::Ordering::Relaxed)
        .min(THEMES.len() - 1)]
}

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn tour(f: &mut Frame, index: usize) {
    use twyn::tour::{SCENES, Visual};
    let area = f.area();
    f.render_widget(Block::new().bg(th().bg).fg(th().text), area);
    stars(f, area, th().bg);
    let slide = &SCENES[index];
    let mut col = centered(area, 62);
    col.y += area.height.saturating_sub(22) / 2;
    col.height = area.bottom().saturating_sub(col.y).min(22);
    let [heading, art, copy, keys] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(col.height.saturating_sub(10)),
        Constraint::Min(4),
        Constraint::Length(2),
    ])
    .areas(col);
    f.render_widget(
        Line::from(format!(
            "TWYN  {}    {}/{}",
            twyn::changelog::VERSION,
            index + 1,
            SCENES.len()
        ))
        .centered()
        .fg(th().accent),
        heading,
    );
    let t = if reduced_motion() {
        0.
    } else {
        (now_ms() % 12000) as f32 * std::f32::consts::TAU / 12000.
    };
    let scale = (art.height as f32 * 0.43).min(art.width as f32 / 5.);
    let mut point = |x: f32, y: f32, bright: bool| {
        let x = (art.x as f32 + art.width as f32 * 0.5 + x * scale * 2.).round() as u16;
        let y = (art.y as f32 + art.height as f32 * 0.5 + y * scale).round() as u16;
        if art.contains(Position::new(x, y)) {
            f.buffer_mut()[(x, y)]
                .set_symbol(if bright { "●" } else { "·" })
                .set_fg(if bright { th().accent } else { th().dim });
        }
    };
    for i in 0..100 {
        let a = i as f32 * std::f32::consts::TAU / 100.;
        match slide.visual {
            Visual::Globe => {
                point(a.cos(), a.sin(), true);
                for j in 0..4 {
                    point(
                        a.cos() * (t + j as f32 * std::f32::consts::FRAC_PI_4).sin(),
                        a.sin(),
                        false,
                    );
                }
            }
            Visual::Orbit => {
                point(a.cos(), a.sin() * 0.42 + a.cos() * 0.28, false);
                point(a.cos() * 0.48, a.sin() * 0.48, true);
            }
            Visual::Pulse => {
                let x = i as f32 / 50. - 1.;
                point(x, (x * 10. - t * 6.).sin() * (-3. * x * x).exp(), true);
            }
        }
    }
    if matches!(slide.visual, Visual::Orbit) {
        point(t.cos(), t.sin() * 0.42 + t.cos() * 0.28, true);
    }
    f.render_widget(
        Paragraph::new(vec![
            Line::from(if slide.steps.is_empty() {
                slide.title.clone()
            } else {
                slide.steps.join(" → ")
            })
            .bold(),
            Line::default(),
            Line::from(slide.detail.as_str()),
        ])
        .centered()
        .wrap(Wrap { trim: true })
        .fg(th().text),
        copy,
    );
    f.render_widget(
        Line::from(if index + 1 == SCENES.len() {
            "← Back   Enter Finish"
        } else if index == 0 {
            "Enter Next   Esc Skip"
        } else {
            "← Back   Enter Next   Esc Skip"
        })
        .centered()
        .fg(th().accent),
        keys,
    );
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    f.render_widget(Block::new().bg(th().bg).fg(th().text), area);
    let area = if app.locked && area.height > 1 {
        let [badge, rest] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
        f.render_widget(
            Line::from(" Lockdown · offline   /lockdown or Settings ")
                .fg(th().accent)
                .bg(th().raised),
            badge,
        );
        rest
    } else {
        area
    };
    if app.routines.open || app.routines.pending.is_some() {
        let (title, text) = if let Some((p, _)) = &app.routines.pending {
            (
                " Approve recurring task? ",
                format!(
                    "{}\n\nRuns while Twyn is open. No shell, files or web. Reports use the local model when idle.\n\ny approve · Esc decline",
                    p.preview()
                ),
            )
        } else {
            (
                " Routines ",
                format!(
                    "↑↓ select · Space pause/resume · Del remove · Esc back\nRuns while Twyn is open · triggers checked every minute\n\n{}",
                    app.routines.lines
                ),
            )
        };
        f.render_widget(
            Paragraph::new(text).wrap(Wrap { trim: false }).block(
                Block::bordered()
                    .title(title)
                    .border_style(Style::new().fg(th().accent)),
            ),
            area,
        );
        return;
    }
    let (main, side) = if app.debug.open && app.run.as_ref().is_none_or(|r| r.ask.is_none()) {
        if area.width >= 100 {
            let [m, s] =
                Layout::horizontal([Constraint::Min(50), Constraint::Length(40)]).areas(area);
            (m, Some(s))
        } else {
            // Too narrow to share: the panel takes the screen.
            (Rect::default(), Some(area))
        }
    } else {
        (area, None)
    };
    if main.width > 0 {
        match app.screen {
            Screen::Onboard => {} // drawn full screen by onboard
            Screen::Settings => crate::settings::draw(f, main, app),
            Screen::Me => crate::settings::draw_me(f, main, app),
            Screen::Home {
                selected,
                confirm_delete,
            } => home(f, main, app, selected, confirm_delete),
            Screen::Chat(i) => chat(f, main, app, i),
            Screen::Models {
                selected,
                confirm_delete,
                ..
            } => models(f, main, app, selected, confirm_delete),
        }
    }
    if th().stars {
        stars(f, area, th().bg);
    }
    if let Some(s) = side {
        debug(f, s, app);
    }
    if app.debug.help {
        let text = if matches!(app.screen, Screen::Chat(_)) {
            "Enter     Send\nEsc       Stop / home\n↑ ↓       Scroll chat\nCtrl+N    New chat\nCtrl+D    Diagnostics\nPgUp/Dn   Scroll diagnostics\n/me       About me\n/settings Preferences"
        } else {
            "Arrows    Choose chat\nEnter     Open / start\nDelete    Remove chat"
        };
        let keys = format!(
            "{text}\n/lockdown Offline mode\nF2        Models\nF3        Routines\nCtrl+Q    Quit"
        );
        let h = area.height.min(keys.lines().count() as u16 + 2);
        let card = centered(
            Rect {
                y: area.y + (area.height - h) / 2,
                height: h,
                ..area
            },
            34,
        );
        f.render_widget(Clear, card);
        f.render_widget(
            Paragraph::new(keys).bg(th().panel).fg(th().text).block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(th().accent))
                    .title(" Shortcuts · any key closes ")
                    .padding(Padding::horizontal(1)),
            ),
            card,
        );
        return;
    }
    if !app.routines.alert.is_empty() && app.run.is_none() {
        f.render_widget(
            Paragraph::new(format!(" F3 routines · {}", app.routines.alert))
                .fg(th().accent)
                .bg(th().raised),
            Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        );
    }
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) = (a, b) else {
        return b;
    };
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)) as u8;
    Color::Rgb(l(r1, r2), l(g1, g2), l(b1, b2))
}

pub fn centered(area: Rect, width: u16) -> Rect {
    let w = width.min(area.width.saturating_sub(4)).max(1);
    Rect {
        x: area.x + (area.width - w) / 2,
        width: w,
        ..area
    }
}

fn ago(t: i64) -> String {
    let s = (now() - t).max(0);
    match s {
        _ if t == 0 => String::new(),
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", s / 60),
        3600..86400 => format!("{}h ago", s / 3600),
        86400..172800 => "yesterday".into(),
        _ => format!("{}d ago", s / 86400),
    }
}

pub fn fit(s: &str, width: usize) -> String {
    if s.width() <= width {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        if out.width() + 2 > width {
            break;
        }
        out.push(ch);
    }
    out + "…"
}

/// Setup progress as one line: spinner, what's happening, a bar and the percentage.
pub fn setup_line(app: &App) -> Option<Line<'static>> {
    let s = app.setup.as_ref()?;
    let spin = SPIN[(now_ms() / 90) as usize % SPIN.len()];
    let mut spans = vec![
        format!("{spin} ").fg(th().accent),
        format!("{} · {}", s.stage, s.model).fg(th().text),
    ];
    if let Some(p) = s.percent {
        let filled = (p as usize * 24 / 100).min(24);
        spans.push(format!("  {}", "━".repeat(filled)).fg(th().accent));
        spans.push("─".repeat(24 - filled).fg(th().raised));
        spans.push(format!(" {p}%").fg(th().dim));
    }
    Some(Line::from(spans))
}

/// Setup progress or an error, shown only while it matters.
fn status_line(app: &App) -> Option<Line<'static>> {
    if let Some(l) = setup_line(app) {
        // In a chat with a queued message, progress shows under the message instead.
        let queued = app.run.as_ref().is_some_and(|r| r.task.is_none());
        return (!queued).then_some(l);
    }
    (!app.status.is_empty()).then(|| Line::from(app.status.clone().fg(th().warn)))
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

fn home(f: &mut Frame, area: Rect, app: &App, selected: usize, confirm_delete: bool) {
    let col = centered(area, 60);
    let recent = app
        .chats
        .len()
        .min(area.height.saturating_sub(14).max(1) as usize);
    // The list moves up once the selected chat is past its end.
    let first = (selected + 1).saturating_sub(crate::HOME_FIXED + recent);
    let content = 11 + if recent > 0 { recent as u16 + 2 } else { 0 };
    let top = area.y + area.height.saturating_sub(content + 2) / 2;
    let mut y = top;
    let line = |f: &mut Frame, l: Line, y: &mut u16| {
        f.render_widget(
            Paragraph::new(l),
            Rect {
                y: *y,
                height: 1,
                ..col
            },
        );
        *y += 1;
    };
    let name = crate::persona::name(&app.model);
    line(
        f,
        Line::from(vec![
            "◈ ".fg(th().accent).bold(),
            "twyn".fg(th().text).bold(),
            name.map(|n| format!("  ·  {n}"))
                .unwrap_or_default()
                .fg(th().dim),
        ])
        .centered(),
        &mut y,
    );
    y += 1;
    match status_line(app) {
        Some(s) => line(f, s.centered(), &mut y),
        None => y += 1,
    }
    y += 1;
    // The big button.
    let on = selected == 0;
    let button = Block::bordered()
        .border_type(if on {
            BorderType::Thick
        } else {
            BorderType::Rounded
        })
        .border_style(Style::new().fg(if on { th().accent } else { th().dim }))
        .bg(if on { th().raised } else { th().bg });
    let b = Rect {
        y,
        height: 3,
        ..col
    };
    f.render_widget(Clear, b);
    f.render_widget(
        Paragraph::new(
            Line::from(vec![
                "+  ".fg(th().accent).bold(),
                "New chat".fg(th().text).bold(),
            ])
            .centered(),
        )
        .block(button),
        b,
    );
    frost(f, b, if on { th().accent } else { th().dim });
    y += 3;
    // Two small buttons under the big one.
    let pill = |label: &str, on: bool| -> Vec<Span<'static>> {
        let (l, r) = if on { ("‹ ", " ›") } else { ("  ", "  ") };
        vec![
            l.fg(th().accent),
            label
                .to_string()
                .fg(if on { th().accent } else { th().dim })
                .bold(),
            r.fg(th().accent),
        ]
    };
    let mut pills = pill("Me", selected == 1);
    pills.push("      ".into());
    pills.extend(pill("Settings", selected == 2));
    line(f, Line::from(pills).centered(), &mut y);
    y += 1;
    if recent > 0 {
        line(f, Line::from("Recent".fg(th().dim).bold()), &mut y);
        for (n, c) in app.chats.iter().enumerate().skip(first).take(recent) {
            let on = selected == n + crate::HOME_FIXED;
            let right = if on && confirm_delete {
                "Delete again to remove".to_string()
            } else {
                ago(c.updated)
            };
            let room = (col.width as usize).saturating_sub(right.width() + 4);
            let title = fit(&c.title, room);
            let pad = (col.width as usize).saturating_sub(title.width() + right.width() + 2);
            let (mark, tc) = if on {
                ("› ", th().accent)
            } else {
                ("  ", th().text)
            };
            let rc = if on && confirm_delete {
                th().bad
            } else {
                th().dim
            };
            line(
                f,
                Line::from(vec![
                    mark.fg(th().accent),
                    title.fg(tc),
                    " ".repeat(pad).into(),
                    right.fg(rc),
                ]),
                &mut y,
            );
        }
    }
    let hints = if app.chats.is_empty() {
        "Enter start   ·   F1 shortcuts"
    } else {
        "Enter open   ·   F1 shortcuts"
    };
    let bottom = Rect {
        y: area.bottom().saturating_sub(1),
        height: 1,
        ..area
    };
    f.render_widget(Paragraph::new(hints.fg(th().dim)).centered(), bottom);
    version_tag(f, app, bottom, hints.width());
}

#[test]
fn the_selected_chat_is_on_screen() {
    let mut app = crate::test_app();
    app.chats = (0..30)
        .map(|n| crate::Chat {
            id: n,
            title: format!("chat {n:02}"),
            draft: String::new(),
            updated: 0,
            turns: vec![],
        })
        .collect();
    for (selected, height) in [(0, 24), (9, 24), (10, 24), (29, 24), (29, 14)] {
        let shown = drawn(80, height, |f| {
            home(f, f.area(), &app, selected + crate::HOME_FIXED, false)
        });
        assert!(shown.contains(&format!("› chat {selected:02}")), "{shown}");
    }
}

/// What a test sees on a screen of this size.
#[cfg(test)]
fn drawn(width: u16, height: u16, draw: impl FnOnce(&mut Frame)) -> String {
    let mut screen =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    screen.draw(draw).unwrap();
    screen.backend().to_string()
}

/// Twyn's version, quietly at the right end of a centered hint line. Left out when the line
/// is too narrow to hold both, so it never covers the hints (the version is also in
/// Settings → What's new and `twyn --version`).
fn version_tag(f: &mut Frame, app: &App, line: Rect, hint_width: usize) {
    // A routine alert takes over the bottom line; it matters more.
    if !app.routines.alert.is_empty() && app.run.is_none() {
        return;
    }
    // A newer version is worth pointing out; Settings has the Update row.
    let (tag, color) = match app.updates.waiting() {
        Some(v) => (format!("{v} is out · Settings"), th().accent),
        None => (format!("v{}", crate::changelog::VERSION), th().dim),
    };
    let w = tag.width() as u16;
    // Room to the right of the centered hint, keeping a gap of two on each side.
    let free = (line.width as usize).saturating_sub(hint_width) / 2;
    if free < tag.width() + 4 || line.height == 0 {
        return;
    }
    f.render_widget(
        Paragraph::new(tag.fg(color)),
        Rect {
            x: line.right() - w - 1,
            width: w,
            ..line
        },
    );
}

/// One stored or streaming reply, with tool steps shown as a compact, verified trail.
fn reply_lines(text: &str, width: u16, out: &mut Vec<Line<'static>>) {
    let mut fence = None;
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        if let Some(mark) = ["```", "~~~"]
            .into_iter()
            .find(|m| l.trim_start().starts_with(m))
        {
            if fence.is_none() {
                fence = Some(mark);
            } else if fence == Some(mark) {
                fence = None;
            }
            continue;
        }
        if fence.is_some() {
            out.push(Line::from(format!("  {l}").fg(th().accent)));
            continue;
        }
        // A row of dashes makes the line above it a table's heading.
        if lines.peek().is_some_and(|next| heads_table(l, next)) {
            lines.next();
            let mut rows = vec![cells(l)];
            while let Some(row) = lines.next_if(|l| l.contains('|')) {
                rows.push(cells(row));
            }
            table(&rows, width as usize, out);
            continue;
        }
        let styled = if let Some(rest) = l.strip_prefix("› ").or_else(|| l.strip_prefix("▸ ")) {
            Line::from(vec!["  › ".fg(th().accent), rest.to_string().fg(th().dim)])
        } else if let Some(rest) = l.strip_prefix("✓ ") {
            Line::from(vec![
                "    ✓ ".fg(th().accent),
                rest.to_string().fg(th().dim),
            ])
        } else if let Some(rest) = l.strip_prefix("✗ ") {
            Line::from(vec!["    ✗ ".fg(th().bad), rest.to_string().fg(th().dim)])
        } else if let Some(rest) = l.strip_prefix("! ").or_else(|| l.strip_prefix("⚠ ")) {
            Line::from(vec![
                "  ! ".fg(th().warn).bold(),
                rest.to_string().fg(th().warn),
            ])
        } else if l.starts_with("  ") && !l.trim().is_empty() {
            // Results from older versions, which indented instead of marking.
            Line::from(format!("    {}", l.trim()).fg(th().dim))
        } else if l.len() > 120
            && l.starts_with(char::is_alphabetic)
            && !l.contains(['`', '*', '|', '['])
        {
            let mut start = 0;
            for (i, _) in l.match_indices(['.', '?', '!']) {
                let end = i + 1;
                if end - start >= 120
                    && l[end..]
                        .strip_prefix(' ')
                        .is_some_and(|s| s.starts_with(char::is_uppercase))
                {
                    out.push(markdown_line(&l[start..end]));
                    out.push(Line::default());
                    start = end + 1;
                }
            }
            markdown_line(&l[start..])
        } else {
            markdown_line(l)
        };
        out.push(styled);
    }
}

fn cells(row: &str) -> Vec<String> {
    let row = row.trim().replace("\\|", "\0");
    let row = row.strip_prefix('|').unwrap_or(&row);
    row.strip_suffix('|')
        .unwrap_or(row)
        .split('|')
        .map(|c| {
            Line::from(inline(c.trim(), false))
                .to_string()
                .replace('\0', "|")
        })
        .collect()
}

fn heads_table(head: &str, dashes: &str) -> bool {
    let dashes = cells(dashes);
    head.contains('|')
        && dashes.len() == cells(head).len()
        && dashes
            .iter()
            .all(|c| c.contains('-') && c.trim_matches(':').chars().all(|c| c == '-'))
}

/// A table in columns, the widest ones narrowed until it fits.
fn table(rows: &[Vec<String>], width: usize, out: &mut Vec<Line<'static>>) {
    const GAP: usize = 3;
    let cell = |row: &[String], i: usize| row.get(i).cloned().unwrap_or_default();
    let mut widths: Vec<usize> = (0..rows[0].len())
        .map(|i| rows.iter().map(|r| cell(r, i).width()).max().unwrap_or(0))
        .collect();
    let room = width.saturating_sub(GAP * (widths.len() - 1));
    while widths.iter().sum::<usize>() > room {
        let widest = widths.iter_mut().max().unwrap();
        if *widest <= 1 {
            break;
        }
        *widest -= 1;
    }
    for (n, row) in rows.iter().enumerate() {
        let wrapped: Vec<Vec<String>> = widths
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let text = cell(row, i);
                input::wrap(&text, *w)
                    .into_iter()
                    .map(|l| text[l].trim_end().to_string())
                    .collect()
            })
            .collect();
        for y in 0..wrapped.iter().map(Vec::len).max().unwrap_or(0) {
            let mut line = String::new();
            for (lines, w) in wrapped.iter().zip(&widths) {
                let text = lines.get(y).map_or("", String::as_str);
                line += text;
                line += &" ".repeat(w.saturating_sub(text.width()) + GAP);
            }
            let line = line.trim_end().to_string().fg(th().text);
            out.push(Line::from(if n == 0 { line.bold() } else { line }));
        }
        if n == 0 {
            let rule = widths.iter().sum::<usize>() + GAP * (widths.len() - 1);
            out.push(Line::from("─".repeat(rule).fg(th().dim)));
        }
    }
}

/// `title](https://…)` after a link's opening bracket: its title, its address and what follows.
fn link(text: &str) -> Option<(&str, &str, &str)> {
    let (title, rest) = text.split_once("](")?;
    let (url, after) = rest.split_once(')')?;
    (url.starts_with("http") && !title.contains(['[', ']'])).then_some((title, url, after))
}

/// The markdown models write in chat: headings, bullets, **bold**, `code` and links, in theme colors.
fn markdown_line(l: &str) -> Line<'static> {
    let indent = l.len() - l.trim_start().len();
    let t = l.trim_start();
    let (lead, body, heading) = if let Some(h) = t.strip_prefix('#') {
        (String::new(), h.trim_start_matches('#').trim_start(), true)
    } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
        (format!("{}• ", " ".repeat(indent)), b, false)
    } else {
        (" ".repeat(indent), t, false)
    };
    let mut spans = vec![lead.fg(th().accent)];
    spans.extend(inline(body, heading));
    Line::from(spans)
}

/// **bold**, `code` and links in a piece of text.
fn inline(body: &str, mut bold: bool) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = vec![];
    let mut code = false;
    let mut piece = String::new();
    let mut chars = body.chars();
    let flush = |piece: &mut String, spans: &mut Vec<Span<'static>>, bold: bool, code: bool| {
        if piece.is_empty() {
            return;
        }
        let text = std::mem::take(piece);
        spans.push(match (bold, code) {
            (_, true) => text.fg(th().accent),
            (true, _) => text.fg(th().text).bold(),
            _ => text.fg(th().text),
        });
    };
    while let Some(c) = chars.next() {
        match c {
            '`' => {
                flush(&mut piece, &mut spans, bold, code);
                code = !code;
            }
            '[' if !code && link(chars.as_str()).is_some() => {
                let (title, url, after) = link(chars.as_str()).unwrap();
                chars = after.chars();
                flush(&mut piece, &mut spans, bold, code);
                piece = title.replace(['*', '`'], "");
                flush(&mut piece, &mut spans, bold, true);
                if title != url {
                    spans.push(format!(" ({url})").fg(th().dim));
                }
            }
            '*' if !code && chars.as_str().starts_with('*') => {
                chars.next();
                flush(&mut piece, &mut spans, bold, code);
                bold = !bold;
            }
            _ => piece.push(c),
        }
    }
    flush(&mut piece, &mut spans, bold, code);
    spans
}

fn chat(f: &mut Frame, area: Rect, app: &App, i: usize) {
    let c = &app.chats[i];
    // Replies are signed with the twyn's own name.
    let speaker = crate::persona::name(&app.model).map_or("twyn".to_string(), |n| n.to_lowercase());
    let ask = app.run.as_ref().and_then(|r| r.ask.as_ref());
    let status = status_line(app).or_else(|| {
        if ask.is_some() {
            return None;
        }
        let (t, name) = crate::persona::notice()?;
        let light = (t / 0.16).min((2.6 - t) / 0.48).clamp(0., 1.);
        let glyph = if t < 0.06 {
            "·"
        } else if t < 0.14 {
            "✧"
        } else {
            "✦"
        };
        let color = mix(
            th().bg,
            mix(th().accent, Color::Rgb(244, 251, 255), 0.32),
            light,
        );
        Some(
            Line::from(vec![
                format!("{glyph}  ").fg(color),
                format!("{name} will remember that").fg(color).bold(),
            ])
            .centered(),
        )
    });
    // The approval card grows with the command, up to a third of the screen; the rest scrolls.
    let wide_w = (if area.width >= 60 {
        (area.width - 10).min(68)
    } else {
        area.width.saturating_sub(2).max(1)
    } + 4)
        .min(area.width);
    let inner_w = wide_w.saturating_sub(2).max(1);
    let ask_total = ask.map_or(0, |a| {
        let n = Paragraph::new(a.label.clone())
            .wrap(Wrap { trim: false })
            .line_count(inner_w)
            .max(1) as u16;
        a.lines.set(n);
        n
    });
    let ask_shown = if ask.is_some() {
        ask_total.min((area.height / 3).clamp(3, 14))
    } else {
        0
    };
    if let Some(a) = ask {
        a.shown.set(ask_shown.max(1));
    }
    let ask_h = if ask.is_some() { ask_shown + 3 } else { 0 };
    // The message box grows with the message, up to six lines; then it scrolls to the cursor.
    let writing = app.run.is_none() || app.greeting();
    let typed = if writing { &c.draft } else { "" };
    let typed_lines = input::wrap(typed, inner_w.saturating_sub(1) as usize);
    let input_h = (typed_lines.len() as u16).min((area.height / 3).clamp(1, 6));
    let [top, _, body, stat, ask_area, input, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(status.is_some() as u16),
        Constraint::Length(ask_h),
        Constraint::Length(input_h + 2),
        Constraint::Length(1),
    ])
    .areas(area);
    // Top bar: name and chat on the left, what's happening on the right.
    let right = match &app.run {
        Some(r) if r.ask.is_some() => "waiting for you".fg(th().warn),
        Some(r) => match r.first_token {
            Some(ft) if r.pieces > 2 => {
                let secs = (r.start.elapsed() - ft).as_secs_f32().max(0.1);
                format!("{secs:.1}s streaming").fg(th().dim)
            }
            _ => format!("thinking {:.0}s", r.start.elapsed().as_secs_f32()).fg(th().accent),
        },
        None => app.model.clone().fg(th().dim),
    };
    let marker = if !app.locked && crate::tools::auto() {
        if crate::tools::permission_mode() == "unsafe" {
            " UNSAFE"
        } else {
            " auto"
        }
    } else {
        ""
    };
    let title = fit(
        &c.title,
        (top.width as usize).saturating_sub(right.width() + 14 + marker.len()),
    );
    let pad =
        (top.width as usize).saturating_sub(9 + title.width() + right.width() + 2 + marker.len());
    f.render_widget(
        Line::from(vec![
            " ◈ ".fg(th().accent).bold(),
            "twyn".bold(),
            marker.fg(th().accent),
            "  ".into(),
            title.fg(th().dim),
            " ".repeat(pad).into(),
            right,
            " ".into(),
        ]),
        top,
    );
    // Conversation, in a readable column.
    let width = if body.width >= 60 {
        (body.width - 10).min(68)
    } else {
        body.width.saturating_sub(2).max(1)
    };
    let col = centered(body, width);
    let mut lines: Vec<Line> = vec![];
    if c.turns.is_empty() && app.run.is_none() {
        let pad = col.height.saturating_sub(6) / 2;
        lines.extend((0..pad).map(|_| Line::default()));
        lines.push(Line::from("What should we do?".fg(th().text).bold()).centered());
        lines.push(Line::default());
        lines.push(
            Line::from("Ask anything, or have me do something on this computer.".fg(th().dim))
                .centered(),
        );
        lines.push(
            Line::from(
                "try: check my disk space · update my software · what's in Downloads".fg(th().dim),
            )
            .centered(),
        );
    }
    for (q, a) in &c.turns {
        // A turn the twyn opened itself has no user message.
        if !q.is_empty() {
            lines.push(Line::from("you".fg(th().user).bold()));
            lines.extend(q.lines().map(|l| Line::from(l.to_string().fg(th().text))));
            lines.push(Line::default());
        }
        lines.push(Line::from(speaker.clone().fg(th().accent).bold()));
        reply_lines(a, col.width, &mut lines);
        lines.push(Line::default());
    }
    if let Some(r) = &app.run {
        if !r.opener {
            lines.push(Line::from("you".fg(th().user).bold()));
            lines.extend(
                c.draft
                    .lines()
                    .map(|l| Line::from(l.to_string().fg(th().text))),
            );
            lines.push(Line::default());
        }
        let spin = if r.ask.is_some() {
            "?"
        } else {
            SPIN[(r.start.elapsed().as_millis() / 90) as usize % SPIN.len()]
        };
        lines.push(Line::from(
            format!("{speaker} {spin}").fg(th().accent).bold(),
        ));
        if r.task.is_none() {
            // Queued: the model is still loading; show how far along it is.
            lines
                .push(setup_line(app).unwrap_or_else(|| Line::from("getting ready…".fg(th().dim))));
            lines.push(Line::from(
                "  your message goes out as soon as the model is ready".fg(th().dim),
            ));
        }
        reply_lines(&r.text, col.width, &mut lines);
    }
    // A web search in progress gets its animation under the conversation.
    let mut col = col;
    if let Some(b) = app.run.as_ref().and_then(|r| r.browse.as_ref()) {
        let h = 9.min(col.height.saturating_sub(3));
        col.height -= h;
        browse(
            f,
            Rect {
                y: col.bottom(),
                height: h,
                ..col
            },
            b,
        );
    }
    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    let bottom = p.line_count(col.width).saturating_sub(col.height as usize) as u16;
    f.render_widget(p.scroll((bottom.saturating_sub(app.scroll), 0)), col);
    let wide = centered(area, (width + 4).min(area.width));
    if let Some(s) = status {
        f.render_widget(
            Paragraph::new(s),
            Rect {
                y: stat.y,
                height: 1,
                ..wide
            },
        );
    }
    if let Some(ask) = ask {
        let card_area = Rect {
            y: ask_area.y,
            height: ask_shown + 3,
            ..wide
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(th().warn))
            .title(" Allow this? ".fg(th().warn).bold());
        let inner = block.inner(card_area);
        f.render_widget(block, card_area);
        let text_area = Rect {
            height: inner.height.saturating_sub(1),
            ..inner
        };
        let total = ask.lines.get().max(1);
        let shown = ask_shown.max(1);
        let scroll = ask.scroll.get().min(total.saturating_sub(shown));
        ask.scroll.set(scroll);
        f.render_widget(
            Paragraph::new(ask.label.clone())
                .wrap(Wrap { trim: false })
                .style(Style::new().fg(th().text).bold())
                .scroll((scroll, 0)),
            text_area,
        );
        let at_end = scroll + shown >= total;
        let mut hint: Vec<Span> = vec![];
        if ask.sudo {
            hint.push("System authentication only · ".fg(th().warn));
        }
        hint.push(if at_end {
            "Enter allow".fg(th().accent).bold()
        } else {
            "↓ scroll to read it all".fg(th().dim).bold()
        });
        hint.push(" · ".fg(th().dim));
        hint.push("Esc deny".fg(th().bad));
        let hint_area = Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        };
        f.render_widget(Paragraph::new(Line::from(hint)), hint_area);
        frost(f, card_area, th().warn);
    }
    // Input.
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if writing { th().accent } else { th().dim }));
    let input = Rect {
        y: input.y,
        height: input_h + 2,
        ..wide
    };
    let inner = block.inner(input);
    f.render_widget(block, input);
    frost(f, input, if writing { th().accent } else { th().dim });
    if writing {
        let at = input::cursor(typed, app.after);
        let row = typed_lines.iter().rposition(|l| l.start <= at).unwrap_or(0);
        let top = (row + 1).saturating_sub(inner.height as usize);
        let column = typed[typed_lines[row].start..at].width() as u16;
        f.render_widget(
            if typed.is_empty() {
                Paragraph::new("Message twyn…".fg(th().dim))
            } else {
                Paragraph::new(
                    typed_lines[top..]
                        .iter()
                        .map(|l| Line::from(typed[l.clone()].fg(th().text)))
                        .collect::<Vec<_>>(),
                )
            },
            inner,
        );
        f.set_cursor_position((
            inner.x + column.min(inner.width.saturating_sub(1)),
            inner.y + (row - top) as u16,
        ));
    } else if ask.is_none() {
        f.render_widget(Paragraph::new("working… Esc to stop".fg(th().dim)), inner);
    }
    let shortcuts = "F1 shortcuts";
    f.render_widget(Paragraph::new(shortcuts.fg(th().dim)).centered(), footer);
    version_tag(f, app, footer, shortcuts.width());
}

/// Developer view, most important first: what's happening, how fast, how full, on what.
fn debug(f: &mut Frame, area: Rect, app: &App) {
    if app.debug.offset == 0 && area.width >= 32 && area.height >= 19 {
        crate::telemetry::draw(f, area, app);
        return;
    }
    f.render_widget(Clear, area);
    let block = Block::new()
        .borders(Borders::LEFT)
        .border_style(Style::new().fg(th().raised))
        .bg(th().panel)
        .title(" ◈ Logs   Home · PgUp/Dn · ^D ".fg(th().dim));
    let inner = block.inner(area).inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    f.render_widget(block, area);
    let head = |t: &'static str| Line::from(t.fg(th().accent).bold());
    let kv =
        |k: &str, v: String| Line::from(vec![format!("{k:<10}").fg(th().dim), v.fg(th().text)]);
    let mut l: Vec<Line> = vec![];

    let state = match (&app.run, &app.setup) {
        (Some(r), _) if r.ask.is_some() => "waiting for approval".to_string(),
        (Some(r), Some(_)) if r.task.is_none() => "message queued while the model loads".into(),
        (Some(r), _) => format!("generating · {:.1}s", r.start.elapsed().as_secs_f32()),
        (_, Some(s)) => format!(
            "{} {}{}",
            s.stage,
            s.model,
            s.percent.map(|p| format!(" {p}%")).unwrap_or_default()
        ),
        (None, None) if app.engine.is_some() => "idle · model loaded".into(),
        _ => "engine stopped".into(),
    };
    l.push(Line::from(format!("◈ {state}").fg(th().accent).bold()));
    l.push(Line::from(vec![
        format!("{} requests   ", app.debug.requests).fg(th().dim),
        format!("{} errors", app.debug.errors).fg(if app.debug.errors > 0 {
            th().bad
        } else {
            th().dim
        }),
    ]));
    l.push(Line::default());

    l.push(head("Throughput"));
    let t = app.debug.last.as_ref();
    let num = |k: &str| t.and_then(|t| t[k].as_f64()).unwrap_or(0.0);
    if let Some(r) = app.run.as_ref().filter(|r| r.pieces > 2) {
        let secs = (r.start.elapsed() - r.first_token.unwrap_or_default())
            .as_secs_f32()
            .max(0.1);
        l.push(kv("stream", format!("{secs:.1}s")));
    }
    if t.is_some_and(|v| {
        [
            "predicted_per_second",
            "predicted_n",
            "prompt_per_second",
            "prompt_n",
            "cache_n",
        ]
        .iter()
        .all(|k| v[*k].is_number())
    }) {
        l.push(kv(
            "↑ Write",
            format!(
                "{:.1} tok/s ({:.0} tokens)",
                num("predicted_per_second"),
                num("predicted_n")
            ),
        ));
        l.push(kv(
            "↓ Read",
            format!(
                "{:.1} tok/s ({:.0} new)",
                num("prompt_per_second"),
                num("prompt_n")
            ),
        ));
        let cached = num("cache_n");
        let input = cached + num("prompt_n");
        l.push(kv(
            "Reuse",
            format!(
                "{cached:.0} tokens · {:.0}%",
                100.0 * cached / input.max(1.0)
            ),
        ));
        if let Some(ft) = app.debug.last_ttft {
            l.push(kv("1st token", format!("{:.2}s", ft.as_secs_f32())));
        }
    } else {
        l.push(kv("", "No full token stats".into()));
    }
    l.push(Line::default());

    l.push(head("Capacity"));
    let used = num("cache_n") + num("prompt_n") + num("predicted_n");
    // The running model's own context size (it depends on the machine and model).
    let context = app.engine.as_ref().map_or(4096.0, |e| e.context as f64);
    let frac = (used / context).clamp(0.0, 1.0);
    let w = inner.width.saturating_sub(2) as usize;
    let meter = |frac: f64| {
        let filled = (frac.clamp(0.0, 1.0) * w as f64).round() as usize;
        let color = if frac > 0.85 {
            th().bad
        } else if frac > 0.6 {
            th().warn
        } else {
            th().accent
        };
        Line::from(vec![
            "━".repeat(filled).fg(color),
            "─".repeat(w - filled).fg(th().raised),
        ])
    };
    if app.engine.as_ref().is_some_and(|e| e.api_model.is_empty())
        && t.is_some_and(|v| {
            ["predicted_n", "prompt_n", "cache_n"]
                .iter()
                .all(|k| v[*k].is_number())
        })
    {
        l.push(kv(
            "Context",
            format!("{used:.0}/{context:.0} tokens · {:.0}%", frac * 100.0),
        ));
        l.push(meter(frac));
    }
    let total = app.sys.total_memory() as f64 / GB;
    let avail = app.sys.available_memory() as f64 / GB;
    if total > 0.0 {
        l.push(kv(
            "RAM",
            format!("{:.1}/{total:.1} GB · {avail:.1} free", total - avail),
        ));
        l.push(meter(1.0 - avail / total));
    }
    l.push(Line::default());

    l.push(head("Model"));
    l.push(kv(
        "name",
        if app.model.is_empty() {
            "none yet".into()
        } else {
            app.model.clone()
        },
    ));
    if let Some(m) = app.models.iter().find(|m| m.name == app.model) {
        l.push(kv(
            "file",
            format!(
                "{} ({:.2} GB)",
                m.path.file_name().unwrap_or_default().to_string_lossy(),
                m.bytes as f64 / GB
            ),
        ));
    }
    l.push(kv(
        "engine",
        app.engine
            .as_ref()
            .map_or("—".to_string(), |e| e.variant.clone()),
    ));
    if let Some(e) = &app.engine {
        l.push(kv("listening", e.url.clone()));
    }
    l.push(kv("installed", format!("{} model(s)", app.models.len())));
    l.push(Line::default());

    l.push(head("Machine"));
    l.push(kv(
        "cpu",
        format!(
            "{} cores{}",
            app.hw.cores,
            if app.hw.avx2 {
                " · AVX2"
            } else {
                " · no AVX2 (older)"
            }
        ),
    ));
    l.push(kv(
        "gpu",
        match &app.hw.gpu {
            Some(g) => format!(
                "{}{}",
                g.vendor,
                g.vram_gb.map(|v| format!(" {v:.0} GB")).unwrap_or_default()
            ),
            None => "none".into(),
        },
    ));
    l.push(kv("Budget", format!("{:.1} GB", app.hw.model_budget_gb())));
    l.push(Line::default());

    l.push(kv("data", engine::data_dir().display().to_string()));
    l.push(Line::default());

    l.push(head("Events ↓ newest first"));
    for entry in &app.debug.log {
        let c = if entry.starts_with('→') {
            th().user
        } else if entry.starts_with('!') {
            th().warn
        } else {
            th().text
        };
        l.push(Line::from(entry.clone().fg(c)));
    }
    let panel = Paragraph::new(l).wrap(Wrap { trim: true });
    let max = panel
        .line_count(inner.width)
        .saturating_sub(inner.height as usize) as u16;
    f.render_widget(
        panel.scroll((app.debug.offset.saturating_sub(6).min(max), 0)),
        inner,
    );
}

/// Every tested model plus any the user added: what fits, what's installed, how it did here.
fn models(f: &mut Frame, area: Rect, app: &App, selected: usize, confirm_delete: bool) {
    let rows = app.model_rows();
    let col = centered(area, 96);
    // As wide as the longest name, leaving room for the other columns.
    let longest = rows.iter().map(|r| r.label.width() + 1).max().unwrap_or(0);
    let name_w = longest.min(col.width.saturating_sub(51) as usize).max(16);
    let mut l: Vec<Line> = vec![
        Line::from(vec![
            " ◈ ".fg(th().accent).bold(),
            "twyn".bold(),
            "  models".fg(th().dim),
        ]),
        Line::default(),
        Line::from(
            format!(
                "  This computer: {} · about {:.1} GB free for a model",
                app.hw.summary(),
                app.hw.model_budget_gb()
            )
            .fg(th().dim),
        ),
        Line::default(),
        Line::from(
            format!(
                "  {:<name_w$}{:>9}  {:<12}{}",
                "model", "size", "task skill", "on this computer"
            )
            .fg(th().dim),
        ),
    ];
    if rows.is_empty() && app.locked {
        l.push(Line::from(
            "  No local models. Turn off Lockdown in Settings to download one.".fg(th().warn),
        ));
    }
    // Room for the models between the lines above, the progress line and the hints. The list
    // moves up once the selected model is past its end.
    let room = (area.height as usize).saturating_sub(l.len() + 3).max(1);
    let first = (selected + 1).saturating_sub(room);
    for (n, r) in rows.iter().enumerate().skip(first).take(room) {
        let on = n == selected;
        let skill = match r.score {
            Some(s) => {
                let filled = (s * 5.0).round() as usize;
                format!(
                    "{}{} {:>3.0}%",
                    "━".repeat(filled),
                    "─".repeat(5 - filled),
                    s * 100.0
                )
            }
            None => "untested".into(),
        };
        let mut here: Vec<Span> = vec![];
        if let Some(server) = crate::servers::get(&r.id) {
            let kind = if server.local { "loopback" } else { "network" };
            here.push(format!("{kind} {}", server.url).fg(th().warn));
            if r.id == app.model && app.engine.is_some() {
                here.push(" · in use".fg(th().accent));
            }
        } else if r.id == app.model && app.engine.is_some() {
            here.push("in use".fg(th().accent).bold());
        } else if r.installed {
            here.push("installed".fg(th().text));
        } else {
            here.push("not downloaded".fg(th().dim));
        }
        if r.recommended {
            here.push(" · best fit".fg(th().accent));
        } else if !r.fits {
            here.push(" · too big".fg(th().warn));
        }
        if let Some(b) = app.benches.get(&r.id) {
            here.push(
                format!(
                    " · tested: {}/{} tasks, {:.1} tok/s",
                    b.passed, b.total, b.gen_tps
                )
                .fg(th().dim),
            );
        }
        if let Some(d) = app.download.as_ref().filter(|d| d.id == r.id) {
            here = vec![format!("downloading {}%", d.percent.unwrap_or(0)).fg(th().accent)];
        }
        if let Some(b) = app.bench.as_ref().filter(|b| b.id == r.id) {
            here =
                vec![format!("testing {}/{}", b.done, crate::checks::QUICK.len()).fg(th().accent)];
        }
        if on && confirm_delete {
            here = vec!["press Del again to remove".fg(th().bad)];
        }
        let mut spans = vec![
            if on {
                "› ".fg(th().accent)
            } else {
                "  ".into()
            },
            format!("{:<name_w$}", fit(&r.label, name_w - 1))
                .fg(if on { th().accent } else { th().text })
                .bold(),
            format!("{:>7.1} GB  ", r.bytes as f64 / GB).fg(th().dim),
            format!("{skill:<12}").fg(th().dim),
        ];
        spans.extend(here);
        l.push(Line::from(spans));
    }
    l.push(Line::default());
    let busy = match (&app.setup, &app.bench, &app.download) {
        (Some(s), _, _) => Some(format!(
            "{} · {}{}",
            s.stage,
            s.model,
            s.percent.map(|p| format!(" {p}%")).unwrap_or_default()
        )),
        (_, Some(b), _) => Some(format!(
            "Testing {} on this computer · task {}/{}",
            b.id,
            b.done + 1,
            crate::checks::QUICK.len()
        )),
        (_, _, Some(d)) => Some(format!(
            "Downloading {} · {}%",
            d.label,
            d.percent.unwrap_or(0)
        )),
        _ => None,
    };
    if let Some(b) = busy {
        let spin = SPIN[(now_ms() / 90) as usize % SPIN.len()];
        l.push(Line::from(format!("  {spin} {b}").fg(th().accent)));
    } else if !app.note.is_empty() {
        l.push(Line::from(format!("  {}", app.note).fg(th().warn)));
    }
    f.render_widget(
        Paragraph::new(l),
        Rect {
            y: area.y,
            height: area.height.saturating_sub(1),
            ..col
        },
    );
    let hint = if app.locked {
        "Lockdown · Enter use installed model · Del remove · Esc back"
    } else if app.download.is_some() {
        "↑↓ choose · C cancel download · T test · Del remove · Esc back"
    } else {
        "↑↓ choose · Enter use · N network servers · T test · Del remove · Esc back"
    };
    f.render_widget(
        Paragraph::new(hint.fg(th().dim)).centered(),
        Rect {
            y: area.bottom().saturating_sub(1),
            height: 1,
            ..area
        },
    );
}

#[test]
fn model_names_are_whole() {
    let app = crate::test_app();
    let shown = drawn(80, 40, |f| models(f, f.area(), &app, 0, false));
    for m in crate::models::catalog() {
        assert!(shown.contains(&format!(" {} ", m.label)), "{shown}");
    }
}

#[test]
fn models_fit_a_small_window() {
    let mut app = crate::test_app();
    app.note = "One download at a time".into();
    app.models = vec![crate::models::Installed {
        name: "my-own-model".into(),
        bytes: 1,
        files: vec![],
        path: "my-own-model.gguf".into(),
    }];
    let last = app.model_rows().len() - 1;
    for selected in [0, last] {
        let shown = drawn(80, 24, |f| models(f, f.area(), &app, selected, false));
        assert!(shown.contains("› "), "{shown}");
        assert!(shown.contains(&app.note), "{shown}");
        assert_eq!(shown.contains("my-own-model"), selected == last, "{shown}");
    }
}

/// A spinning globe made of braille dots: continents drift past as it turns.
fn globe(f: &mut Frame, area: Rect, turn: f32) {
    const W: usize = 12; // cells; each braille cell is 2x4 dots, so 24x24 dots: a circle
    const H: usize = 6;
    let r = 12.0f32;
    for cy in 0..H {
        for cx in 0..W {
            let (mut bits, mut land_dots) = (0u32, 0);
            let mut rim = false;
            for dy in 0..4 {
                for dx in 0..2 {
                    let x = ((cx * 2 + dx) as f32 + 0.5 - r) / r;
                    let y = ((cy * 4 + dy) as f32 + 0.5 - r) / r;
                    let d2 = x * x + y * y;
                    if d2 > 1.0 {
                        continue;
                    }
                    let lon = x.atan2((1.0 - d2).sqrt()) + turn;
                    let lat = y.asin();
                    let land = (2.0 * lon + 0.3).sin() * (3.0 * lat).cos()
                        + 0.6 * (5.0 * lon + 2.5 * lat).sin()
                        + 0.4 * (3.0 * lon - 4.0 * lat).cos()
                        > 0.45;
                    let edge = d2 > 0.86;
                    if land || edge {
                        bits |= [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]][dy][dx];
                        land_dots += land as u32;
                        rim |= edge;
                    }
                }
            }
            if bits == 0 {
                continue;
            }
            let ch = char::from_u32(0x2800 + bits).unwrap_or(' ');
            let color = if land_dots >= 2 {
                th().accent
            } else if rim {
                th().dim
            } else {
                mix(th().dim, th().accent, 0.5)
            };
            let (x, y) = (area.x + cx as u16, area.y + cy as u16);
            if x < area.right()
                && y < area.bottom()
                && let Some(cell) = f.buffer_mut().cell_mut((x, y))
            {
                cell.set_char(ch).set_fg(color);
            }
        }
    }
}

/// The web search animation. The globe turns while one source at a time is shown, with the
/// words read from it beaming in right underneath, newest brightest, older ones fading.
/// Finished sources become checkmarks. It shows the real text the model received.
fn browse(f: &mut Frame, area: Rect, b: &Browse) {
    let t = b.started.elapsed().as_secs_f32();
    let g = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: 12,
        height: 6,
    };
    globe(f, g, t * 1.3);
    let text = Rect {
        x: g.right() + 3,
        y: area.y,
        width: area.width.saturating_sub(g.width + 5),
        height: area.height,
    };
    let w = text.width as usize;
    let shown = b.shown();
    // The source on screen: the first still beaming, else one still being contacted.
    let current = b
        .sites
        .iter()
        .zip(&shown)
        .position(|(s, n)| s.words.is_empty() || *n < s.words.len());
    let spin = SPIN[(now_ms() / 90) as usize % SPIN.len()];
    let mut l: Vec<Line> = vec![
        Line::from(vec![
            "searching the web  ".fg(th().accent).bold(),
            fit(&format!("\"{}\"", b.query), w.saturating_sub(19)).fg(th().text),
        ]),
        Line::default(),
    ];
    match current.map(|i| (&b.sites[i], shown[i])) {
        None if b.sites.is_empty() => {
            l.push(Line::from(
                format!("{spin} looking for sources…").fg(th().dim),
            ));
        }
        None => l.push(Line::from(
            format!("{spin} read everything · writing the answer…").fg(th().dim),
        )),
        Some((site, n)) => {
            let host_w = site.host.width();
            l.push(Line::from(vec![
                "● ".fg(th().accent),
                site.host.clone().fg(th().accent).bold(),
                fit(&format!("  {}", site.title), w.saturating_sub(host_w + 2)).fg(th().dim),
            ]));
            if site.words.is_empty() {
                l.push(Line::from(format!("  {spin} connecting…").fg(th().dim)));
            } else {
                l.push(beam(&site.words[..n], w.saturating_sub(2)));
                let bar = 24usize.min(w.saturating_sub(16));
                let fill = n * bar / site.words.len();
                l.push(Line::from(vec![
                    "  ".into(),
                    "━".repeat(fill).fg(th().accent),
                    "─".repeat(bar - fill).fg(mix(th().dim, th().bg, 0.5)),
                    format!("  {n}/{} words", site.words.len()).fg(th().dim),
                ]));
            }
        }
    }
    // Finished sources, as a row of checkmarks.
    let done: Vec<&crate::Site> = b
        .sites
        .iter()
        .zip(&shown)
        .filter(|(s, n)| !s.words.is_empty() && **n == s.words.len())
        .map(|(s, _)| s)
        .collect();
    l.push(Line::default());
    let mut chips: Vec<Span> = vec![];
    let mut used = 0;
    for s in &done {
        // Titles tell pages of the same site apart; hosts are the fallback.
        let name = fit(
            if s.title.is_empty() {
                &s.host
            } else {
                &s.title
            },
            28,
        );
        let wid = name.width() + 4;
        if used + wid > w {
            chips.push("…".fg(th().dim));
            break;
        }
        used += wid;
        chips.push("✓ ".fg(th().accent));
        chips.push(format!("{name}  ").fg(th().dim));
    }
    l.push(Line::from(chips));
    f.render_widget(
        Paragraph::new(l),
        Rect {
            height: text.height.saturating_sub(1),
            ..text
        },
    );
    let read: usize = shown.iter().sum();
    let total = b.sites.iter().filter(|s| !s.words.is_empty()).count();
    let at = current.map_or(done.len(), |i| i + 1).min(b.sites.len());
    f.render_widget(
        Paragraph::new(
            format!("{read} words read · source {at} of {}", total.max(at)).fg(th().dim),
        ),
        Rect {
            y: text.bottom().saturating_sub(1),
            height: 1,
            ..text
        },
    );
}

/// The latest words read, on one line: the newest beams, the next few glow, older ones fade
/// and drop off the left edge.
fn beam(words: &[String], width: usize) -> Line<'static> {
    let mut row: Vec<Span> = vec![];
    let mut used = 2;
    for (age, word) in words.iter().rev().enumerate() {
        let wid = word.width() + 1;
        if used + wid > width {
            row.push("…".fg(mix(th().dim, th().bg, 0.4)));
            break;
        }
        used += wid;
        let span = match age {
            0 => word.clone().fg(th().text).bold(),
            1..=3 => word.clone().fg(th().accent),
            _ => word.clone().fg(mix(
                th().accent,
                th().dim,
                ((age - 3) as f32 / 9.0).min(1.0),
            )),
        };
        row.push(span);
        row.push(" ".into());
    }
    row.push("  ".into());
    row.reverse();
    Line::from(row)
}

#[test]
fn replies_show_no_markup() {
    let shown = |text: &str, width| {
        let mut lines = vec![];
        reply_lines(text, width, &mut lines);
        let lines: Vec<String> = lines.iter().map(Line::to_string).collect();
        lines.join("\n")
    };
    assert_eq!(
        shown("Run:\n```sh\n| a | b |\n|---|---|\n```\nDone.", 40),
        "Run:\n  | a | b |\n  |---|---|\nDone."
    );
    assert_eq!(
        shown(
            "See [the **book**](https://a.b/c), `[x](https://y)` or list[0](1).",
            80
        ),
        "See the book (https://a.b/c), [x](https://y) or list[0](1)."
    );
    let table = "| # | Used for |\n|---|:--:|\n| `a\\|b` | **films** and old photos |\n| c |\nEnd";
    assert_eq!(
        shown(table, 40),
        "#     Used for\n──────────────────────────\na|b   films and old photos\nc\nEnd"
    );
    assert_eq!(
        shown(table, 18),
        "#     Used for\n──────────────────\na|b   films and\n      old photos\nc\nEnd"
    );
}
