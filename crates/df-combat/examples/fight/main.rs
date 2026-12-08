//! Runs one fight in the tactical combat engine and prints it turn by turn, so the engine can be
//! watched without the live game. Every rule, number and outcome comes from `df_rules::tactical`;
//! both sides act through `df_combat::tactical::propose_latest`. This file only sets the fight up,
//! supplies seeded d20/damage faces when the engine asks for a draw, and prints what it returns.
//!
//! `cargo run -p df-combat --example fight -- --heroes 2 --level 3 --monsters goblin,goblin,wolf
//! --seed 7 --grid 12x12 --max-rounds 50 --map --cover --html fight.html`; `--list` prints the
//! supported builds and monster kinds. `--html` also writes the same fight as one self-contained
//! page (inline CSS, no script).
mod html;

use df_combat::tactical::propose_latest;
use df_model::checkpoint::{ActualDraw, ResolutionId, RuleReference, WindowId};
use df_rules::local_journey::{CreationRules, validate_character};
use df_rules::tactical::{
    Action, AttackSummary, Battle, BattleMap, BattleSceneData, Cell, Combatant, CombatantSpec,
    Cover, CreatureKind, DeathSaveResult, DrawBinding, GridData, LayoutData, ObstacleData,
    PendingReaction, Resolution, RuleError, Side, SpawnData, begin, resolve, validate_archer,
};
use df_types::{OperationId, RevisionLabel};
use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: cargo run -p df-combat --example fight -- [--heroes N|fighter,archer] \
[--level 1-5] [--monsters goblin,wolf,...] [--seed N] [--grid COLSxROWS] [--max-rounds N] [--map] \
[--cover] [--html PATH] [--list]";
/// Actions one round may take before the run stops as stalled; a real round takes far fewer.
const MAXIMUM_ACTIONS_PER_ROUND: u32 = 1000;
const LAYOUT_ID: &str = "fight";
const FIRST_MONSTER_ID: u32 = 100;
/// Ammunition each monster carries; stat blocks leave the count to the encounter.
const MONSTER_AMMUNITION: u16 = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HeroBuild {
    Fighter,
    Archer,
}
impl HeroBuild {
    const ALL: [Self; 2] = [Self::Fighter, Self::Archer];
    fn key(self) -> &'static str {
        match self {
            Self::Fighter => "fighter",
            Self::Archer => "archer",
        }
    }
    fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|build| build.key() == text)
    }
    fn summary(self) -> &'static str {
        match self {
            Self::Fighter => {
                "Dwarf Fighter (Champion from 3), Greatsword/Flail/Javelin melee build"
            }
            Self::Archer => "Dwarf Fighter (Champion from 3), Archery style, Longbow build",
        }
    }
    /// The engine's creation choices for this build (the journey's dwarf soldier receipts).
    fn choices(self) -> [(&'static str, &'static str); 13] {
        let archer = self == Self::Archer;
        [
            ("species", "dwarf"),
            ("class", "fighter-1"),
            ("background", "soldier"),
            ("array", if archer { "dexterous" } else { "stalwart" }),
            ("alignment", "neutral-good"),
            ("language-1", "dwarvish"),
            ("language-2", "goblin"),
            ("skill-1", "perception"),
            ("skill-2", "survival"),
            ("gaming-set", "dice"),
            (
                "equipment",
                if archer {
                    "fighter-b-soldier-b"
                } else {
                    "fighter-a-soldier-a"
                },
            ),
            (
                "style-masteries",
                if archer {
                    "archery-longbow-scimitar-shortsword"
                } else {
                    "defense-greatsword-flail-javelin"
                },
            ),
            ("allied-ties", "join-order"),
        ]
    }
    fn spec(self, id: u32, cell: Cell, level: u8) -> Result<CombatantSpec, RuleError> {
        let level_one = match self {
            Self::Fighter => {
                let character =
                    validate_character(&CreationRules::srd_521(), "Brakka", &self.choices())
                        .map_err(|_| RuleError::InvalidBuild)?;
                CombatantSpec::melee_hero(&character, id, cell)?
            }
            Self::Archer => validate_archer("Brynn", &self.choices())?.combatant(id, cell),
        };
        level_one.at_fighter_level(level)
    }
}

struct Options {
    heroes: Vec<HeroBuild>,
    level: u8,
    monsters: Vec<CreatureKind>,
    seed: u64,
    cols: u16,
    rows: u16,
    max_rounds: u32,
    map: bool,
    cover: bool,
    list: bool,
    html: Option<PathBuf>,
}

#[derive(Debug)]
enum FightError {
    InvalidOption { option: String, value: String },
    Rules(RuleError),
    Output(io::Error),
}
impl fmt::Display for FightError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOption { option, value } => {
                write!(formatter, "invalid value {value:?} for {option}\n{USAGE}")
            }
            Self::Rules(error) => write!(formatter, "the engine refused the setup: {error:?}"),
            Self::Output(error) => write!(formatter, "could not write the report: {error}"),
        }
    }
}
impl std::error::Error for FightError {}
impl From<RuleError> for FightError {
    fn from(error: RuleError) -> Self {
        Self::Rules(error)
    }
}
impl From<io::Error> for FightError {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

fn invalid(option: &str, value: &str) -> FightError {
    FightError::InvalidOption {
        option: option.to_owned(),
        value: value.to_owned(),
    }
}

fn parse_options(arguments: &[String]) -> Result<Options, FightError> {
    let mut options = Options {
        heroes: vec![HeroBuild::Fighter, HeroBuild::Archer],
        level: 3,
        monsters: vec![
            CreatureKind::Goblin,
            CreatureKind::Goblin,
            CreatureKind::Wolf,
        ],
        seed: 7,
        cols: 12,
        rows: 12,
        max_rounds: 50,
        map: false,
        cover: false,
        list: false,
        html: None,
    };
    let mut remaining = arguments.iter();
    while let Some(option) = remaining.next() {
        match option.as_str() {
            "--map" => options.map = true,
            "--cover" => options.cover = true,
            "--list" => options.list = true,
            "--heroes" | "--level" | "--monsters" | "--seed" | "--grid" | "--max-rounds"
            | "--html" => {
                let value = remaining.next().ok_or_else(|| invalid(option, ""))?;
                let bad = || invalid(option, value);
                match option.as_str() {
                    "--heroes" => {
                        options.heroes = match value.parse::<usize>() {
                            Ok(count) if count > 0 => (0..count)
                                .map(|index| HeroBuild::ALL[index % HeroBuild::ALL.len()])
                                .collect(),
                            Ok(_) => return Err(bad()),
                            Err(_) => value
                                .split(',')
                                .map(|key| HeroBuild::from_key(key.trim()).ok_or_else(bad))
                                .collect::<Result<_, _>>()?,
                        }
                    }
                    "--level" => options.level = value.parse().map_err(|_| bad())?,
                    "--monsters" => {
                        options.monsters = value
                            .split(',')
                            .map(|key| {
                                CreatureKind::from_key(key.trim())
                                    .filter(|kind| *kind != CreatureKind::Hero)
                                    .ok_or_else(bad)
                            })
                            .collect::<Result<_, _>>()?
                    }
                    "--seed" => options.seed = value.parse().map_err(|_| bad())?,
                    "--html" => options.html = Some(PathBuf::from(value)),
                    "--grid" => {
                        let (cols, rows) = value.split_once('x').ok_or_else(bad)?;
                        options.cols = cols.parse().map_err(|_| bad())?;
                        options.rows = rows.parse().map_err(|_| bad())?;
                    }
                    _ => options.max_rounds = value.parse().map_err(|_| bad())?,
                }
            }
            _ => return Err(invalid("option", option)),
        }
    }
    Ok(options)
}

/// Seeded faces for the draws the engine asks for (SplitMix64); the engine owns no RNG.
struct Dice {
    random_state: u64,
    ordinal: u32,
    source: RuleReference,
}
impl Dice {
    fn new(seed: u64) -> Self {
        let label = |text| RevisionLabel::new(Some(text)).expect("fixed label is valid");
        Self {
            random_state: seed,
            ordinal: 0,
            source: RuleReference {
                catalog: label("dev-fight-example"),
                source: label("srd-5.2.1"),
                entry: label("tactical"),
                clause: label("seeded-dev-fight"),
            },
        }
    }
    fn ids() -> (OperationId, ResolutionId, WindowId) {
        (
            OperationId::from_bytes(&[1; 16]).expect("fixed id is valid"),
            ResolutionId::from_bytes(&[2; 16]).expect("fixed id is valid"),
            WindowId::from_bytes(&[3; 16]).expect("fixed id is valid"),
        )
    }
    fn binding(&self) -> DrawBinding<'_> {
        let (operation, resolution, window) = Self::ids();
        DrawBinding {
            operation,
            resolution,
            window,
            source: &self.source,
            next_ordinal: self.ordinal,
        }
    }
    fn draw(&mut self, sides: u32, ordinal: u32) -> ActualDraw {
        self.random_state = self.random_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.random_state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^= value >> 31;
        let (operation, resolution, window) = Self::ids();
        ActualDraw {
            operation,
            resolution,
            window,
            ordinal,
            sides,
            value: (value % u64::from(sides)) as u32 + 1,
            source: self.source.clone(),
        }
    }
    /// Calls the engine, supplying one more seeded draw each time it reports a missing one.
    fn settle(
        &mut self,
        call: impl Fn(DrawBinding<'_>, &[ActualDraw]) -> Result<Resolution, RuleError>,
    ) -> Result<Resolution, RuleError> {
        let mut supplied = Vec::new();
        loop {
            match call(self.binding(), &supplied) {
                Err(RuleError::MissingDraw { sides }) => {
                    let ordinal = self.ordinal + supplied.len() as u32;
                    let draw = self.draw(sides, ordinal);
                    supplied.push(draw);
                }
                Ok(resolution) => {
                    self.ordinal += supplied.len() as u32;
                    return Ok(resolution);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

/// Setup data the example authors: names, the half-cover crate cells and the map symbols.
struct Roster {
    names: Vec<(u32, String, char)>,
    crates: Vec<Cell>,
}
impl Roster {
    fn name(&self, id: u32) -> &str {
        self.names
            .iter()
            .find(|(known, ..)| *known == id)
            .map_or("?", |(_, name, _)| name.as_str())
    }
    fn symbol(&self, id: u32) -> char {
        self.names
            .iter()
            .find(|(known, ..)| *known == id)
            .map_or('?', |(.., symbol)| *symbol)
    }
}

fn crate_cells(options: &Options) -> Vec<Cell> {
    if !options.cover {
        return vec![];
    }
    (0..options.rows)
        .filter(|row| row % 3 == 1)
        .map(|row| Cell(options.cols / 2, row))
        .collect()
}

/// Places each monster's space nearest an even spread down the right edge, inside the grid and
/// clear of crates and earlier spaces.
fn place_monster(
    kind: CreatureKind,
    id: u32,
    preferred: Cell,
    options: &Options,
    taken: &mut Vec<Cell>,
) -> Result<CombatantSpec, RuleError> {
    let srd_id = kind.srd_id().ok_or(RuleError::UnsupportedCreature)?;
    let mut anchors: Vec<Cell> = (options.cols / 2 + 1..options.cols)
        .flat_map(|col| (0..options.rows).map(move |row| Cell(col, row)))
        .collect();
    anchors.sort_by_key(|cell| (cell.distance(preferred), cell.1, std::cmp::Reverse(cell.0)));
    for anchor in anchors {
        let spec = CombatantSpec::creature(id, srd_id, anchor, MONSTER_AMMUNITION)?;
        let space = spec.space_cells(anchor);
        if space
            .iter()
            .all(|cell| cell.0 < options.cols && cell.1 < options.rows && !taken.contains(cell))
        {
            taken.extend(space);
            return Ok(spec);
        }
    }
    Err(RuleError::Spawn)
}

fn spread(index: usize, count: usize, rows: u16) -> u16 {
    ((2 * index + 1) * usize::from(rows) / (2 * count)) as u16
}

fn set_up(options: &Options, dice: &mut Dice) -> Result<(Battle, Roster), FightError> {
    let crates = crate_cells(options);
    let mut taken = crates.clone();
    let mut specs = Vec::new();
    let mut names = Vec::new();
    for (index, build) in options.heroes.iter().enumerate() {
        let id = index as u32 + 1;
        let cell = Cell(1, spread(index, options.heroes.len(), options.rows));
        let spec = build.spec(id, cell, options.level)?;
        taken.extend(spec.space_cells(cell));
        names.push((
            id,
            format!("{}-{id}", build.key()),
            char::from_digit(id % 10, 10).unwrap_or('?'),
        ));
        specs.push(spec);
    }
    for (index, kind) in options.monsters.iter().enumerate() {
        let id = FIRST_MONSTER_ID + index as u32;
        let preferred = Cell(
            options.cols.saturating_sub(2),
            spread(index, options.monsters.len(), options.rows),
        );
        let spec = place_monster(*kind, id, preferred, options, &mut taken)?;
        let number = options.monsters[..=index]
            .iter()
            .filter(|other| *other == kind)
            .count();
        names.push((
            id,
            format!("{}-{number}", kind.key()),
            char::from(b'a' + (index % 26) as u8),
        ));
        specs.push(spec);
    }
    let spawns = |side: Side| -> Vec<Cell> {
        specs
            .iter()
            .filter(|spec| spec.side == side)
            .map(|spec| spec.cell)
            .collect()
    };
    let scene = BattleSceneData {
        schema: 2,
        grid: GridData {
            cols: options.cols,
            rows: options.rows,
            blocked: vec![],
            blocked_steps: vec![],
            step_heights_dm: None,
            rendering_fields: Default::default(),
        },
        layouts: vec![LayoutData {
            id: LAYOUT_ID.to_owned(),
            obstacles: if crates.is_empty() {
                vec![]
            } else {
                vec![ObstacleData {
                    id: "crates".to_owned(),
                    kind: "crate".to_owned(),
                    cells: crates.clone(),
                    blocks_movement: true,
                    cover: Cover::Half,
                    height_m: 1.0,
                    rendering_fields: Default::default(),
                }]
            },
            difficult: vec![],
            spawns: SpawnData {
                heroes: spawns(Side::Heroes),
                enemies: spawns(Side::Enemies),
                rendering_fields: Default::default(),
            },
            rendering_fields: Default::default(),
        }],
        rendering_fields: Default::default(),
    };
    let map = BattleMap::from_data(&scene, LAYOUT_ID)?;
    let resolution =
        dice.settle(|binding, draws| begin(map.clone(), specs.clone(), binding, draws))?;
    Ok((resolution.battle, Roster { names, crates }))
}

fn cell_text(cell: Cell) -> String {
    format!("({},{})", cell.0, cell.1)
}

fn status(combatant: &Combatant) -> String {
    let health = combatant.health();
    let conditions = combatant.conditions();
    if conditions.is_empty() {
        format!("HP {}/{}", health.hit_points, health.maximum)
    } else {
        format!(
            "HP {}/{} [{}]",
            health.hit_points,
            health.maximum,
            conditions.join(", ")
        )
    }
}

fn print_list(out: &mut impl Write) -> io::Result<()> {
    writeln!(
        out,
        "Hero builds (--heroes N alternates them, or name them):"
    )?;
    for build in HeroBuild::ALL {
        writeln!(out, "  {:<8} {}", build.key(), build.summary())?;
    }
    writeln!(out, "Hero levels (--level): 1 to 5")?;
    writeln!(out, "Monster kinds (--monsters):")?;
    for kind in CreatureKind::ALL
        .iter()
        .filter(|kind| **kind != CreatureKind::Hero)
    {
        let Some(srd_id) = kind.srd_id() else {
            continue;
        };
        match CombatantSpec::creature(1, srd_id, Cell(0, 0), MONSTER_AMMUNITION) {
            Ok(spec) => writeln!(
                out,
                "  {:<13} {:<6} HP {:>3}  AC {:>2}  speed {:>2} ft  {}",
                kind.key(),
                spec.size.key(),
                spec.hit_points,
                spec.armor_class,
                spec.speed_ft,
                weapon_list(&spec)
            )?,
            Err(error) => writeln!(out, "  {:<13} refused by the engine: {error:?}", kind.key())?,
        }
    }
    Ok(())
}

fn weapon_list(spec: &CombatantSpec) -> String {
    spec.weapons
        .iter()
        .map(|weapon| weapon.key())
        .collect::<Vec<_>>()
        .join(", ")
}

fn defenses_text(spec: &CombatantSpec) -> String {
    let defenses = spec.damage_defenses();
    let mut parts = Vec::new();
    for (label, kinds) in [
        ("resists", defenses.resistances),
        ("immune to", defenses.immunities),
        ("vulnerable to", defenses.vulnerabilities),
    ] {
        if !kinds.is_empty() {
            let kinds: Vec<_> = kinds.iter().map(|kind| kind.key()).collect();
            parts.push(format!("{label} {}", kinds.join("/")));
        }
    }
    parts.join("; ")
}

fn setup_title(battle: &Battle, roster: &Roster, options: &Options) -> String {
    let (cols, rows) = battle.map().dimensions();
    format!(
        "Fight: seed {}, grid {cols}x{rows} (5 ft squares){}, heroes at level {}",
        options.seed,
        if roster.crates.is_empty() {
            ""
        } else {
            ", half-cover crates down the middle"
        },
        options.level
    )
}

/// One initiative row: place, combatant id, total, kept d20 face and modifier.
fn initiative_rows(battle: &Battle) -> Vec<(usize, u32, i32, u32, i32)> {
    battle
        .initiative_order()
        .iter()
        .enumerate()
        .map(|(place, id)| {
            let (face, modifier) = battle
                .initiative_roll(*id)
                .ok()
                .flatten()
                .unwrap_or_default();
            let total = battle.development_initiative(*id).unwrap_or_default();
            (place + 1, *id, total, face, modifier)
        })
        .collect()
}

fn print_setup(
    out: &mut impl Write,
    battle: &Battle,
    roster: &Roster,
    options: &Options,
) -> io::Result<()> {
    writeln!(out, "{}", setup_title(battle, roster, options))?;
    for combatant in battle.combatants() {
        let spec = combatant.spec();
        let defenses = defenses_text(spec);
        writeln!(
            out,
            "  [{}] {:<14} {:<7} {} {:<6} AC {:>2}  HP {:>3}  speed {} ft  at {}  weapons: {}{}",
            roster.symbol(combatant.id()),
            roster.name(combatant.id()),
            combatant.side().key(),
            spec.kind.key(),
            spec.size.key(),
            spec.armor_class,
            spec.hit_points,
            spec.speed_ft,
            cell_text(combatant.cell()),
            weapon_list(spec),
            if defenses.is_empty() {
                String::new()
            } else {
                format!("  ({defenses})")
            }
        )?;
    }
    writeln!(
        out,
        "Initiative (d20 + modifier; policy: {}):",
        battle.initiative_policy()
    )?;
    for (place, id, total, face, modifier) in initiative_rows(battle) {
        writeln!(
            out,
            "  {place}. {:<14} {total:>3}  (d20 {face}, {modifier:+})",
            roster.name(id)
        )?;
    }
    Ok(())
}

/// The combatant drawn on `cell`: a living or downed occupant before the remains of the dead.
fn occupant(battle: &Battle, cell: Cell) -> Option<&Combatant> {
    let mut occupants: Vec<_> = battle
        .combatants()
        .iter()
        .filter(|combatant| {
            combatant
                .spec()
                .space_cells(combatant.cell())
                .contains(&cell)
        })
        .collect();
    occupants.sort_by_key(|combatant| combatant.health().dead);
    occupants.first().copied()
}

fn print_map(out: &mut impl Write, battle: &Battle, roster: &Roster) -> io::Result<()> {
    let (cols, rows) = battle.map().dimensions();
    let header: String = (0..cols)
        .map(|col| char::from_digit(u32::from(col % 10), 10).unwrap_or('?'))
        .collect();
    writeln!(out, "     {header}")?;
    for row in 0..rows {
        let line: String = (0..cols)
            .map(|col| {
                let cell = Cell(col, row);
                match occupant(battle, cell) {
                    Some(combatant) if combatant.health().dead => '+',
                    Some(combatant) => roster.symbol(combatant.id()),
                    None if battle.map().is_blocked(cell) => '#',
                    None => '.',
                }
            })
            .collect();
        writeln!(out, "  {row:>2} {line}")?;
    }
    let legend: Vec<String> = roster
        .names
        .iter()
        .filter_map(|(id, name, symbol)| {
            let combatant = battle.actor(*id).ok()?;
            Some(format!("{symbol}={name} {}", status(combatant)))
        })
        .collect();
    writeln!(out, "  {}  (+ = dead, # = crate)", legend.join("  "))
}

/// What a log line reports, for the HTML colours; the text report only indents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LineKind {
    Action,
    Move,
    Reaction,
    Attack,
    Hit,
    Critical,
    Miss,
    Damage,
    Health,
    Down,
    Save,
}

/// One line of a turn log, as both reports show it.
struct Line {
    depth: usize,
    kind: LineKind,
    text: String,
}

/// Everything the fight produced, in order; the text and HTML reports both render it.
enum Entry {
    Round {
        round: u32,
        battle: Battle,
    },
    Turn {
        actor: u32,
        header: String,
    },
    Lines(Vec<Line>),
    /// The battle after an action that moved someone.
    Moved(Battle),
}

struct FightRecord {
    roster: Roster,
    start: Battle,
    entries: Vec<Entry>,
    /// Who won, or why the run stopped.
    verdict: String,
    end: Battle,
}

fn record_attack(log: &mut Vec<Line>, attack: &AttackSummary, after: &Battle, roster: &Roster) {
    let mut push = |depth, kind, text| log.push(Line { depth, kind, text });
    push(
        2,
        LineKind::Attack,
        format!(
            "{} {} vs {}, {} ft",
            attack.weapon.key(),
            if attack.ranged {
                if attack.weapon.thrown() {
                    "(thrown)"
                } else {
                    "(ranged)"
                }
            } else {
                "(melee)"
            },
            roster.name(attack.target),
            attack.distance_ft
        ),
    );
    let mode = match attack.roll_mode {
        1 => format!("advantage {:?}", attack.advantage),
        -1 => format!("disadvantage {:?}", attack.disadvantage),
        _ if !attack.advantage.is_empty() => format!(
            "advantage {:?} and disadvantage {:?} cancel",
            attack.advantage, attack.disadvantage
        ),
        _ => "straight roll".to_owned(),
    };
    let (kind, outcome) = match (attack.hit, attack.critical) {
        (true, true) => (LineKind::Critical, "CRITICAL HIT"),
        (true, false) => (LineKind::Hit, "hit"),
        (false, _) => (LineKind::Miss, "miss"),
    };
    push(
        3,
        kind,
        format!(
            "roll: d20 {:?} ({mode}) kept {}, {:+} to hit vs AC {}{} -> {outcome}",
            attack.faces,
            attack.selected,
            attack.modifier,
            attack.armor_class,
            if attack.cover == Cover::None {
                String::new()
            } else {
                format!(" (incl. {} cover)", attack.cover.key())
            },
        ),
    );
    if !attack.hit && attack.damage == 0 {
        return;
    }
    let dice: Vec<String> = attack
        .damage_sides
        .iter()
        .zip(&attack.damage_faces)
        .map(|(sides, face)| format!("d{sides}:{face}"))
        .collect();
    let mut text = format!(
        "damage: [{}] {:+} = {} {}",
        dice.join(" "),
        attack.damage_modifier,
        attack.damage_before_defenses,
        attack.damage_type.key()
    );
    if attack.critical {
        text.push_str(" (critical: dice doubled)");
    }
    if attack.necrotic_before_defenses > 0 {
        text.push_str(&format!(" + {} necrotic", attack.necrotic_before_defenses));
    }
    if attack.damage != attack.damage_before_defenses
        || attack.necrotic_damage != attack.necrotic_before_defenses
    {
        let defenses = after
            .actor(attack.target)
            .map(|target| defenses_text(target.spec()))
            .unwrap_or_default();
        text.push_str(&format!(
            " -> {} {} + {} necrotic after defenses ({defenses})",
            attack.damage,
            attack.damage_type.key(),
            attack.necrotic_damage
        ));
    }
    if attack.graze {
        text.push_str(" (Graze on a miss)");
    }
    push(3, LineKind::Damage, text);
}

fn action_text(action: &Action, roster: &Roster) -> String {
    match action {
        Action::Move(_) => "moves".to_owned(),
        Action::Attack { target, spend, .. } => {
            format!("attacks {} ({spend:?})", roster.name(*target))
        }
        Action::Opportunity {
            attack: Some(attack),
        } => format!("REACTION: opportunity attack with {}", attack.weapon.key()),
        Action::Opportunity { attack: None } => "declines the opportunity attack".to_owned(),
        Action::DeathSave => "makes a death saving throw".to_owned(),
        Action::EndTurn => "ends the turn".to_owned(),
        other => format!("takes {other:?}"),
    }
}

fn record_moves(
    log: &mut Vec<Line>,
    actor: u32,
    action: &Action,
    resolution: &Resolution,
    roster: &Roster,
) {
    if let Action::Move(path) = action
        && resolution.moves.is_empty()
        && let Some(goal) = path.last()
    {
        log.push(Line {
            depth: 1,
            kind: LineKind::Move,
            text: format!(
                "{} starts to move toward {}",
                roster.name(actor),
                cell_text(*goal)
            ),
        });
    }
    for movement in &resolution.moves {
        log.push(Line {
            depth: 1,
            kind: LineKind::Move,
            text: format!(
                "{} moves {} -> {}, {} ft ({} ft left)",
                roster.name(movement.actor),
                cell_text(movement.from),
                movement
                    .path
                    .last()
                    .map_or_else(String::new, |cell| cell_text(*cell)),
                movement.cost_ft,
                movement.remaining_ft
            ),
        });
    }
}

/// Records every change between the two battles the engine reported: moves, attacks, death
/// saves, hit points and conditions.
fn record_resolution(
    before: &Battle,
    actor: u32,
    action: &Action,
    resolution: &Resolution,
    roster: &Roster,
) -> Vec<Line> {
    let after = &resolution.battle;
    let reaction = matches!(action, Action::Opportunity { .. });
    let mut log = Vec::new();
    if !matches!(action, Action::Move(_)) {
        log.push(Line {
            depth: 1,
            kind: if reaction {
                LineKind::Reaction
            } else {
                LineKind::Action
            },
            text: format!("{} {}", roster.name(actor), action_text(action, roster)),
        });
    }
    // A reaction interrupts a move: its attack comes before the rest of the move it reports.
    if !reaction {
        record_moves(&mut log, actor, action, resolution, roster);
    }
    if let Action::Dash = action
        && let Ok(combatant) = after.actor(actor)
    {
        log.push(Line {
            depth: 2,
            kind: LineKind::Move,
            text: format!("movement left: {} ft", combatant.movement_remaining_ft()),
        });
    }
    for attack in &resolution.attacks {
        record_attack(&mut log, attack, after, roster);
    }
    for save in &resolution.death_saves {
        let result = match save.result {
            DeathSaveResult::Success => "success",
            DeathSaveResult::Failure => "failure",
            DeathSaveResult::CriticalFailure => "natural 1, two failures",
            DeathSaveResult::Stabilised => "third success, stable",
            DeathSaveResult::Died => "third failure, dies",
            DeathSaveResult::Revived => "natural 20, back up with 1 HP",
        };
        log.push(Line {
            depth: 2,
            kind: LineKind::Save,
            text: format!(
                "death save: d20 {} -> {result} (successes {}, failures {})",
                save.die, save.successes, save.failures
            ),
        });
    }
    for reroll in &resolution.rerolls {
        log.push(Line {
            depth: 2,
            kind: LineKind::Save,
            text: format!(
                "{} rerolls a {:?} d20: {} -> {}",
                roster.name(reroll.actor),
                reroll.test,
                reroll.original,
                reroll.replacement
            ),
        });
    }
    for combatant in after.combatants() {
        let Ok(earlier) = before.actor(combatant.id()) else {
            continue;
        };
        let (was, now) = (earlier.health(), combatant.health());
        let mut changes = Vec::new();
        if was.hit_points != now.hit_points {
            changes.push(format!("HP {} -> {}", was.hit_points, now.hit_points));
        }
        for (gained, text) in [
            (!was.prone && now.prone, "knocked prone"),
            (was.prone && !now.prone, "stands up"),
            (!was.knocked_out && now.knocked_out, "knocked out"),
            (
                !was.unconscious && now.unconscious && !now.dead && !now.knocked_out,
                "drops, unconscious and dying",
            ),
            (!was.dead && now.dead, "DIES"),
            (!was.stable && now.stable, "stable"),
        ] {
            if gained {
                changes.push(text.to_owned());
            }
        }
        if !changes.is_empty() {
            log.push(Line {
                depth: 2,
                kind: if now.unconscious && !was.unconscious {
                    LineKind::Down
                } else {
                    LineKind::Health
                },
                text: format!("{}: {}", roster.name(combatant.id()), changes.join(", ")),
            });
        }
    }
    if reaction {
        record_moves(&mut log, actor, action, resolution, roster);
    }
    if let Some(PendingReaction::Opportunity { reactor }) = after.pending_reaction() {
        let offered: Vec<_> = after
            .reaction_offers()
            .iter()
            .map(|id| roster.name(*id))
            .collect();
        log.push(Line {
            depth: 2,
            kind: LineKind::Reaction,
            text: format!(
                "leaving reach provokes an opportunity attack: offered to {} (first: {})",
                offered.join(", "),
                roster.name(reactor)
            ),
        });
    }
    log
}

/// Why the run ended.
enum Ending {
    Finished,
    RoundLimit,
    Stalled,
    NoProposal(u32),
    PolicyRefused {
        actor: u32,
        error: RuleError,
    },
    SpeciesReaction(u32),
    Refused {
        actor: u32,
        action: Action,
        error: RuleError,
    },
}

fn verdict(ending: Ending, battle: &Battle, roster: &Roster, options: &Options) -> String {
    match ending {
        Ending::Finished => match battle.winner() {
            Some(Side::Heroes) => format!("Heroes win in round {}.", battle.round()),
            Some(Side::Enemies) => format!("Monsters win in round {}.", battle.round()),
            None => format!("Nobody is left standing (round {}).", battle.round()),
        },
        Ending::RoundLimit => format!(
            "Stopped: --max-rounds {} reached with both sides still standing.",
            options.max_rounds
        ),
        Ending::Stalled => format!(
            "Stopped: round {} took more than {MAXIMUM_ACTIONS_PER_ROUND} actions without ending.",
            battle.round()
        ),
        Ending::NoProposal(actor) => format!(
            "Stopped: the tactics proposed no action for {}.",
            roster.name(actor)
        ),
        Ending::PolicyRefused { actor, error } => format!(
            "Stopped: the tactics could not choose for {}: {error:?}.",
            roster.name(actor)
        ),
        Ending::SpeciesReaction(hero) => format!(
            "Stopped: {} has a species reaction pending, which the tactics do not answer.",
            roster.name(hero)
        ),
        Ending::Refused {
            actor,
            action,
            error,
        } => format!(
            "Stopped: the engine refused {action:?} for {}: {error:?}.",
            roster.name(actor)
        ),
    }
}

/// A combatant's final state, with a dying hero's death saving throws.
fn final_status(combatant: &Combatant) -> String {
    let health = combatant.health();
    if combatant.side() == Side::Heroes && health.hit_points == 0 && !health.dead {
        format!(
            "{} (death saves: {} successes, {} failures)",
            status(combatant),
            health.death_successes,
            health.death_failures
        )
    } else {
        status(combatant)
    }
}

fn simulate(options: &Options) -> Result<FightRecord, FightError> {
    let mut dice = Dice::new(options.seed);
    let (mut battle, roster) = set_up(options, &mut dice)?;
    let start = battle.clone();
    let mut entries = Vec::new();
    let mut announced_turn = None;
    let mut actions_this_round = 0;
    let ending = loop {
        if battle.finished() {
            break Ending::Finished;
        }
        if battle.round() > options.max_rounds {
            break Ending::RoundLimit;
        }
        let actor = match battle.pending_reaction() {
            Some(PendingReaction::Opportunity { reactor }) => reactor,
            Some(PendingReaction::Species { hero, .. }) => break Ending::SpeciesReaction(hero),
            None => match battle.active_actor() {
                Some(actor) => actor,
                None => break Ending::Stalled,
            },
        };
        if !entries
            .iter()
            .any(|entry| matches!(entry, Entry::Round { round, .. } if *round == battle.round()))
        {
            actions_this_round = 0;
            entries.push(Entry::Round {
                round: battle.round(),
                battle: battle.clone(),
            });
        }
        actions_this_round += 1;
        if actions_this_round > MAXIMUM_ACTIONS_PER_ROUND {
            break Ending::Stalled;
        }
        let combatant = battle.actor(actor)?;
        let reacting = battle.pending_reaction().is_some();
        // A dead combatant's turn still passes through the initiative order, unannounced.
        let silent = combatant.health().dead && !reacting;
        if !silent && !reacting && announced_turn != Some((battle.round(), actor)) {
            announced_turn = Some((battle.round(), actor));
            entries.push(Entry::Turn {
                actor,
                header: format!(
                    "{}'s turn at {}, {}",
                    roster.name(actor),
                    cell_text(combatant.cell()),
                    status(combatant)
                ),
            });
        }
        let action = match propose_latest(&battle, actor) {
            Ok(Some(action)) => action,
            Ok(None) => break Ending::NoProposal(actor),
            Err(error) => break Ending::PolicyRefused { actor, error },
        };
        match dice.settle(|binding, draws| resolve(&battle, actor, &action, binding, draws)) {
            Ok(resolution) => {
                if !silent && !matches!(action, Action::EndTurn) {
                    entries.push(Entry::Lines(record_resolution(
                        &battle,
                        actor,
                        &action,
                        &resolution,
                        &roster,
                    )));
                    if !resolution.moves.is_empty() {
                        entries.push(Entry::Moved(resolution.battle.clone()));
                    }
                }
                battle = resolution.battle;
            }
            Err(error) => {
                break Ending::Refused {
                    actor,
                    action,
                    error,
                };
            }
        }
    };
    Ok(FightRecord {
        verdict: verdict(ending, &battle, &roster, options),
        roster,
        start,
        entries,
        end: battle,
    })
}

fn print_record(out: &mut impl Write, record: &FightRecord, options: &Options) -> io::Result<()> {
    print_setup(out, &record.start, &record.roster, options)?;
    for entry in &record.entries {
        match entry {
            Entry::Round { round, battle } => {
                writeln!(out, "\n=== Round {round} ===")?;
                if options.map {
                    print_map(out, battle, &record.roster)?;
                }
            }
            Entry::Turn { header, .. } => writeln!(out, "-- {header}")?,
            Entry::Lines(lines) => {
                for line in lines {
                    writeln!(out, "{}{}", "  ".repeat(line.depth), line.text)?;
                }
            }
            Entry::Moved(_) => {}
        }
    }
    writeln!(
        out,
        "
{}",
        record.verdict
    )?;
    writeln!(out, "Rounds: {}", record.end.round())?;
    for combatant in record.end.combatants() {
        writeln!(
            out,
            "  {:<14} {}",
            record.roster.name(combatant.id()),
            final_status(combatant)
        )?;
    }
    if let Ok(Some(award)) = record.end.experience_award() {
        writeln!(out, "XP awarded: {}", award.total_xp)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut out = io::stdout().lock();
    let result = parse_options(&arguments).and_then(|options| {
        if options.list {
            return print_list(&mut out).map_err(FightError::Output);
        }
        let record = simulate(&options)?;
        print_record(&mut out, &record, &options)?;
        if let Some(path) = &options.html {
            std::fs::write(path, html::render(&record, &options))?;
        }
        Ok(())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr(), "fight: {error}");
            ExitCode::from(2)
        }
    }
}
