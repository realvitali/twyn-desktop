//! Settings (your twyn's name, model, theme, your Me page, What's new, and the danger zone)
//! and the Me page editor. Everything they change lives on this computer.
use crate::{
    App, changelog, models, persona,
    ui::{self, centered, frost, th},
};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers};
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use tui_textarea::TextArea;

#[derive(Default)]
pub struct State {
    pub lock_confirm: Option<bool>,
    pub selected: usize,
    pub auto_check: Option<bool>,
    /// Renaming your twyn: the name being typed.
    pub renaming: Option<String>,
    /// Factory reset asked for: what has been typed to confirm.
    pub confirm: Option<String>,
    pub note: String,
    /// Reading What's new: how many lines it is scrolled down.
    pub whats_new: Option<u16>,
    /// The furthest What's new can scroll at the last drawn size.
    whats_new_max: std::cell::Cell<u16>,
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Research,
    Lockdown,
    AutoMode,
    Name,
    Model,
    Theme,
    Me,
    WhatsNew,
    AutoUpdate,
    Update,
    Feedback,
    Report,
    Reset,
}
const ROWS: [Row; 13] = [
    Row::Lockdown,
    Row::Name,
    Row::Model,
    Row::AutoMode,
    Row::Research,
    Row::Theme,
    Row::Me,
    Row::WhatsNew,
    Row::AutoUpdate,
    Row::Update,
    Row::Feedback,
    Row::Report,
    Row::Reset,
];
const CONFIRM_WORD: &str = "RESET";

/// What a key press in Settings asks the app to do.
pub enum Action {
    Research(bool),
    Replay,
    Lockdown(bool),
    AutoMode(&'static str),
    None,
    Home,
    Models,
    Me,
    Theme(&'static str),
    /// Turn automatic update checks on or off.
    AutoUpdate,
    /// Check for a new version, or install the one found.
    Update,
    /// Open a ready-to-send feedback email to the project.
    Feedback,
    /// Save and copy a problem report for the developer.
    Report,
    FactoryReset,
}

#[test]
fn lockdown_needs_explicit_confirmation_in_both_directions() {
    for on in [false, true] {
        let mut state = State {
            lock_confirm: Some(on),
            ..Default::default()
        };
        assert!(matches!(key(&mut state, "", K::Enter), Action::None));
        assert!(matches!(key(&mut state, "", K::Esc), Action::None));
        assert_eq!(state.lock_confirm, None);
        state.lock_confirm = Some(on);
        assert!(
            matches!(key(&mut state, "", K::Char('y')), Action::Lockdown(value) if value == on)
        );
        assert_eq!(state.lock_confirm, None);
    }
}

pub fn key(s: &mut State, model: &str, code: K) -> Action {
    if let Some(on) = s.lock_confirm {
        match code {
            K::Esc | K::Char('n') => s.lock_confirm = None,
            K::Char('y' | 'Y') => {
                s.lock_confirm = None;
                return Action::Lockdown(on);
            }
            _ => {}
        }
        return Action::None;
    }
    if let Some(checked) = s.auto_check {
        match code {
            K::Esc => s.auto_check = None,
            K::Char(' ') => s.auto_check = Some(!checked),
            K::Enter if checked => {
                s.auto_check = None;
                return Action::AutoMode(if crate::tools::auto() {
                    "unsafe"
                } else {
                    "auto"
                });
            }
            _ => (),
        }
        return Action::None;
    }
    if let Some(offset) = &mut s.whats_new {
        let max = s.whats_new_max.get();
        let page = 10;
        // The terminal may have grown since it was scrolled.
        *offset = (*offset).min(max);
        match code {
            K::Char('r') if !twyn::tour::SCENES.is_empty() => return Action::Replay,
            K::Esc | K::Backspace | K::Left => s.whats_new = None,
            K::Up => *offset = offset.saturating_sub(1),
            K::Down => *offset = offset.saturating_add(1).min(max),
            K::PageUp => *offset = offset.saturating_sub(page),
            K::PageDown | K::Char(' ') => *offset = offset.saturating_add(page).min(max),
            K::Home => *offset = 0,
            K::End => *offset = max,
            _ => {}
        }
        return Action::None;
    }
    if let Some(typed) = &mut s.confirm {
        match code {
            K::Esc => s.confirm = None,
            K::Backspace => {
                typed.pop();
            }
            K::Enter if typed.trim() == CONFIRM_WORD => {
                s.confirm = None;
                return Action::FactoryReset;
            }
            K::Char(c) if typed.len() < 12 => typed.push(c.to_ascii_uppercase()),
            _ => {}
        }
        return Action::None;
    }
    if let Some(name) = &mut s.renaming {
        match code {
            K::Esc => s.renaming = None,
            K::Backspace => {
                name.pop();
            }
            K::Enter if !name.trim().is_empty() => {
                s.note = match persona::set_name(model, name) {
                    Ok(()) => format!("Your twyn is now {}", name.trim()),
                    Err(e) => format!("Couldn't save the name: {e}"),
                };
                s.renaming = None;
            }
            K::Char(c) if !c.is_control() && name.chars().count() < 24 => name.push(c),
            _ => {}
        }
        return Action::None;
    }
    s.note.clear();
    let row = ROWS[s.selected.min(ROWS.len() - 1)];
    if twyn::lockdown::enabled()
        && matches!(
            row,
            Row::Research | Row::AutoMode | Row::AutoUpdate | Row::Update | Row::Feedback
        )
        && matches!(code, K::Left | K::Right | K::Enter | K::Char(' '))
    {
        s.note = "Unavailable in Lockdown".into();
        return Action::None;
    }
    let cycle = |step: isize| {
        let now = ui::THEMES
            .iter()
            .position(|t| t.name == ui::theme_name())
            .unwrap_or(0) as isize;
        let n = ui::THEMES.len() as isize;
        Action::Theme(ui::THEMES[((now + step).rem_euclid(n)) as usize].name)
    };
    match code {
        K::Esc => Action::Home,
        K::Char('s' | 'S') if row == Row::AutoMode && !twyn::lockdown::enabled() => {
            Action::AutoMode("safe")
        }
        K::Up => {
            s.selected = s.selected.saturating_sub(1);
            Action::None
        }
        K::Down => {
            s.selected = (s.selected + 1).min(ROWS.len() - 1);
            Action::None
        }
        K::Left if row == Row::Theme => cycle(-1),
        K::Left | K::Right | K::Char(' ') if row == Row::Research => {
            Action::Research(code != K::Left)
        }
        K::Right if row == Row::Theme => cycle(1),
        K::Char(' ') if row == Row::Lockdown => {
            s.lock_confirm = Some(!twyn::lockdown::enabled());
            Action::None
        }
        K::Left | K::Right | K::Char(' ') if row == Row::AutoUpdate => Action::AutoUpdate,
        K::Enter => match row {
            Row::Research => Action::Research(true),
            Row::Lockdown => {
                s.lock_confirm = Some(!twyn::lockdown::enabled());
                Action::None
            }
            Row::Name => {
                s.renaming = Some(persona::name(model).unwrap_or_default());
                Action::None
            }
            Row::Model => Action::Models,
            Row::AutoMode if crate::tools::permission_mode() == "unsafe" => {
                Action::AutoMode("safe")
            }
            Row::AutoMode => {
                s.auto_check = Some(false);
                Action::None
            }
            Row::Theme => cycle(1),
            Row::Me => Action::Me,
            Row::WhatsNew => {
                s.whats_new = Some(0);
                Action::None
            }
            Row::AutoUpdate => Action::AutoUpdate,
            Row::Update => Action::Update,
            Row::Feedback => Action::Feedback,
            Row::Report => Action::Report,
            Row::Reset => {
                s.confirm = Some(String::new());
                Action::None
            }
        },
        _ => Action::None,
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let s = &app.settings;
    if let Some(offset) = s.whats_new {
        draw_whats_new(f, area, s, offset);
        return;
    }
    let col = centered(area, 64);
    if let Some(on) = s.lock_confirm {
        let message = if on {
            "Turn on Lockdown?\n\nLocal models and the Worldpapers HUD stay available. Cloud models, network servers, web search, updates, file and shell tools and routines will pause. Only use local servers you trust to stay offline."
        } else {
            "Turn off Lockdown?\n\nTwyn can connect to the network again. Saved tools, routines and automatic update preferences will resume."
        };
        f.render_widget(Paragraph::new(format!("{message}\n\nThis applies to both apps and stops current work.\n\nY confirm · Esc cancel")).wrap(Wrap { trim: true }).fg(th().text), col);
        return;
    }
    let model_label = models::catalog()
        .into_iter()
        .find(|m| m.id == app.model)
        .map_or(app.model.clone(), |m| format!("{} · {}", m.title, m.label));
    let name = persona::name(&app.model).unwrap_or_else(|| "Twyn".into());
    let value = |row: Row| -> String {
        match row {
            Row::Lockdown if app.locked => "on · local models only".into(),
            Row::Lockdown => "off · Enter to go offline".into(),
            Row::Research | Row::AutoMode | Row::AutoUpdate | Row::Update | Row::Feedback
                if app.locked =>
            {
                "paused in Lockdown".into()
            }
            Row::Name => match &s.renaming {
                Some(typed) => format!("{typed}▍"),
                None => name.clone(),
            },
            Row::Model => model_label.clone(),
            Row::AutoMode => match crate::tools::permission_mode() {
                "unsafe" => "Unsafe · Enter for Safe",
                "auto" => "Auto · Enter for Unsafe, S for Safe",
                _ => "Safe · Enter for Auto",
            }
            .into(),
            Row::Theme => format!("‹ {} ›", ui::theme_name()),
            Row::Research => match twyn::research::current() {
                twyn::research::Depth::Quick => "‹ Quick › · search results",
                twyn::research::Depth::Standard => "‹ Standard › · up to 2 pages",
                twyn::research::Depth::Deep => "‹ Deep › · up to 20 searches, 30 auto reads",
            }
            .into(),
            Row::Me => "your name, interests, what your twyns know".into(),
            Row::WhatsNew => format!("version {} · release notes", changelog::VERSION),
            Row::AutoUpdate => {
                if app.auto_update {
                    "‹ on › · looks for a new version once a day".into()
                } else {
                    "‹ off › · only when you check below".into()
                }
            }
            Row::Update => update_value(&app.updates),
            Row::Feedback => "tell us what broke or what you'd like".into(),
            Row::Report => "for when something goes wrong: no chats included".into(),
            Row::Reset => "erase everything and start fresh".into(),
        }
    };
    let label = |row: Row| match row {
        Row::Lockdown => "Lockdown",
        Row::Name => "Your twyn's name",
        Row::Model => "Model",
        Row::AutoMode => "Permissions",
        Row::Theme => "Theme",
        Row::Research => "Web research",
        Row::Me => "Me",
        Row::WhatsNew => "What's new",
        Row::AutoUpdate => "Check automatically",
        Row::Update => "Update",
        Row::Feedback => "Send feedback",
        Row::Report => "Send a problem report",
        Row::Reset => "Factory reset Twyn",
    };
    let mut lines = vec![
        Line::from(vec![
            "◈ ".fg(th().accent).bold(),
            "Settings".fg(th().text).bold(),
        ]),
        Line::default(),
    ];
    for (i, row) in ROWS.iter().enumerate() {
        if *row == Row::Reset {
            lines.push(Line::default());
            lines.push(Line::from("Danger zone".fg(th().bad).bold()));
        }
        let on = i == s.selected;
        let danger = *row == Row::Reset;
        let tc = match (on, danger) {
            (_, true) => th().bad,
            (true, _) => th().accent,
            _ => th().text,
        };
        let left = format!("{}{:<22}", if on { "› " } else { "  " }, label(*row));
        let room = (col.width as usize).saturating_sub(left.len() + 2);
        lines.push(Line::from(vec![
            left.fg(tc).bold(),
            ui::fit(&value(*row), room).fg(if on { th().text } else { th().dim }),
        ]));
    }
    lines.push(Line::default());
    if !s.note.is_empty() {
        lines.push(Line::from(s.note.clone().fg(th().accent)));
    }
    let h = lines.len() as u16;
    let r = Rect {
        y: area.y + area.height.saturating_sub(h + 2) / 2,
        height: h.min(area.height),
        ..col
    };
    f.render_widget(Paragraph::new(lines), r);
    let hint = if s.renaming.is_some() {
        "type a name · Enter save · Esc cancel"
    } else {
        match ROWS[s.selected.min(ROWS.len() - 1)] {
            Row::Theme => "↑↓ choose · ←→ change theme · Esc home",
            Row::Research => "↑↓ choose · ←→ research depth · Esc home",
            Row::AutoUpdate => "↑↓ choose · Enter turn on or off · Esc home",
            _ => "↑↓ choose · Enter open · Esc home",
        }
    };
    hint_line(f, area, hint);
    if let Some(checked) = s.auto_check {
        let mark = if checked { "x" } else { " " };
        let warning = crate::tools::auto_warning(&app.model);
        let label = if crate::tools::auto() {
            "Unsafe: allow permanent single-file deletion on Unix"
        } else {
            "Auto: allow common commands and file writes"
        };
        let text = format!(
            "{label}?\n{warning}\n\n[{mark}] I accept the risk of data loss.\n\nSpace check · Enter turn on · Esc cancel"
        );
        f.render_widget(Clear, col);
        f.render_widget(
            Paragraph::new(text).wrap(Wrap { trim: true }).fg(th().bad),
            col,
        );
    }
    if let Some(typed) = &s.confirm {
        confirm_card(f, area, typed);
    }
}

/// The Update row: where looking for and installing a new version stands.
fn update_value(u: &crate::Updates) -> String {
    use crate::Updates as U;
    match u {
        U::Idle => format!("version {} · Enter to check now", changelog::VERSION),
        U::Checking { .. } => "checking…".into(),
        U::UpToDate => format!("{} is the newest version", changelog::VERSION),
        U::Available(r) if r.installable() => format!("{} is out · Enter to install", r.version),
        U::Available(r) if crate::update::self_updating() => {
            format!("{} is out · download it from the releases page", r.version)
        }
        U::Available(r) => format!("{} is out · update your copy from source", r.version),
        U::Installing {
            version, percent, ..
        } => match percent {
            Some(p) => format!("downloading {version} · {p}%"),
            None => format!("getting {version}…"),
        },
        U::Installed(v) => format!("{v} installed · restart Twyn to use it"),
        U::Failed(e) => format!("couldn't update: {e} · Enter to try again"),
    }
}

/// Settings → What's new: the built-in changelog, scrollable, newest release first.
fn draw_whats_new(f: &mut Frame, area: Rect, s: &State, offset: u16) {
    let col = centered(area, 72);
    let mut lines = vec![];
    // The file's own "# Changelog" title is replaced by this page's heading.
    for l in changelog::CHANGELOG
        .lines()
        .filter(|l| !l.starts_with("# "))
    {
        lines.push(if let Some(h) = l.strip_prefix("## ") {
            Line::from(h.to_string().fg(th().accent).bold())
        } else if let Some(item) = l.strip_prefix("- ") {
            Line::from(vec!["• ".fg(th().accent), item.to_string().fg(th().text)])
        } else {
            Line::from(l.to_string().fg(th().text))
        });
    }
    let head = Rect {
        y: area.y + 1,
        height: 1.min(area.height),
        ..col
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            "◈ ".fg(th().accent).bold(),
            "What's new".fg(th().text).bold(),
            format!("  ·  version {}", changelog::VERSION).fg(th().dim),
            if twyn::tour::SCENES.is_empty() {
                ""
            } else {
                "  ·  r replay tour"
            }
            .fg(th().accent),
        ])),
        head,
    );
    // Between the heading and the key hints on the last line.
    let body = Rect {
        y: area.y + 3,
        height: area.height.saturating_sub(5),
        ..col
    };
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let max = text
        .line_count(body.width)
        .saturating_sub(body.height as usize)
        .min(u16::MAX as usize) as u16;
    s.whats_new_max.set(max);
    if body.height > 0 {
        f.render_widget(text.scroll((offset.min(max), 0)), body);
    }
    let hint = if max > 0 {
        "↑↓ scroll · PgUp PgDn page · Esc back to Settings"
    } else {
        "Esc back to Settings"
    };
    hint_line(f, area, hint);
}

/// The last step before erasing everything: say exactly what goes, and make it deliberate.
fn confirm_card(f: &mut Frame, area: Rect, typed: &str) {
    let w = centered(area, 60);
    let r = Rect {
        y: area.y + area.height.saturating_sub(12) / 2,
        height: 11.min(area.height),
        ..w
    };
    f.render_widget(Clear, r);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(th().bad))
        .title(" Factory reset ".fg(th().bad).bold())
        .bg(th().raised);
    let ready = typed.trim() == CONFIRM_WORD;
    let text = vec![
        Line::from("This erases everything Twyn keeps on this computer:".fg(th().text)),
        Line::from(
            "all chats, downloaded models, your twyns, your Me page and settings.".fg(th().text),
        ),
        Line::from(
            "Twyn starts over like the very first time. Nothing outside Twyn is touched."
                .fg(th().dim),
        ),
        Line::default(),
        Line::from(vec![
            format!("Type {CONFIRM_WORD} to confirm:  ").fg(th().text),
            typed
                .to_string()
                .fg(if ready { th().bad } else { th().text })
                .bold(),
            "▍".fg(th().bad),
        ]),
        Line::default(),
        Line::from(
            if ready {
                "Enter erase everything · Esc cancel"
            } else {
                "Esc cancel"
            }
            .fg(th().dim),
        ),
    ];
    f.render_widget(
        Paragraph::new(text).wrap(Wrap { trim: true }).block(block),
        r,
    );
    frost(f, r, th().bad);
}

/// Open the Me page editor on the saved page.
pub fn open_me() -> TextArea<'static> {
    let mut t = TextArea::from(persona::me().lines().map(String::from).collect::<Vec<_>>());
    t.set_cursor_line_style(Style::new());
    t
}

/// Keys for the Me page. Returns true when the user is done (saved and leaving).
pub fn me_key(t: &mut TextArea<'static>, k: KeyEvent) -> std::io::Result<bool> {
    let save = || persona::save_me(&(t.lines().join("\n") + "\n"));
    match k.code {
        K::Esc => {
            save()?;
            Ok(true)
        }
        K::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => {
            save()?;
            Ok(false)
        }
        _ => {
            t.input(k);
            Ok(false)
        }
    }
}

pub fn draw_me(f: &mut Frame, area: Rect, app: &App) {
    let Some(t) = &app.me else { return };
    let col = centered(area, 72);
    let [head, _, body, _, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(1),
        Constraint::Length(2),
    ])
    .areas(Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(2),
        ..col
    });
    f.render_widget(
        Paragraph::new(Line::from(vec![
            "◈ ".fg(th().accent).bold(),
            "Me".fg(th().text).bold(),
        ])),
        head,
    );
    let mut t = t.clone();
    t.set_block(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(th().accent))
            .bg(th().raised),
    );
    t.set_style(Style::new().fg(th().text).bg(th().raised));
    t.set_cursor_style(Style::new().bg(th().accent));
    f.render_widget(&t, body);
    frost(f, body, th().accent);
    f.render_widget(
        Paragraph::new(
            "Everything here stays on this computer. Your twyns read it so they know you, \
             and add what they learn as you talk."
                .fg(th().dim),
        )
        .wrap(Wrap { trim: true }),
        foot,
    );
    hint_line(f, area, "type to edit · ^S save · Esc save and go back");
}

fn hint_line(f: &mut Frame, area: Rect, hint: &str) {
    f.render_widget(
        Paragraph::new(hint.fg(th().dim)).centered(),
        Rect {
            y: area.bottom().saturating_sub(1),
            height: 1,
            ..area
        },
    );
}
