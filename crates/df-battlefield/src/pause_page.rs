//! The pause screen on the page (`pause` decides what it tells and when it shows): over the
//! stilled battle, a large "Paused" with the place, the round and whose turn it is; the party on
//! a brass-edged plinth, each hero in an arched portrait with its class, hit points and
//! conditions; the foes still standing in a quieter row; and the keys that resume, restart and
//! move the replay. While a dice moment shows, the screen rises clear of the tray so its outcome
//! stays in sight. Text is set as text, never as markup; the look is in `static/index.html`.
use web_sys::{Document, HtmlElement};

use crate::hud::{element, health_of, key_row, text_child, words};
use crate::pause::{PauseFigure, PauseSummary, Standing, StateChip};
use crate::sprites::SpriteManifest;
use crate::turn_order_page::paint_portrait;
use crate::wire::Side;

/// The pause screen's element and the summary it shows.
pub struct PausePage {
    document: Document,
    root: HtmlElement,
    sprites: Option<SpriteManifest>,
    shown: Option<PauseSummary>,
}

impl PausePage {
    /// The screen, hidden, added to `document`'s body.
    pub fn new(document: &Document) -> Option<Self> {
        let root = element(document, "section", "pause-screen")?;
        let _ = root.set_attribute("aria-live", "polite");
        let _ = root.set_attribute("hidden", "");
        document.body()?.append_child(&root).ok()?;
        Some(Self {
            document: document.clone(),
            root,
            sprites: None,
            shown: None,
        })
    }

    /// Takes the figures' art, for the portraits.
    pub fn set_art(&mut self, sprites: SpriteManifest) {
        self.sprites = Some(sprites);
        self.shown = None;
    }

    /// Shows `level` (0 hidden to 1 whole) of the screen, telling `summary`; rebuilt only when it
    /// changed.
    pub fn show(&mut self, summary: &PauseSummary, level: f32) {
        let body = self.document.body();
        if level <= 0.0 {
            let _ = self.root.set_attribute("hidden", "");
            if let Some(body) = &body {
                let _ = body.class_list().remove_1("battle-paused");
            }
            return;
        }
        let _ = self.root.remove_attribute("hidden");
        if let Some(body) = &body {
            let _ = body.class_list().add_1("battle-paused");
        }
        let _ = self
            .root
            .style()
            .set_property("--pause-level", &format!("{level:.3}"));
        if self.shown.as_ref() != Some(summary) {
            self.root.set_text_content(None);
            // A refused element leaves the screen a part short.
            let _ = self.fill(summary);
            self.shown = Some(summary.clone());
        }
    }

    fn fill(&self, summary: &PauseSummary) -> Option<()> {
        let document = &self.document;
        let head = element(document, "header", "pause-head")?;
        // An ended battle tells its outcome and how long it ran, not a turn.
        let title = match (summary.over, summary.winner) {
            (false, _) => "Paused",
            (true, Some(Side::Heroes)) => "Victory",
            (true, Some(Side::Enemies)) => "Defeat",
            (true, None) => "The battle is over",
        };
        text_child(document, &head, "h1", "pause-title", title)?;
        text_child(document, &head, "p", "pause-place", &summary.place)?;
        let turn = match (&summary.turn, summary.round) {
            (_, 1) if summary.over => "1 round fought".to_owned(),
            (_, round) if summary.over => format!("{round} rounds fought"),
            (Some(name), round) if round > 0 => format!("Round {round}, {name}\u{2019}s turn"),
            (Some(name), _) => format!("{name}\u{2019}s turn"),
            (None, round) if round > 0 => format!("Round {round}"),
            (None, _) => String::new(),
        };
        text_child(document, &head, "p", "pause-turn", &turn)?;
        self.root.append_child(&head).ok()?;
        let party = element(document, "div", "pause-party")?;
        for hero in &summary.heroes {
            let column = self.hero(hero)?;
            party.append_child(&column).ok()?;
        }
        self.root.append_child(&party).ok()?;
        if !summary.foes.is_empty() {
            let foes = element(document, "div", "pause-foes")?;
            let lead = match summary.foes.len() {
                1 => "One foe still stands",
                _ => "Foes still standing",
            };
            text_child(document, &foes, "span", "pause-foes-lead", lead)?;
            for foe in &summary.foes {
                let item = self.foe(foe)?;
                foes.append_child(&item).ok()?;
            }
            self.root.append_child(&foes).ok()?;
        }
        let keys = element(document, "div", "pause-keys")?;
        key_row(document, &keys, "Space", "Resume")?;
        key_row(document, &keys, "R", "Restart")?;
        key_row(document, &keys, "[ ]", "Turn back or on")?;
        key_row(document, &keys, "Shift End", "Live")?;
        self.root.append_child(&keys).ok()?;
        Some(())
    }

    /// A hero's column: its arched portrait, name, class, hit points and conditions.
    fn hero(&self, hero: &PauseFigure) -> Option<HtmlElement> {
        let document = &self.document;
        let column = element(document, "div", &format!("pause-hero {}", standing(hero)))?;
        let portrait = element(document, "div", "pause-portrait")?;
        paint_portrait(
            &portrait,
            self.sprites.as_ref(),
            &hero.id,
            &hero.kind,
            hero.size,
            hero.portrait_url.as_deref(),
        );
        column.append_child(&portrait).ok()?;
        text_child(document, &column, "div", "pause-name", &hero.name)?;
        text_child(document, &column, "div", "pause-kind", &words(&hero.kind))?;
        let health = self.health(hero)?;
        column.append_child(&health).ok()?;
        // One chip, its most severe state.
        let chip = hero.state_chip().map(|chip| match chip {
            StateChip::Dead => "dead".to_owned(),
            StateChip::Down(Some((passed, failed))) => format!("down, saves {passed}/{failed}"),
            StateChip::Down(None) => "down".to_owned(),
            StateChip::Condition(key) => words(&key),
        });
        if let Some(chip) = chip {
            let row = element(document, "div", "pause-chips")?;
            text_child(document, &row, "span", "pause-chip", &chip)?;
            column.append_child(&row).ok()?;
        }
        Some(column)
    }

    /// A foe still standing: a small portrait, its name and its hit points.
    fn foe(&self, foe: &PauseFigure) -> Option<HtmlElement> {
        let document = &self.document;
        let item = element(document, "div", "pause-foe")?;
        let portrait = element(document, "div", "pause-medal")?;
        paint_portrait(
            &portrait,
            self.sprites.as_ref(),
            &foe.id,
            &foe.kind,
            foe.size,
            foe.portrait_url.as_deref(),
        );
        item.append_child(&portrait).ok()?;
        let text = element(document, "div", "pause-foe-text")?;
        text_child(document, &text, "div", "pause-foe-name", &foe.name)?;
        let health = self.health(foe)?;
        text.append_child(&health).ok()?;
        item.append_child(&text).ok()?;
        Some(item)
    }

    /// Hit points as the name plate shows them: the numbers and a bar coloured by how hurt.
    fn health(&self, figure: &PauseFigure) -> Option<HtmlElement> {
        let document = &self.document;
        let block = element(document, "div", "pause-health")?;
        let mut points = format!("{} / {}", figure.hit_points.max(0), figure.maximum);
        if figure.temporary > 0 {
            points.push_str(&format!(" +{}", figure.temporary));
        }
        text_child(document, &block, "span", "pause-hp", &points)?;
        let (share, health) = health_of(figure.hit_points, figure.maximum);
        let bar = element(document, "div", "pause-bar")?;
        let fill = element(document, "div", &format!("pause-fill {health}"))?;
        fill.style()
            .set_property("width", &format!("{:.1}%", share * 100.0))
            .ok()?;
        bar.append_child(&fill).ok()?;
        block.append_child(&bar).ok()?;
        let _ = block.set_attribute(
            "data-side",
            match figure.side {
                Side::Heroes => "heroes",
                Side::Enemies => "enemies",
            },
        );
        Some(block)
    }
}

/// The class of how `figure` stands.
fn standing(figure: &PauseFigure) -> &'static str {
    match figure.standing {
        Standing::Up => "up",
        Standing::Down => "down",
        Standing::Dead => "dead",
    }
}
