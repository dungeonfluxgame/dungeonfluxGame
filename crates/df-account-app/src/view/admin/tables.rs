//! Live tables console pages (`planning/live-tables.md` sections 2, 3 and 5): fleet header,
//! bounded sorted list, table detail with placement history and funding commands, and staff
//! Restart / Stop now / Close confirm steps. Shows state only — never game content.

use super::parts::{
    Tone, can, column, data_table, empty, last_result, number_column, operation_problem, pill,
    plural, reason_hint,
};
use crate::{
    copy, money,
    node::{Node, el, text},
    route::{AdminRoute, Route},
    state::{Field, Form, Intent, TableActionForm, TableDetailScreen, TablesScreen},
    view::{
        ButtonKind, InputKind, TextField, button, error_summary, form, link, page_wide, remote,
        submit_button, text_field,
    },
    wire::{
        OperatorCapability, OperatorView, TableAction, TableDetailView, TableFleet, TableHealth,
        TableListView, TableRow,
    },
};

fn health_tone(health: TableHealth) -> Tone {
    match health {
        TableHealth::Running => Tone::Ok,
        TableHealth::Starting | TableHealth::Restarting | TableHealth::Draining => Tone::Wait,
        TableHealth::WaitingOnFunding | TableHealth::Stopping => Tone::Warn,
        TableHealth::LoopDown | TableHealth::Unresponsive | TableHealth::Crashed => Tone::Bad,
    }
}

fn health_pill(health: TableHealth) -> Node {
    pill(health_tone(health), copy::table_health_label(health))
}

fn age_text(now_ms: u64, at_ms: Option<u64>) -> String {
    match at_ms {
        None => "—".to_owned(),
        Some(at) => {
            let seconds = now_ms.saturating_sub(at) / 1_000;
            if seconds < 60 {
                format!("{seconds}s ago")
            } else {
                format!("{} ago", money::duration(seconds))
            }
        }
    }
}

fn slot_text(row: &TableRow) -> String {
    match (&row.machine, row.slot) {
        (Some(machine), Some(slot)) => format!("{machine} #{slot} (g{})", row.generation),
        (Some(machine), None) => format!("{machine} (g{})", row.generation),
        (None, _) => row.queue_position.map_or_else(
            || format!("unplaced (g{})", row.generation),
            |pos| format!("queued #{pos}"),
        ),
    }
}

pub(super) fn list(screen: &TablesScreen, offset_east_minutes: i32) -> Node {
    let mut page = page_wide(
        "Live tables",
        Some(concat!(
            "Running, queued, and crashed game tables across the fleet. ",
            "State only — never game content."
        )),
    );
    if screen.refresh_failed {
        page = page.child(
            el("p")
                .class("hint")
                .attr("role", "status")
                .text("Could not refresh just now; showing the last loaded tables."),
        );
    }
    page.child(controls(screen))
        .child(remote(&screen.list, "Loading live tables", |view| {
            list_body(view, offset_east_minutes)
        }))
        .into()
}

fn controls(screen: &TablesScreen) -> Node {
    let mut filters = el("div")
        .class("actions")
        .attr("role", "group")
        .attr("aria-label", "Filter tables by health");
    filters = filters.child(button(
        "All",
        Some(Intent::ChooseTableHealth(None)),
        if screen.health.is_none() {
            ButtonKind::Primary
        } else {
            ButtonKind::Secondary
        },
        false,
    ));
    for health in [
        TableHealth::Unresponsive,
        TableHealth::Crashed,
        TableHealth::Stopping,
        TableHealth::Starting,
        TableHealth::Restarting,
        TableHealth::Running,
    ] {
        let is_active = screen.health == Some(health);
        filters = filters.child(button(
            copy::table_health_label(health),
            Some(Intent::ChooseTableHealth(Some(health))),
            if is_active {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            },
            false,
        ));
    }
    filters = filters.child(button(
        "Refresh",
        Some(Intent::RefreshTables),
        ButtonKind::Secondary,
        false,
    ));

    let search = form(Form::TableSearch, "Search live tables")
        .child(text_field(
            TextField {
                field: Field::TableSearch,
                label: "Session id, campaign, or host",
                value: &screen.query,
                kind: InputKind::Text,
                autocomplete: "off",
                hint: Some("An exact session id finds any table, even asleep or stopped."),
            },
            None,
        ))
        .child(submit_button("Search", "Searching", false));

    el("section")
        .class("panel")
        .child(filters)
        .child(search)
        .into()
}

fn fleet_header(fleet: &TableFleet, now_ms: u64, offset_east_minutes: i32) -> Node {
    let lease = if fleet.loop_running {
        let holder = fleet.placer_holder.as_deref().unwrap_or("unknown");
        let until = fleet.lease_until_ms.map_or_else(
            || "—".to_owned(),
            |ms| money::date_time(ms, offset_east_minutes),
        );
        format!("Running ({holder}, lease until {until})")
    } else {
        "Loop not running — health is stale and actions will not be carried out".to_owned()
    };

    let machines = if fleet.machines.is_empty() {
        "No machines reporting".to_owned()
    } else {
        fleet
            .machines
            .iter()
            .map(|m| format!("{}: {}/{} slots", m.machine, m.slots_used, m.slots_total))
            .collect::<Vec<_>>()
            .join(" · ")
    };

    let queue = if fleet.queue_length == 0 {
        "Empty".to_owned()
    } else {
        let wait = fleet
            .oldest_wait_ms
            .map_or_else(String::new, |ms| format!(", oldest wait {}s", ms / 1_000));
        let blocked = if fleet.blocked_count > 0 {
            format!(", {} blocked", fleet.blocked_count)
        } else {
            String::new()
        };
        format!(
            "{}{wait}{blocked}",
            plural(
                u64::from(fleet.queue_length),
                "table waiting",
                "tables waiting"
            )
        )
    };

    let mut summary = el("dl").class("facts").child(fact_row(
        "Placer loop",
        el("span")
            .child(pill(
                if fleet.loop_running {
                    Tone::Ok
                } else {
                    Tone::Bad
                },
                if fleet.loop_running {
                    "Healthy"
                } else {
                    "Loop down"
                },
            ))
            .text(format!(" {lease}")),
    ));
    summary = summary
        .child(fact_row("Machines", text(machines)))
        .child(fact_row("Queue", text(queue)))
        .child(fact_row(
            "Updated",
            text(money::date_time(now_ms, offset_east_minutes)),
        ));

    el("section")
        .class("panel")
        .child(el("h2").text("Fleet"))
        .child(summary)
        .into()
}

fn fact_row(label: &str, value: impl Into<Node>) -> Node {
    el("div")
        .class("fact")
        .child(el("dt").text(label))
        .child(el("dd").child(value))
        .into()
}

fn list_body(view: &TableListView, offset_east_minutes: i32) -> Node {
    let mut section = el("div").child(fleet_header(&view.fleet, view.now_ms, offset_east_minutes));
    if view.truncated {
        section =
            section.child(el("p").class("hint").attr("role", "status").text(
                "Showing 500 of more tables; search by exact session id to inspect another.",
            ));
    }
    if view.rows.is_empty() {
        return section
            .child(empty("No live tables match this filter."))
            .into();
    }
    let columns = [
        column("Health"),
        column("Campaign"),
        column("Host"),
        column("Phase & funding"),
        column("Placement"),
        column("Heartbeat / phone"),
    ];
    let rows = view
        .rows
        .iter()
        .map(|row| {
            let phase = match &row.blocked_reason {
                Some(reason) => {
                    format!("{} · {} (blocked: {reason})", row.phase, row.funding_state)
                }
                None => format!("{} · {}", row.phase, row.funding_state),
            };
            let timing = format!(
                "hb {} · phone {}",
                age_text(view.now_ms, row.last_heartbeat_ms),
                age_text(view.now_ms, row.last_phone_seen_ms)
            );
            vec![
                health_pill(row.health),
                link(
                    &row.campaign_name,
                    Route::Admin(AdminRoute::Table {
                        session_id: row.session_id.clone(),
                    }),
                    "",
                ),
                link(
                    &row.host_email,
                    Route::Admin(AdminRoute::Account {
                        account_id: row.host_account_id.clone(),
                    }),
                    "",
                ),
                text(phase),
                text(slot_text(row)),
                text(timing),
            ]
        })
        .collect();

    section
        .child(data_table("Live game tables", &columns, rows))
        .into()
}

pub(super) fn detail(
    screen: &TableDetailScreen,
    operator: &OperatorView,
    offset_east_minutes: i32,
) -> Node {
    let mut page = page_wide("Live table", Some(&screen.session_id)).child(
        el("div")
            .class("actions")
            .child(link(
                "Back to live tables",
                Route::Admin(AdminRoute::Tables),
                "btn btn-outline",
            ))
            .child(button(
                "Refresh",
                Some(Intent::RefreshTables),
                ButtonKind::Secondary,
                false,
            )),
    );
    if let Some(last) = &screen.last {
        page = page.child(last_result(last));
    }
    page.child(remote(&screen.detail, "Loading table detail", |view| {
        detail_body(screen, view, operator, offset_east_minutes)
    }))
    .into()
}

fn detail_body(
    screen: &TableDetailScreen,
    view: &TableDetailView,
    operator: &OperatorView,
    offset_east_minutes: i32,
) -> Node {
    let row = &view.row;
    let mut facts = el("dl")
        .class("facts")
        .child(fact_row("Health", health_pill(row.health)))
        .child(fact_row("Campaign", text(row.campaign_name.clone())))
        .child(fact_row(
            "Host",
            link(
                &row.host_email,
                Route::Admin(AdminRoute::Account {
                    account_id: row.host_account_id.clone(),
                }),
                "",
            ),
        ))
        .child(fact_row("Session id", text(row.session_id.clone())))
        .child(fact_row("Phase", text(row.phase.clone())))
        .child(fact_row("Funding state", text(row.funding_state.clone())))
        .child(fact_row("Placement", text(slot_text(row))))
        .child(fact_row(
            "Revision / crashes",
            text(format!(
                "rev {} · {} unclean {}",
                row.revision,
                row.unclean_releases,
                if row.unclean_releases == 1 {
                    "release"
                } else {
                    "releases"
                }
            )),
        ))
        .child(fact_row(
            "Last heartbeat",
            text(age_text(view.now_ms, row.last_heartbeat_ms)),
        ))
        .child(fact_row(
            "Last phone seen",
            text(age_text(view.now_ms, row.last_phone_seen_ms)),
        ));

    if let Some(intent) = &view.standing_intent {
        let age = view
            .intent_age_ms
            .map_or_else(String::new, |ms| format!(" ({}s)", ms / 1_000));
        let id = view
            .intent_id
            .as_deref()
            .map_or_else(String::new, |id| format!(" · id {id}"));
        facts = facts.child(fact_row(
            "Standing intent",
            text(format!("{intent}{age}{id}")),
        ));
    }
    if view.restart_pending {
        facts = facts.child(fact_row("Restart pending", text("Yes")));
    }
    if let Some(start_state) = &view.start_state {
        let extra = match (
            view.start_attempt,
            view.seated_count,
            &view.start_abort_reason,
        ) {
            (Some(attempt), Some(seated), Some(abort)) => {
                format!("{start_state} (attempt {attempt}, {seated} seated, abort: {abort})")
            }
            (Some(attempt), Some(seated), None) => {
                format!("{start_state} (attempt {attempt}, {seated} seated)")
            }
            (Some(attempt), None, _) => format!("{start_state} (attempt {attempt})"),
            _ => start_state.clone(),
        };
        facts = facts.child(fact_row("Start decision", text(extra)));
    }
    if let Some(end_cause) = &view.end_cause {
        facts = facts.child(fact_row("End cause", text(end_cause.clone())));
    }

    let mut container = el("div").child(
        el("section")
            .class("panel")
            .child(el("h2").text("Table state"))
            .child(facts),
    );

    if can(operator, OperatorCapability::TableControl) {
        container = container.child(actions_panel(screen, view));
    }

    let placement_cols = [
        column("Placement id"),
        number_column("Gen"),
        column("State"),
        column("Machine"),
        column("Requested"),
        column("Released / cause"),
    ];
    let placement_rows: Vec<Vec<Node>> = view
        .placements
        .iter()
        .map(|pl| {
            let host = match (&pl.machine, pl.slot) {
                (Some(m), Some(s)) => format!("{m} #{s}"),
                (Some(m), None) => m.clone(),
                (None, _) => "—".to_owned(),
            };
            let released = match (pl.released_at_ms, &pl.release_cause) {
                (Some(at), Some(cause)) => {
                    format!("{} ({cause})", money::date_time(at, offset_east_minutes))
                }
                (Some(at), None) => money::date_time(at, offset_east_minutes),
                (None, _) => "Live".to_owned(),
            };
            vec![
                text(pl.placement_id.clone()),
                text(pl.generation.to_string()),
                text(pl.state.clone()),
                text(host),
                text(money::date_time(pl.requested_at_ms, offset_east_minutes)),
                text(released),
            ]
        })
        .collect();
    container = container.child(
        el("section")
            .class("panel")
            .child(el("h2").text("Placement history"))
            .child(if placement_rows.is_empty() {
                empty("No placements recorded for this session yet.")
            } else {
                data_table("Placement history", &placement_cols, placement_rows)
            }),
    );

    let cmd_cols = [
        number_column("Seq"),
        column("Operation"),
        column("State"),
        number_column("Attempts"),
        column("Age"),
    ];
    let cmd_rows: Vec<Vec<Node>> = view
        .funding_commands
        .iter()
        .map(|cmd| {
            vec![
                text(cmd.seq.to_string()),
                text(cmd.operation.clone()),
                text(cmd.state.clone()),
                text(cmd.attempts.to_string()),
                text(format!("{}s", cmd.age_ms / 1_000)),
            ]
        })
        .collect();
    container = container.child(
        el("section")
            .class("panel")
            .child(el("h2").text("Funding commands"))
            .child(if cmd_rows.is_empty() {
                empty("No funding commands recorded.")
            } else {
                data_table("Funding commands", &cmd_cols, cmd_rows)
            }),
    );

    container.into()
}

fn action_copy(action: TableAction) -> (&'static str, &'static str, &'static str, ButtonKind) {
    match action {
        TableAction::Restart => (
            "Restart table",
            "Drains and places a fresh table generation for this session.",
            "Confirm restart",
            ButtonKind::Primary,
        ),
        TableAction::Stop => (
            "Stop now",
            concat!(
                "Stops the running table host and puts the session asleep. ",
                "Any play not yet saved is lost; the host can wake the table later."
            ),
            "Confirm stop now",
            ButtonKind::Destructive,
        ),
        TableAction::Close => (
            "Close the session",
            concat!(
                "Ends this session permanently as closed by support and settles funding. ",
                "This cannot be undone."
            ),
            "Confirm close session",
            ButtonKind::Destructive,
        ),
    }
}

fn actions_panel(screen: &TableDetailScreen, view: &TableDetailView) -> Node {
    let mut section = el("section")
        .class("panel")
        .child(el("h2").text("Staff actions"));

    if view.offered_actions.is_empty() {
        return section
            .child(
                el("p")
                    .class("hint")
                    .text("No staff actions are available in this table's current state."),
            )
            .into();
    }

    let mut buttons = el("div").class("actions");
    for action in &view.offered_actions {
        let (label, _, _, kind) = action_copy(*action);
        buttons = buttons.child(button(
            label,
            Some(Intent::OpenTableAction(*action)),
            kind,
            screen.action.is_some(),
        ));
    }
    section = section.child(buttons);

    if let Some(action_form) = &screen.action {
        section = section.child(confirm_action_form(action_form));
    }
    section.into()
}

fn confirm_action_form(action_form: &TableActionForm) -> Node {
    let (title, warning, submit_label, _) = action_copy(action_form.action);
    let error = action_form.submit.error();
    let busy = action_form.submit.is_sending() || action_form.operation.ready().is_none();
    let hint = reason_hint(&action_form.reason);
    let mut panel = el("div")
        .class("panel")
        .attr("role", "region")
        .attr("aria-label", title)
        .child(el("h3").text(title))
        .child(el("p").class("hint").text(warning));
    if let Some(problem) = operation_problem(&action_form.operation) {
        panel = panel.child(problem);
    }
    panel
        .child(
            form(Form::TableAction, title)
                .child(error_summary(error))
                .child(text_field(
                    TextField {
                        field: Field::TableActionReason,
                        label: "Audit reason",
                        value: &action_form.reason,
                        kind: InputKind::Text,
                        autocomplete: "off",
                        hint: Some(&hint),
                    },
                    error,
                ))
                .child(
                    el("div")
                        .class("actions")
                        .child(submit_button(submit_label, "Applying", busy))
                        .child(button(
                            "Cancel",
                            Some(Intent::CancelEdit),
                            ButtonKind::Secondary,
                            action_form.submit.is_sending(),
                        )),
                ),
        )
        .into()
}
