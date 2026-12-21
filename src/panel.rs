//! The routines panel (F3): what's scheduled, what ran, and approving new ones.
use anyhow::Result;
use crossterm::event::KeyCode as K;
use rusqlite::Connection;
use twyn::local::Endpoint;
use twyn::routines::{self, Proposal, Ticker};

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub pending: Option<(Proposal, tokio::sync::oneshot::Sender<bool>)>,
    selected: usize,
    ids: Vec<i64>,
    pub lines: String,
    pub alert: String,
    ticker: Ticker,
}
impl Panel {
    pub async fn tick(&mut self, db: &mut Connection, endpoint: Option<Endpoint>) -> Result<()> {
        if self.ticker.tick(db, endpoint).await? {
            self.alert = self.ticker.alert.clone();
        }
        if self.open {
            self.refresh(db)?
        }
        Ok(())
    }
    pub fn refresh(&mut self, db: &Connection) -> Result<()> {
        let rows = routines::list(db)?;
        self.ids = rows.iter().map(|r| r.id).collect();
        self.selected = self.selected.min(rows.len().saturating_sub(1));
        self.lines = String::new();
        if rows.is_empty() {
            self.lines
                .push_str("Ask Twyn: Check disk space every morning at 9.\n")
        }
        for (i, r) in rows
            .iter()
            .enumerate()
            .skip(self.selected.saturating_sub(2))
            .take(5)
        {
            self.lines += &format!(
                "{} {} · {} · {} · {}\n",
                if i == self.selected { "›" } else { " " },
                if r.paused { "paused" } else { &r.next },
                r.action,
                r.spec,
                r.label
            )
        }
        self.lines += "\nRecent activity\n";
        for (at, what) in routines::activity(db, 10)? {
            self.lines += &format!("{at}  {what}\n");
        }
        Ok(())
    }
    pub fn key(&mut self, db: &Connection, k: K) -> Result<()> {
        if self.pending.is_some() {
            if matches!(k, K::Esc | K::Char('y')) {
                let (p, reply) = self.pending.take().unwrap();
                let ok = routines::decide(db, &p, k != K::Esc).unwrap_or_else(|e| {
                    self.alert = e.to_string();
                    false
                });
                let _ = reply.send(ok);
            }
            return Ok(());
        }
        match k {
            K::Esc | K::F(3) => self.open = false,
            K::Up => self.selected = self.selected.saturating_sub(1),
            K::Down => self.selected += 1,
            K::Char(' ') | K::Delete => {
                if let Some(&id) = self.ids.get(self.selected) {
                    if k == K::Delete {
                        routines::delete(db, id)?;
                    } else {
                        routines::toggle(db, id)?;
                    }
                }
            }
            _ => {}
        }
        self.refresh(db)
    }
}
