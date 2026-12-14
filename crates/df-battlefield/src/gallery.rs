//! The effect gallery, a developer tool: every look of the effect library (`vfx`) played one after
//! another between two figures on the current level, so a look can be seen without a battle that
//! makes it. Each entry is a spell's, an attack's or a feature's own entry, played as the cue it
//! makes most (an area before a shot, a shot before a blow, a blow before a mark), with what the
//! library picks for it (its family and form). The page steps through them on a timer or by key
//! and can keep to one family; it plays each as an ordinary feed line, so the effect log records
//! it as any other.
use std::collections::BTreeSet;

use crate::vfx::{Entry, Form, VfxManifest};
use crate::wire::{AreaView, CoverView, CueKind, CueView, FeedLine, ShotView};

/// The page query key that opens the gallery (`?gallery=1`).
pub const GALLERY_PARAMETER: &str = "gallery";
/// How long each look plays before the next, in milliseconds.
pub const STEP_MS: f64 = 3200.0;
/// The feed line kind a gallery line carries.
pub const GALLERY_EVENT: &str = "gallery";
/// An area is this many squares round its middle.
const AREA_RADIUS_SQUARES: i32 = 2;
/// Which cue an entry is played as: the first of its forms in this order.
const KIND_ORDER: [CueKind; 9] = [
    CueKind::Area,
    CueKind::Ranged,
    CueKind::Melee,
    CueKind::Zone,
    CueKind::Teleport,
    CueKind::Summon,
    CueKind::Condition,
    CueKind::Target,
    CueKind::Caster,
];

/// Which table of the library an entry is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Spell,
    Attack,
    Feature,
}

impl Section {
    /// `spell`, `attack` or `feature`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Spell => "spell",
            Self::Attack => "attack",
            Self::Feature => "feature",
        }
    }
}

/// One look of the library.
#[derive(Debug, Clone, PartialEq)]
pub struct GalleryEntry {
    pub section: Section,
    pub id: String,
    /// The cue it is played as.
    pub kind: CueKind,
    /// What the library picks for that cue.
    pub family: String,
    pub form: Form,
}

impl GalleryEntry {
    /// The cue it is played as: its id in its section, nothing else named.
    pub fn cue(&self) -> CueView {
        let named = |section| (self.section == section).then(|| self.id.clone());
        CueView {
            kind: self.kind,
            spell: named(Section::Spell),
            attack: named(Section::Attack),
            damage_type: None,
            condition: None,
            from: None,
            to: None,
            thrown: false,
            heavy: false,
            feature: named(Section::Feature),
        }
    }

    /// Its feed line, number `seq`, from `actor` at `actor_square` to `target` at
    /// `target_square` on a grid `cols` by `rows`: a hit, an area round the target, a
    /// teleport or a summoning onto the target's square.
    pub fn line(
        &self,
        seq: u64,
        (actor, actor_square): (&str, [u16; 2]),
        (target, target_square): (&str, [u16; 2]),
        (cols, rows): (u16, u16),
    ) -> FeedLine {
        let mut cue = self.cue();
        if matches!(self.kind, CueKind::Teleport | CueKind::Summon) {
            cue.from = Some(actor_square);
            cue.to = Some(target_square);
        }
        let area = matches!(self.kind, CueKind::Area | CueKind::Zone).then(|| AreaView {
            shape: "sphere".to_owned(),
            origin: target_square,
            origin_h_m: 0.0,
            size_ft: 10,
            squares: squares_round(target_square, cols, rows),
            damage_type: None,
        });
        let aimed = !matches!(self.kind, CueKind::Area | CueKind::Zone | CueKind::Caster);
        FeedLine {
            seq,
            kind: GALLERY_EVENT.to_owned(),
            text: self.caption(),
            actor: Some(actor.to_owned()),
            target: aimed.then(|| target.to_owned()),
            path: Vec::new(),
            shots: if aimed {
                vec![ShotView {
                    target: target.to_owned(),
                    cover: CoverView::None,
                    hit: Some(true),
                    critical: false,
                }]
            } else {
                Vec::new()
            },
            area,
            cue: Some(cue),
            motions: Vec::new(),
        }
    }

    /// What the gallery's caption says of it.
    pub fn caption(&self) -> String {
        format!(
            "{} {}: {} as {}, {} family",
            self.section.key(),
            self.id,
            self.kind.key(),
            self.form.key(),
            self.family
        )
    }
}

/// Every look of `manifest`: its spells, then its attacks, then its features, each by id.
pub fn entries(manifest: &VfxManifest) -> Vec<GalleryEntry> {
    let tables = [
        (Section::Spell, &manifest.spells),
        (Section::Attack, &manifest.attacks),
        (Section::Feature, &manifest.features),
    ];
    tables
        .into_iter()
        .flat_map(|(section, table)| {
            table
                .iter()
                .map(move |(id, entry)| entry_of(manifest, section, id, entry))
        })
        .collect()
}

fn entry_of(manifest: &VfxManifest, section: Section, id: &str, entry: &Entry) -> GalleryEntry {
    let kind = KIND_ORDER
        .into_iter()
        .find(|kind| entry.forms.contains_key(kind.key()))
        .unwrap_or(CueKind::Target);
    let mut shown = GalleryEntry {
        section,
        id: id.to_owned(),
        kind,
        family: String::new(),
        form: Form::Glow,
    };
    let area = matches!(kind, CueKind::Area | CueKind::Zone).then_some("sphere");
    let look = manifest.look(&shown.cue(), area);
    shown.family = look.family;
    shown.form = look.form;
    shown
}

/// The squares within `AREA_RADIUS_SQUARES` of `middle` on a grid `cols` by `rows`.
fn squares_round(middle: [u16; 2], cols: u16, rows: u16) -> Vec<[u16; 2]> {
    let radius = AREA_RADIUS_SQUARES;
    let mut squares = Vec::new();
    for row in -radius..=radius {
        for col in -radius..=radius {
            if col * col + row * row > radius * radius {
                continue;
            }
            let (Ok(col), Ok(row)) = (
                u16::try_from(i32::from(middle[0]) + col),
                u16::try_from(i32::from(middle[1]) + row),
            ) else {
                continue;
            };
            if col < cols && row < rows {
                squares.push([col, row]);
            }
        }
    }
    squares
}

/// Where the gallery stands: the looks, the one showing, the family it keeps to and when the
/// next is due.
#[derive(Debug, Clone)]
pub struct Gallery {
    entries: Vec<GalleryEntry>,
    index: usize,
    family: Option<String>,
    due_ms: f64,
}

impl Gallery {
    /// A gallery of `entries` whose first look is due at once.
    pub fn new(entries: Vec<GalleryEntry>) -> Self {
        Self {
            entries,
            index: 0,
            family: None,
            due_ms: f64::NEG_INFINITY,
        }
    }

    /// The look to play at `now_ms`, when one is due (each `STEP_MS` after the last); the one
    /// after it comes next.
    pub fn due(&mut self, now_ms: f64) -> Option<(GalleryEntry, usize, usize)> {
        if now_ms < self.due_ms {
            return None;
        }
        let shown = self.shown();
        let (position, count) = (
            shown.iter().position(|index| *index == self.index)?,
            shown.len(),
        );
        let entry = self.entries[self.index].clone();
        self.due_ms = now_ms + STEP_MS;
        self.index = shown[(position + 1) % count];
        Some((entry, position + 1, count))
    }

    /// Steps `by` looks on (back when negative) from the one last played, due at once.
    pub fn step(&mut self, by: isize) {
        let shown = self.shown();
        let Some(position) = shown.iter().position(|index| *index == self.index) else {
            return;
        };
        // `index` is already the one after the last played.
        let count = shown.len() as isize;
        let next = (position as isize - 1 + by).rem_euclid(count);
        self.index = shown[next as usize];
        self.due_ms = f64::NEG_INFINITY;
    }

    /// Keeps to the next family (by name, then all of them again), from its first look.
    pub fn next_family(&mut self) {
        let families: BTreeSet<&str> = self
            .entries
            .iter()
            .map(|entry| entry.family.as_str())
            .collect();
        let after = match &self.family {
            None => families.iter().next(),
            Some(family) => families
                .range::<str, _>((
                    std::ops::Bound::Excluded(family.as_str()),
                    std::ops::Bound::Unbounded,
                ))
                .next(),
        };
        self.family = after.map(|family| (*family).to_owned());
        self.index = self.shown().first().copied().unwrap_or(0);
        self.due_ms = f64::NEG_INFINITY;
    }

    /// The family it keeps to, when it keeps to one.
    pub fn family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    /// The indices of the looks it shows, in order.
    fn shown(&self) -> Vec<usize> {
        let shown: Vec<usize> = (0..self.entries.len())
            .filter(|index| {
                self.family
                    .as_deref()
                    .is_none_or(|family| self.entries[*index].family == family)
            })
            .collect();
        if shown.is_empty() {
            (0..self.entries.len()).collect()
        } else {
            shown
        }
    }
}
