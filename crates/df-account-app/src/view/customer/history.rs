//! Play history and generated assets.

use super::inline_problem;
use crate::view::{
    ButtonKind, button, error_summary, launcher_link, page_wide, remote, safe_href, toggle_button,
};
use crate::{
    copy, money,
    node::{Node, el},
    route::Route,
    state::{AssetsScreen, Intent, Model, PlaySessionsScreen, Submit},
    wire::{AssetHoldState, AssetKind, AssetRow, PlaySessionRow},
};

pub(in crate::view) fn play_sessions(
    screen: &PlaySessionsScreen,
    model: &Model,
    lang: crate::copy::Lang,
) -> Node {
    let offset = model.offset_east_minutes;
    page_wide(
        copy::shell::PLAY_HISTORY.get(lang),
        Some(copy::history::PLAY_HISTORY_LEDE.get(lang)),
    )
    .child(remote(
        &screen.sessions,
        copy::history::LOADING_PLAY_HISTORY.get(lang),
        |rows| sessions_content(screen, rows, offset, model, lang),
    ))
    .into()
}

fn sessions_content(
    screen: &PlaySessionsScreen,
    rows: &[PlaySessionRow],
    offset: i32,
    model: &Model,
    lang: copy::Lang,
) -> Node {
    if rows.is_empty() {
        let mut empty = el("div")
            .class("empty")
            .child(el("p").text(copy::history::NOT_PLAYED_YET.get(lang)))
            .child(error_summary(model.starting_live_session.error()))
            .child(launcher_link(
                copy::shell::PLAY_NOW.get(lang),
                copy::shell::PLAY_NOW_ARIA.get(lang),
                None,
                model,
                "btn btn-gilt",
            ));
        if let Some(session) = &model.live_session {
            empty = empty.child(super::live_session_links(session, model, lang));
        }
        return empty.into();
    }
    let list = el("ul")
        .class("rows history-rows")
        .children(rows.iter().map(|row| {
            let started = money::date_time_in(lang, row.started_at_ms, offset);
            let when = if row.ended_at_ms.is_some() {
                started.clone()
            } else {
                copy::history::still_playing(lang, &started)
            };
            let mut item = el("li").child(
                el("div")
                    .class("row-main")
                    .child(
                        el("span")
                            .class("row-title")
                            .text(row.campaign_name.clone()),
                    )
                    .child(
                        el("span")
                            .class("row-meta")
                            .text(copy::history::session_meta(
                                lang,
                                &when,
                                &money::duration(row.duration_seconds),
                                &copy::shell::players(lang, row.players),
                                &money::charge(row.spent_micro_dollars),
                            )),
                    ),
            );
            if row.ended_at_ms.is_some() {
                item = item.child(
                    el("div").class("row-actions").child(
                        el("a")
                            .class("btn btn-outline btn-small")
                            .attr("href", share_route(row).path())
                            .attr(
                                "aria-label",
                                copy::history::share_session_name(
                                    lang,
                                    &row.campaign_name,
                                    &started,
                                ),
                            )
                            .on_click(Intent::Go(share_route(row)))
                            .text(copy::history::SHARE_SESSION.get(lang)),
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
            lang,
            &screen.more,
            copy::history::LOADING_OLDER_SESSIONS.get(lang),
            copy::history::SHOW_OLDER.get(lang),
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
fn more_button(
    lang: copy::Lang,
    more: &Submit,
    sending_label: &str,
    label: &str,
    intent: Intent,
) -> Node {
    let is_sending = more.is_sending();
    el("div")
        .class("actions")
        .child(button(
            if is_sending {
                sending_label
            } else if matches!(more, Submit::Refused(_)) {
                copy::shell::TRY_AGAIN.get(lang)
            } else {
                label
            },
            Some(intent),
            ButtonKind::Secondary,
            is_sending,
        ))
        .into()
}

pub(in crate::view) fn assets(screen: &AssetsScreen, offset: i32, lang: crate::copy::Lang) -> Node {
    page_wide(
        copy::shell::ASSETS.get(lang),
        Some(copy::history::ASSETS_LEDE.get(lang)),
    )
    .child(
        el("div")
            .class("chips")
            .attr("role", "group")
            .attr("aria-label", copy::history::SHOW_KINDS_OF_MEDIA.get(lang))
            .child(filter_chip(
                screen,
                copy::history::ALL_KINDS.get(lang),
                None,
            ))
            .child(filter_chip(
                screen,
                copy::history::PORTRAITS.get(lang),
                Some(AssetKind::Portrait),
            ))
            .child(filter_chip(
                screen,
                copy::history::SCENE_PICTURES.get(lang),
                Some(AssetKind::Scene),
            ))
            .child(filter_chip(
                screen,
                copy::history::MUSIC_FILTER.get(lang),
                Some(AssetKind::Music),
            ))
            .child(filter_chip(
                screen,
                copy::history::VIDEO_FILTER.get(lang),
                Some(AssetKind::Video),
            )),
    )
    .child(remote(
        &screen.assets,
        copy::history::LOADING_ASSETS.get(lang),
        |rows| assets_content(screen, rows, offset, lang),
    ))
    .into()
}

fn filter_chip(screen: &AssetsScreen, label: &str, kind: Option<AssetKind>) -> Node {
    toggle_button(label, Intent::SetAssetKind(kind), screen.kind == kind)
}

fn assets_content(screen: &AssetsScreen, rows: &[AssetRow], offset: i32, lang: copy::Lang) -> Node {
    if rows.is_empty() {
        return empty_assets(screen.kind, lang);
    }
    let mut content = el("div").child(
        el("p")
            .class("fine asset-count")
            .text(copy::history::assets_in_total(lang, screen.total)),
    );
    content = content.child(
        el("ul")
            .class("asset-grid")
            .children(rows.iter().map(|row| asset_row(row, offset, lang))),
    );
    if let Submit::Refused(error) = screen.more {
        content = content.child(inline_problem(error));
    }
    if screen.next_cursor.is_some() {
        content = content.child(more_button(
            lang,
            &screen.more,
            copy::history::LOADING_MORE_ASSETS.get(lang),
            copy::history::SHOW_MORE.get(lang),
            Intent::LoadOlderAssets,
        ));
    }
    content.into()
}

/// First use and a chosen kind with nothing in it are different: only the second can be cleared.
fn empty_assets(kind: Option<AssetKind>, lang: copy::Lang) -> Node {
    let Some(kind) = kind else {
        return el("p")
            .class("empty")
            .text(copy::history::NO_ASSETS_YET.get(lang))
            .into();
    };
    el("div")
        .class("empty")
        .child(el("p").text(copy::history::no_assets_of_kind(lang, kind)))
        .child(button(
            copy::history::SHOW_ALL_KINDS.get(lang),
            Some(Intent::SetAssetKind(None)),
            ButtonKind::Secondary,
            false,
        ))
        .into()
}

fn asset_row(row: &AssetRow, offset: i32, lang: copy::Lang) -> Node {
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
    let campaign = row
        .campaign_name
        .as_deref()
        .unwrap_or(copy::history::NO_CAMPAIGN.get(lang));
    let made = money::date_time_in(lang, row.created_at_ms, offset);
    let kind_name = copy::history::asset_kind_name(lang, row.kind);
    let mut title = el("span").class("asset-title").text(kind_name);
    if row.hold_state != AssetHoldState::Ready {
        title = title.text(" ").child(
            el("span")
                .class("pill pill-warn")
                .text(copy::history::asset_hold_name(lang, row.hold_state)),
        );
    }
    let mut item = el("li").class("asset-item").child(tile).child(
        el("div")
            .class("asset-main")
            .child(title)
            .child(
                el("span")
                    .class("asset-meta")
                    .text(copy::history::asset_meta(
                        lang,
                        campaign,
                        &made,
                        &money::file_size(lang, row.size_bytes),
                    )),
            ),
    );
    // A ready asset opens in the browser's own viewer or player, in a new tab.
    if let (AssetHoldState::Ready, Some(url)) =
        (row.hold_state, row.media_url.as_deref().and_then(safe_href))
    {
        let verb = match row.kind {
            AssetKind::Portrait | AssetKind::Scene => copy::history::VIEW.get(lang),
            AssetKind::Music | AssetKind::Video => copy::history::PLAY.get(lang),
        };
        item = item.child(
            el("div").class("asset-actions").child(
                el("a")
                    .class("btn btn-outline btn-small")
                    .attr("href", url)
                    .attr("target", "_blank")
                    .attr("rel", "noopener")
                    .attr(
                        "aria-label",
                        copy::history::asset_action_name(lang, verb, kind_name, campaign, &made),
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
