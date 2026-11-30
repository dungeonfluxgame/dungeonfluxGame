//! Play history and generated assets.

use super::{inline_problem, plural};
use crate::view::{ButtonKind, button, launcher_link, page_wide, remote, toggle_button};
use crate::{
    copy, money,
    node::{Node, el},
    route::Route,
    state::{AssetsScreen, Intent, Model, PlaySessionsScreen, Submit},
    wire::{AssetHoldState, AssetKind, AssetRow, PlaySessionRow},
};

pub(in crate::view) fn play_sessions(screen: &PlaySessionsScreen, model: &Model) -> Node {
    let offset = model.offset_east_minutes;
    page_wide(
        copy::PLAY_HISTORY_TITLE,
        Some("Every table session you took part in, newest first."),
    )
    .child(remote(
        &screen.sessions,
        "Loading your play history",
        |rows| sessions_content(screen, rows, offset, model),
    ))
    .into()
}

fn sessions_content(
    screen: &PlaySessionsScreen,
    rows: &[PlaySessionRow],
    offset: i32,
    model: &Model,
) -> Node {
    if rows.is_empty() {
        return el("div")
            .class("empty")
            .child(el("p").text("You have not played a session yet."))
            .child(launcher_link(
                "Play now",
                "Play now (opens the game launcher in a new tab)",
                None,
                model,
                "btn btn-gilt",
            ))
            .into();
    }
    let list = el("ul")
        .class("rows history-rows")
        .children(rows.iter().map(|row| {
            let started = money::date_time(row.started_at_ms, offset);
            let when = if row.ended_at_ms.is_some() {
                started.clone()
            } else {
                format!("{started}, still playing")
            };
            let mut item = el("li").child(
                el("div")
                    .class("row-main")
                    .child(
                        el("span")
                            .class("row-title")
                            .text(row.campaign_name.clone()),
                    )
                    .child(el("span").class("row-meta").text(format!(
                        "{when}. {} played. {}. {} spent.",
                        money::duration(row.duration_seconds),
                        plural(row.players, "player"),
                        money::charge(row.spent_micro_dollars)
                    ))),
            );
            if row.ended_at_ms.is_some() {
                item = item.child(
                    el("div").class("row-actions").child(
                        el("a")
                            .class("btn btn-outline btn-small")
                            .attr("href", share_route(row).path())
                            .attr(
                                "aria-label",
                                format!("Share session: {}, {started}", row.campaign_name),
                            )
                            .on_click(Intent::Go(share_route(row)))
                            .text("Share session"),
                    ),
                );
            }
            item.into()
        }));
    let mut content = el("div").child(list);
    if let Submit::Refused(error) = screen.more {
        content = content.child(inline_problem(error));
    }
    if screen.next_cursor.is_some() {
        content = content.child(more_button(
            &screen.more,
            "Loading older sessions",
            "Show older",
            Intent::LoadOlderPlaySessions,
        ));
    }
    content.into()
}

fn share_route(row: &PlaySessionRow) -> Route {
    Route::Share {
        session_id: row.session_id.clone(),
    }
}

/// The button under a list that loads the next page; after a refusal it says it will try again.
fn more_button(more: &Submit, sending_label: &str, label: &str, intent: Intent) -> Node {
    let is_sending = more.is_sending();
    el("div")
        .class("actions")
        .child(button(
            if is_sending {
                sending_label
            } else if matches!(more, Submit::Refused(_)) {
                "Try again"
            } else {
                label
            },
            Some(intent),
            ButtonKind::Secondary,
            is_sending,
        ))
        .into()
}

pub(in crate::view) fn assets(screen: &AssetsScreen, offset: i32) -> Node {
    page_wide(
        "Assets",
        Some("Pictures, music and video made for your tables."),
    )
    .child(
        el("div")
            .class("chips")
            .attr("role", "group")
            .attr("aria-label", "Show kinds of media")
            .child(filter_chip(screen, "All kinds", None))
            .child(filter_chip(screen, "Portraits", Some(AssetKind::Portrait)))
            .child(filter_chip(
                screen,
                "Scene pictures",
                Some(AssetKind::Scene),
            ))
            .child(filter_chip(screen, "Music", Some(AssetKind::Music)))
            .child(filter_chip(screen, "Video", Some(AssetKind::Video))),
    )
    .child(remote(&screen.assets, "Loading your assets", |rows| {
        assets_content(screen, rows, offset)
    }))
    .into()
}

fn filter_chip(screen: &AssetsScreen, label: &str, kind: Option<AssetKind>) -> Node {
    toggle_button(label, Intent::SetAssetKind(kind), screen.kind == kind)
}

fn assets_content(screen: &AssetsScreen, rows: &[AssetRow], offset: i32) -> Node {
    if rows.is_empty() {
        return empty_assets(screen.kind);
    }
    let mut content = el("div").child(
        el("p")
            .class("fine asset-count")
            .text(format!("{} assets in total.", screen.total)),
    );
    content = content.child(
        el("ul")
            .class("asset-grid")
            .children(rows.iter().map(|row| asset_row(row, offset))),
    );
    if let Submit::Refused(error) = screen.more {
        content = content.child(inline_problem(error));
    }
    if screen.next_cursor.is_some() {
        content = content.child(more_button(
            &screen.more,
            "Loading more assets",
            "Show more",
            Intent::LoadOlderAssets,
        ));
    }
    content.into()
}

/// First use and a chosen kind with nothing in it are different: only the second can be cleared.
fn empty_assets(kind: Option<AssetKind>) -> Node {
    let Some(kind) = kind else {
        return el("p").class("empty").text(copy::NO_ASSETS_YET).into();
    };
    el("div")
        .class("empty")
        .child(el("p").text(format!(
            "You have no {} yet.",
            copy::asset_kind_plural(kind)
        )))
        .child(button(
            "Show all kinds",
            Some(Intent::SetAssetKind(None)),
            ButtonKind::Secondary,
            false,
        ))
        .into()
}

fn asset_row(row: &AssetRow, offset: i32) -> Node {
    let mut tile = el("span")
        .class(asset_tile_class(row.kind))
        .attr("aria-hidden", "true");
    if let Some(url) = &row.thumbnail_url {
        // The kind icon is drawn under the picture, so a picture that does not load leaves the
        // icon, not an empty box.
        tile = tile.child(
            el("img")
                .class("asset-thumb")
                .attr("src", url.clone())
                .attr("alt", ""),
        );
    }
    let campaign = row.campaign_name.as_deref().unwrap_or("No campaign");
    let made = money::date_time(row.created_at_ms, offset);
    let mut title = el("span")
        .class("asset-title")
        .text(copy::asset_kind_name(row.kind));
    if row.hold_state != AssetHoldState::Ready {
        title = title.text(" ").child(
            el("span")
                .class("pill pill-warn")
                .text(copy::asset_hold_name(row.hold_state)),
        );
    }
    let mut item = el("li").class("asset-item").child(tile).child(
        el("div")
            .class("asset-main")
            .child(title)
            .child(el("span").class("asset-meta").text(format!(
                "{campaign}. Made {made}. {}.",
                money::file_size(row.size_bytes)
            ))),
    );
    // A ready asset opens in the browser's own viewer or player, in a new tab.
    if let (AssetHoldState::Ready, Some(url)) = (row.hold_state, &row.media_url) {
        let (verb, class) = match row.kind {
            AssetKind::Portrait | AssetKind::Scene => ("View", "btn btn-outline btn-small"),
            AssetKind::Music | AssetKind::Video => ("Play", "btn btn-outline btn-small"),
        };
        item = item.child(
            el("div").class("asset-actions").child(
                el("a")
                    .class(class)
                    .attr("href", url.clone())
                    .attr("target", "_blank")
                    .attr("rel", "noopener")
                    .attr(
                        "aria-label",
                        format!(
                            "{verb} {} from {campaign}, made {made}",
                            copy::asset_kind_name(row.kind)
                        ),
                    )
                    .text(verb),
            ),
        );
    }
    item.into()
}

/// The class that draws a kind's icon under (or instead of) the thumbnail.
const fn asset_tile_class(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Portrait => "asset-tile asset-tile-portrait",
        AssetKind::Scene => "asset-tile asset-tile-scene",
        AssetKind::Music => "asset-tile asset-tile-music",
        AssetKind::Video => "asset-tile asset-tile-video",
    }
}
