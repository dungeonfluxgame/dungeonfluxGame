//! The fight as one self-contained HTML page: inline CSS and no script, rendered from the same
//! record the text report prints. It adds no rule or number of its own; HP bar widths are display.
use super::{
    Entry, FightRecord, LineKind, Options, Roster, cell_text, defenses_text, final_status,
    initiative_rows, occupant, setup_title, status, weapon_list,
};
use df_rules::tactical::{Battle, Cell, Side};
use std::collections::BTreeSet;
use std::fmt::Write;

const STYLE: &str = "
body { background: #111418; color: #e6e6e6; font: 17px/1.45 system-ui, sans-serif; margin: 24px; }
h1 { font-size: 26px; margin: 0 0 12px; }
h2 { font-size: 22px; margin: 28px 0 10px; border-bottom: 1px solid #333a44; padding-bottom: 4px; }
h3 { font-size: 17px; margin: 14px 0 4px; color: #f5f5f5; }
table.info { border-collapse: collapse; margin: 6px 0 12px; }
table.info th, table.info td { border: 1px solid #333a44; padding: 4px 10px; text-align: left; }
table.info th { background: #1f242c; }
.hero-text { color: #7fb2ff; } .enemy-text { color: #ff8a8a; }
.round-body { display: flex; gap: 28px; flex-wrap: wrap; align-items: flex-start; }
.board { flex: none; }
.log { flex: 1; min-width: 460px; background: #1a1e24; border-radius: 8px; padding: 4px 16px 12px; }
table.grid { border-collapse: collapse; }
table.grid td, table.grid th { width: 58px; height: 58px; padding: 0; border: 1px solid #2c323b;
  background: #1b1f25; vertical-align: middle; text-align: center; }
table.grid th { background: none; border: none; color: #8a93a0; font-size: 13px; height: 18px; }
table.grid th.row { width: 22px; }
td.crate, td.mcrate { background: repeating-linear-gradient(45deg, #5a4122, #5a4122 6px,
  #6f532e 6px, #6f532e 12px) !important; }
.tok { margin: 3px; border-radius: 8px; padding: 2px 2px 3px; height: calc(100% - 6px);
  box-sizing: border-box; display: flex; flex-direction: column; justify-content: center;
  overflow: hidden; }
.tok.hero { background: #1f4fa8; border: 2px solid #7fb2ff; }
.tok.enemy { background: #8f1d1d; border: 2px solid #ff8a8a; }
.tok.down { opacity: 0.75; border-style: dashed; }
.tok.dead { background: #3a3d42; border: 2px solid #6b7078; color: #a0a4aa; }
.sym { font-weight: 700; font-size: 18px; line-height: 1; }
.nm { font-size: 10px; white-space: nowrap; overflow: hidden; }
.hp { font-size: 11px; }
.bar { height: 5px; background: #2b2b2b; border-radius: 3px; margin: 1px 4px; }
.bar i { display: block; height: 100%; background: #4ade80; border-radius: 3px; }
.bar i.low { background: #f59e0b; } .bar i.zero { background: #ef4444; }
.legend { margin: 8px 0 0; padding: 0; list-style: none; font-size: 15px; }
.legend b { display: inline-block; width: 22px; }
ul.lines { list-style: none; margin: 0; padding: 0; }
ul.lines li { padding: 1px 0; }
.d1 { padding-left: 0.6em !important; } .d2 { padding-left: 2em !important; }
.d3 { padding-left: 3.4em !important; }
.k-action { color: #f5f5f5; } .k-move { color: #93c5fd; } .k-reaction { color: #c084fc; }
.k-attack { color: #e6e6e6; } .k-hit { color: #4ade80; } .k-critical { color: #facc15;
  font-weight: 700; } .k-miss { color: #9ca3af; } .k-damage { color: #fb923c; }
.k-health { color: #fca5a5; } .k-down { color: #f87171; font-weight: 700; }
.k-save { color: #67e8f9; }
table.mini { border-collapse: collapse; margin: 6px 0 4px 2em; }
table.mini td { width: 19px; height: 19px; padding: 0; border: 1px solid #252a31;
  background: #1b1f25; font-size: 12px; text-align: center; font-weight: 700; }
table.mini td.mhero { background: #1f4fa8; } table.mini td.menemy { background: #8f1d1d; }
table.mini td.mdead { background: #3a3d42; color: #a0a4aa; }
.verdict { font-size: 22px; font-weight: 700; color: #facc15; }
.note { color: #8a93a0; font-size: 15px; }
";

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn side_class(side: Side) -> &'static str {
    match side {
        Side::Heroes => "hero",
        Side::Enemies => "enemy",
    }
}

fn line_class(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Action => "k-action",
        LineKind::Move => "k-move",
        LineKind::Reaction => "k-reaction",
        LineKind::Attack => "k-attack",
        LineKind::Hit => "k-hit",
        LineKind::Critical => "k-critical",
        LineKind::Miss => "k-miss",
        LineKind::Damage => "k-damage",
        LineKind::Health => "k-health",
        LineKind::Down => "k-down",
        LineKind::Save => "k-save",
    }
}

/// The board at one moment: a large table for a round's start, or a small one after a move.
fn grid(page: &mut String, battle: &Battle, roster: &Roster, mini: bool) {
    let (cols, rows) = battle.map().dimensions();
    let mut covered = BTreeSet::new();
    page.push_str(if mini {
        "<table class=\"mini\">"
    } else {
        "<table class=\"grid\"><tr><th class=\"row\"></th>"
    });
    if !mini {
        for col in 0..cols {
            let _ = write!(page, "<th>{col}</th>");
        }
        page.push_str("</tr>");
    }
    for row in 0..rows {
        page.push_str("<tr>");
        if !mini {
            let _ = write!(page, "<th class=\"row\">{row}</th>");
        }
        for col in 0..cols {
            let cell = Cell(col, row);
            if covered.contains(&cell) {
                continue;
            }
            let crate_cell = battle.map().is_blocked(cell);
            match occupant(battle, cell) {
                Some(combatant) => {
                    let health = combatant.health();
                    let symbol = roster.symbol(combatant.id());
                    let name = escape(roster.name(combatant.id()));
                    let side = side_class(combatant.side());
                    let space = combatant.spec().space_cells(combatant.cell());
                    // A living creature larger than one square is one token spanning its space.
                    let span = if !health.dead && cell == combatant.cell() {
                        space
                            .iter()
                            .map(|cell| cell.0)
                            .collect::<BTreeSet<_>>()
                            .len()
                    } else {
                        1
                    };
                    if span > 1 {
                        covered.extend(space.iter().copied().filter(|other| *other != cell));
                    }
                    let spans = if span > 1 {
                        format!(" rowspan=\"{span}\" colspan=\"{span}\"")
                    } else {
                        String::new()
                    };
                    let title = escape(&format!(
                        "{} {}",
                        roster.name(combatant.id()),
                        status(combatant)
                    ));
                    if mini {
                        let class = if health.dead {
                            "mdead".to_owned()
                        } else {
                            format!("m{side}")
                        };
                        let shown = if health.dead { '+' } else { symbol };
                        let _ = write!(
                            page,
                            "<td class=\"{class}\"{spans} title=\"{title}\">{shown}</td>"
                        );
                        continue;
                    }
                    let state = if health.dead {
                        " dead"
                    } else if health.unconscious {
                        " down"
                    } else {
                        ""
                    };
                    let percent =
                        u32::from(health.hit_points) * 100 / u32::from(health.maximum.max(1));
                    let bar = if health.hit_points == 0 {
                        "zero"
                    } else if percent <= 50 {
                        "low"
                    } else {
                        ""
                    };
                    let mark = if health.dead {
                        "&#10013;".to_owned()
                    } else if health.unconscious {
                        format!("{symbol} z")
                    } else if health.prone {
                        format!("{symbol}&#8595;")
                    } else {
                        symbol.to_string()
                    };
                    let _ = write!(
                        page,
                        "<td{spans} title=\"{title}\"><div class=\"tok {side}{state}\">\
                         <span class=\"sym\">{mark}</span><span class=\"nm\">{name}</span>\
                         <div class=\"bar\"><i class=\"{bar}\" style=\"width:{percent}%\">\
                         </i></div>\
                         <span class=\"hp\">{}/{}</span></div></td>",
                        health.hit_points, health.maximum
                    );
                }
                None if crate_cell => page.push_str(if mini {
                    "<td class=\"mcrate\"></td>"
                } else {
                    "<td class=\"crate\" title=\"crate: half cover, blocks movement\"></td>"
                }),
                None => page.push_str("<td></td>"),
            }
        }
        page.push_str("</tr>");
    }
    page.push_str("</table>");
    if mini {
        return;
    }
    page.push_str("<ul class=\"legend\">");
    for (id, name, symbol) in &roster.names {
        if let Ok(combatant) = battle.actor(*id) {
            let _ = write!(
                page,
                "<li class=\"{}-text\"><b>{symbol}</b>{} at {}: {}</li>",
                side_class(combatant.side()),
                escape(name),
                cell_text(combatant.cell()),
                escape(&status(combatant))
            );
        }
    }
    page.push_str(
        "</ul><p class=\"note\">&#10013; dead, z unconscious, &#8595; prone, striped squares are \
         crates (half cover, block movement)</p>",
    );
}

fn header(page: &mut String, record: &FightRecord, options: &Options) {
    let battle = &record.start;
    let roster = &record.roster;
    let _ = write!(
        page,
        "<h1>{}</h1><table class=\"info\"><tr><th></th><th>Name</th><th>Side</th><th>Kind</th>\
         <th>Size</th><th>AC</th><th>HP</th><th>Speed</th><th>Start</th><th>Weapons</th>\
         <th>Defenses</th></tr>",
        escape(&setup_title(battle, roster, options))
    );
    for combatant in battle.combatants() {
        let spec = combatant.spec();
        let _ = write!(
            page,
            "<tr class=\"{}-text\"><td><b>{}</b></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{}</td><td>{}</td><td>{} ft</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            side_class(combatant.side()),
            roster.symbol(combatant.id()),
            escape(roster.name(combatant.id())),
            combatant.side().key(),
            spec.kind.key(),
            spec.size.key(),
            spec.armor_class,
            spec.hit_points,
            spec.speed_ft,
            cell_text(combatant.cell()),
            escape(&weapon_list(spec)),
            escape(&defenses_text(spec))
        );
    }
    let _ = write!(
        page,
        "</table><h2>Initiative</h2><p class=\"note\">d20 + modifier; policy: {}</p>\
         <table class=\"info\"><tr><th>#</th><th>Name</th><th>Total</th><th>d20</th>\
         <th>Modifier</th></tr>",
        battle.initiative_policy()
    );
    for (place, id, total, face, modifier) in initiative_rows(battle) {
        let side = battle
            .actor(id)
            .map_or("hero", |combatant| side_class(combatant.side()));
        let _ = write!(
            page,
            "<tr class=\"{side}-text\"><td>{place}</td><td>{}</td><td>{total}</td><td>{face}</td>\
             <td>{modifier:+}</td></tr>",
            escape(roster.name(id))
        );
    }
    page.push_str("</table>");
}

/// Ends the open turn, showing the board after its last move when it moved.
fn close_turn(page: &mut String, open: &mut bool, moved: &mut Option<&Battle>, roster: &Roster) {
    if *open {
        page.push_str("</ul>");
        if let Some(battle) = moved.take() {
            grid(page, battle, roster, true);
        }
        page.push_str("</div>");
        *open = false;
    }
}

pub(super) fn render(record: &FightRecord, options: &Options) -> String {
    let roster = &record.roster;
    let mut page = String::new();
    let _ = write!(
        page,
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>DungeonFlux fight, seed {}</title><style>{STYLE}</style></head><body>",
        options.seed
    );
    header(&mut page, record, options);
    let mut in_round = false;
    let mut turn_open = false;
    let mut moved: Option<&Battle> = None;
    for entry in &record.entries {
        match entry {
            Entry::Round { round, battle } => {
                close_turn(&mut page, &mut turn_open, &mut moved, roster);
                if in_round {
                    page.push_str("</div></div></section>");
                }
                let _ = write!(
                    page,
                    "<section><h2>Round {round}</h2><div class=\"round-body\"><div class=\"board\">"
                );
                grid(&mut page, battle, roster, false);
                page.push_str("</div><div class=\"log\">");
                in_round = true;
            }
            Entry::Turn { actor, header } => {
                close_turn(&mut page, &mut turn_open, &mut moved, roster);
                let side = record
                    .start
                    .actor(*actor)
                    .map_or("hero", |combatant| side_class(combatant.side()));
                let _ = write!(
                    page,
                    "<div class=\"turn\"><h3 class=\"{side}-text\">{}</h3><ul class=\"lines\">",
                    escape(header)
                );
                turn_open = true;
            }
            Entry::Lines(lines) => {
                if !turn_open {
                    page.push_str("<div class=\"turn\"><ul class=\"lines\">");
                    turn_open = true;
                }
                for line in lines {
                    let _ = write!(
                        page,
                        "<li class=\"d{} {}\">{}</li>",
                        line.depth.min(3),
                        line_class(line.kind),
                        escape(&line.text)
                    );
                }
            }
            Entry::Moved(battle) => moved = Some(battle),
        }
    }
    close_turn(&mut page, &mut turn_open, &mut moved, roster);
    if in_round {
        page.push_str("</div></div></section>");
    }
    let _ = write!(
        page,
        "<section><h2>Result</h2><p class=\"verdict\">{}</p><p>Rounds: {}</p>\
         <table class=\"info\"><tr><th></th><th>Name</th><th>Final state</th></tr>",
        escape(&record.verdict),
        record.end.round()
    );
    for combatant in record.end.combatants() {
        let _ = write!(
            page,
            "<tr class=\"{}-text\"><td><b>{}</b></td><td>{}</td><td>{}</td></tr>",
            side_class(combatant.side()),
            roster.symbol(combatant.id()),
            escape(roster.name(combatant.id())),
            escape(&final_status(combatant))
        );
    }
    page.push_str("</table>");
    if let Ok(Some(award)) = record.end.experience_award() {
        let _ = write!(page, "<p>XP awarded: {}</p>", award.total_xp);
    }
    page.push_str("<h2>Final board</h2>");
    grid(&mut page, &record.end, roster, false);
    page.push_str("</section></body></html>\n");
    page
}
