//! A campaign's overview at `/app/campaigns/:id`: members, invitations, the room code, people
//! waiting to join, and the way into the lobby (plan 9.4, 9.6; S1 8.2, 8.3, 8.6).

use super::{actions, is_busy, lit_panel, panel, pill, row_button};
use crate::{
    copy, money,
    node::{Element, Node, el},
    route::Route,
    state::{CampaignScreen, Field, Form, Intent, Remote, RequestDecision},
    view::{
        ButtonKind, RadioChoice, button, checkbox, error_summary, fact, facts, failed, form, link,
        loading, page, page_wide, radio_group, status_line, submit_button,
    },
    wire_campaign::{
        CampaignOverview, FundingModel, InvitationKind, InvitationRow, JoinMode, JoinRequestRow,
        MemberRow, RoomCodeState,
    },
};

pub(in crate::view) fn overview(
    screen: &CampaignScreen,
    offset_east_minutes: i32,
    lang: copy::Lang,
) -> Node {
    let overview = match &screen.overview {
        Remote::Loading => {
            return page(copy::shell::CAMPAIGN.get(lang), None)
                .child(loading(copy::campaign::OPENING_CAMPAIGN.get(lang)))
                .into();
        }
        Remote::Failed(error) => {
            return page(copy::shell::CAMPAIGN.get(lang), None)
                .child(failed(*error))
                .into();
        }
        Remote::Ready(overview) => overview,
    };
    let is_busy = is_busy(screen.action, &screen.operation);
    let last_saved = overview.last_saved_at_ms.map_or_else(
        || copy::campaign::NOT_SAVED_YET.get(lang).to_owned(),
        |at_ms| money::date_time_in(lang, at_ms, offset_east_minutes),
    );
    let mut sections = el("div").class("stack");
    sections = sections.child(play_panel(overview, is_busy, lang));
    if overview.can_invite {
        sections = sections
            .child(requests_panel(
                &overview.join_requests,
                offset_east_minutes,
                is_busy,
                lang,
            ))
            .child(members_panel(&overview.members, lang))
            .child(invitations_panel(
                screen,
                overview,
                offset_east_minutes,
                is_busy,
                lang,
            ))
            .child(room_code_panel(&overview.room_code, is_busy, lang));
    } else {
        sections = sections.child(members_panel(&overview.members, lang));
    }
    if let Some(settings) = screen.settings.as_ref()
        && screen.can_edit_settings
    {
        let error = screen.action.error();
        sections = sections.child(
            form(
                Form::CampaignSettings,
                copy::campaign::CAMPAIGN_SETTINGS.get(lang),
            )
            .child(el("h2").text(copy::campaign::CAMPAIGN_SETTINGS.get(lang)))
            .child(
                el("fieldset")
                    .class("choices")
                    .child(el("legend").text(copy::campaign::CO_HOSTS_CAN.get(lang)))
                    .child(checkbox(
                        Field::CoHostsCanInvite,
                        copy::campaign::CO_HOSTS_INVITE.get(lang),
                        settings.draft.co_hosts_can_invite,
                        error,
                    ))
                    .child(checkbox(
                        Field::CoHostsCanStart,
                        copy::campaign::CO_HOSTS_START.get(lang),
                        settings.draft.co_hosts_can_start,
                        error,
                    ))
                    .child(checkbox(
                        Field::CoHostsCanExport,
                        copy::campaign::CO_HOSTS_EXPORT.get(lang),
                        settings.draft.co_hosts_can_export,
                        error,
                    )),
            )
            .child(radio_group(
                copy::campaign::WHO_PAYS.get(lang),
                Field::FundingChoice,
                [FundingModel::Sponsor, FundingModel::SharedPot]
                    .into_iter()
                    .map(|funding| RadioChoice {
                        field: Field::FundingChoice,
                        value: match funding {
                            FundingModel::Sponsor => "sponsor",
                            FundingModel::SharedPot => "shared",
                        },
                        title: match funding {
                            FundingModel::Sponsor => copy::campaign::SPONSOR_TITLE.get(lang),
                            FundingModel::SharedPot => copy::campaign::SHARED_POT_TITLE.get(lang),
                        }
                        .to_owned(),
                        detail: match funding {
                            FundingModel::Sponsor => copy::campaign::SPONSOR_DETAIL.get(lang),
                            FundingModel::SharedPot => copy::campaign::SHARED_POT_DETAIL.get(lang),
                        }
                        .to_owned(),
                        is_checked: settings.draft.funding == funding,
                    })
                    .collect(),
                error,
            ))
            .child(radio_group(
                copy::campaign::HOW_PEOPLE_JOIN.get(lang),
                Field::JoinModeChoice,
                [JoinMode::LinkOnly, JoinMode::LinkAndRoomCode]
                    .into_iter()
                    .map(|mode| RadioChoice {
                        field: Field::JoinModeChoice,
                        value: match mode {
                            JoinMode::LinkOnly => "link",
                            JoinMode::LinkAndRoomCode => "code",
                        },
                        title: match mode {
                            JoinMode::LinkOnly => copy::campaign::LINK_ONLY_TITLE.get(lang),
                            JoinMode::LinkAndRoomCode => {
                                copy::campaign::LINK_AND_CODE_TITLE.get(lang)
                            }
                        }
                        .to_owned(),
                        detail: match mode {
                            JoinMode::LinkOnly => copy::campaign::LINK_ONLY_DETAIL.get(lang),
                            JoinMode::LinkAndRoomCode => {
                                copy::campaign::LINK_AND_CODE_DETAIL.get(lang)
                            }
                        }
                        .to_owned(),
                        is_checked: settings.draft.join_mode == mode,
                    })
                    .collect(),
                error,
            ))
            .child(submit_button(
                copy::shell::SAVE_SETTINGS.get(lang),
                copy::campaign::SAVING.get(lang),
                screen.action.is_sending(),
            )),
        );
    }
    if let Some(error) = screen.settings_error {
        sections = sections.child(failed(error));
    }
    let mut shell = page_wide(&overview.name, None).child(error_summary(screen.action.error()));
    if let Remote::Failed(error) = &screen.operation {
        shell = shell.child(failed(*error));
    }
    shell
        .child(facts(vec![
            fact(
                copy::campaign::YOUR_ROLE.get(lang),
                copy::campaign::role_name(lang, overview.my_role),
            ),
            fact(copy::campaign::LAST_SAVED.get(lang), last_saved),
            fact(
                copy::campaign::STORED_MEDIA.get(lang),
                storage_text(overview.storage, lang),
            ),
        ]))
        .child(sections.child(leave_panel(screen, &overview.name, is_busy, lang)))
        .into()
}

fn play_panel(overview: &CampaignOverview, is_busy: bool, lang: copy::Lang) -> Element {
    let panel = lit_panel(copy::campaign::PLAY.get(lang));
    match (&overview.live_session_id, overview.can_open_lobby) {
        (Some(session_id), _) => panel
            .child(el("p").text(copy::campaign::SESSION_OPEN.get(lang)))
            .child(actions(vec![
                link(
                    copy::campaign::SEE_WHO_JOINED.get(lang),
                    Route::Lobby {
                        session_id: session_id.clone(),
                    },
                    "btn btn-outline",
                ),
                link(
                    copy::campaign::OPEN_THE_GAME.get(lang),
                    Route::Play {
                        session_id: session_id.clone(),
                    },
                    "btn btn-gilt",
                ),
            ])),
        (None, true) => panel
            .child(el("p").text(copy::campaign::OPEN_LOBBY_WHEN_READY.get(lang)))
            .child(actions(vec![button(
                copy::campaign::OPEN_THE_LOBBY.get(lang),
                Some(Intent::OpenLobby),
                ButtonKind::Primary,
                is_busy,
            )])),
        (None, false) => panel.child(el("p").text(copy::campaign::LOBBY_NOT_OPEN.get(lang))),
    }
}

fn members_panel(members: &[MemberRow], lang: copy::Lang) -> Element {
    let mut list = el("ul").class("rows");
    for member in members {
        let mut title = el("span")
            .class("row-title")
            .text(member.display_name.clone());
        if member.is_me {
            title = title
                .text(" ")
                .child(pill(copy::campaign::YOU.get(lang), "pill-wait"));
        }
        list = list.child(
            el("li").child(
                el("div").class("row-main").child(title).child(
                    el("span")
                        .class("row-meta")
                        .text(copy::campaign::role_name(lang, member.role)),
                ),
            ),
        );
    }
    panel(copy::campaign::MEMBERS.get(lang)).child(list)
}

fn invitations_panel(
    screen: &CampaignScreen,
    overview: &CampaignOverview,
    offset_east_minutes: i32,
    is_busy: bool,
    lang: copy::Lang,
) -> Element {
    let mut panel = panel(copy::campaign::INVITE_PEOPLE.get(lang))
        .child(el("p").text(copy::campaign::PLAYER_TAKES_SEAT.get(lang)))
        .child(actions(vec![
            button(
                copy::campaign::CREATE_PLAYER_INVITATION.get(lang),
                Some(Intent::CreateInvitation(InvitationKind::Player)),
                ButtonKind::Primary,
                is_busy,
            ),
            button(
                copy::campaign::CREATE_CONTRIBUTOR_INVITATION.get(lang),
                Some(Intent::CreateInvitation(InvitationKind::Contributor)),
                ButtonKind::Secondary,
                is_busy,
            ),
        ]));
    if let Some(created) = &screen.created_link {
        panel = panel
            .child(status_line(copy::campaign::LINK_CREATED_ONCE.get(lang)))
            .child(
                el("div")
                    .class("copy-field")
                    .child(el("code").text(created.link.clone()))
                    .child(button(
                        copy::campaign::COPY_LINK.get(lang),
                        Some(Intent::CopyText(created.link.clone())),
                        ButtonKind::Secondary,
                        false,
                    )),
            );
    }
    panel = panel.child(el("h3").text(copy::campaign::INVITATIONS_SENT.get(lang)));
    if overview.invitations.is_empty() {
        return panel.child(
            el("p")
                .class("hint")
                .text(copy::campaign::NO_INVITATIONS_YET.get(lang)),
        );
    }
    let mut list = el("ul").class("rows");
    for invitation in &overview.invitations {
        list = list.child(invitation_row(
            invitation,
            offset_east_minutes,
            is_busy,
            lang,
        ));
    }
    panel.child(list)
}

fn invitation_row(
    invitation: &InvitationRow,
    offset_east_minutes: i32,
    is_busy: bool,
    lang: copy::Lang,
) -> Node {
    let name = copy::campaign::invitation_name(lang, invitation.kind);
    let expires = money::date_time_in(lang, invitation.expires_at_ms, offset_east_minutes);
    el("li")
        .child(
            el("div")
                .class("row-main")
                .child(el("span").class("row-title").text(name))
                .child(
                    el("span")
                        .class("row-meta")
                        .text(copy::campaign::invitation_use(
                            lang,
                            invitation.uses,
                            invitation.maximum_uses,
                            &expires,
                        )),
                ),
        )
        .child(row_button(
            copy::campaign::REVOKE.get(lang),
            copy::campaign::revoke_named(lang, name, &expires),
            Intent::RevokeInvitation {
                invitation_id: invitation.invitation_id.clone(),
            },
            ButtonKind::Destructive,
            is_busy,
        ))
        .into()
}

fn room_code_panel(room_code: &RoomCodeState, is_busy: bool, lang: copy::Lang) -> Element {
    let panel = panel(copy::shell::ROOM_CODE.get(lang));
    match room_code {
        RoomCodeState::Off => panel.child(el("p").text(copy::campaign::ROOM_CODES_OFF.get(lang))),
        RoomCodeState::Active { code } => panel
            .child(el("p").child(el("span").class("code-box").text(code.clone())))
            .child(el("p").text(copy::campaign::CODE_ASKS_TO_JOIN.get(lang)))
            .child(actions(vec![button(
                copy::campaign::ROTATE_CODE.get(lang),
                Some(Intent::RotateCode),
                ButtonKind::Secondary,
                is_busy,
            )]))
            .child(
                el("p")
                    .class("hint")
                    .text(copy::campaign::ROTATING_STOPS_OLD.get(lang)),
            ),
    }
}

fn requests_panel(
    requests: &[JoinRequestRow],
    offset_east_minutes: i32,
    is_busy: bool,
    lang: copy::Lang,
) -> Element {
    let panel = panel(copy::campaign::PEOPLE_ASKING.get(lang));
    if requests.is_empty() {
        return panel.child(
            el("p")
                .class("hint")
                .text(copy::campaign::NOBODY_WAITING.get(lang)),
        );
    }
    let mut list = el("ul").class("rows");
    for request in requests {
        list = list.child(request_row(request, offset_east_minutes, is_busy, lang));
    }
    panel.child(list)
}

fn request_row(
    request: &JoinRequestRow,
    offset_east_minutes: i32,
    is_busy: bool,
    lang: copy::Lang,
) -> Node {
    let who = &request.display_name;
    let decide = |decision| Intent::DecideRequest {
        request_id: request.request_id.clone(),
        decision,
    };
    el("li")
        .child(
            el("div")
                .class("row-main")
                .child(el("span").class("row-title").text(who.clone()))
                .child(el("span").class("row-meta").text(copy::campaign::asked_at(
                    lang,
                    &money::date_time_in(lang, request.requested_at_ms, offset_east_minutes),
                ))),
        )
        .child(
            el("div")
                .class("row-actions")
                .child(row_button(
                    copy::campaign::APPROVE_AS_PLAYER.get(lang),
                    copy::campaign::approve_as_player_named(lang, who),
                    decide(RequestDecision::Approve(InvitationKind::Player)),
                    ButtonKind::Primary,
                    is_busy,
                ))
                .child(row_button(
                    copy::campaign::APPROVE_AS_CONTRIBUTOR.get(lang),
                    copy::campaign::approve_as_contributor_named(lang, who),
                    decide(RequestDecision::Approve(InvitationKind::Contributor)),
                    ButtonKind::Secondary,
                    is_busy,
                ))
                .child(row_button(
                    copy::campaign::DENY.get(lang),
                    copy::campaign::deny_named(lang, who),
                    decide(RequestDecision::Deny),
                    ButtonKind::Destructive,
                    is_busy,
                )),
        )
        .into()
}

fn leave_panel(
    screen: &CampaignScreen,
    campaign_name: &str,
    is_busy: bool,
    lang: copy::Lang,
) -> Element {
    let panel = panel(copy::campaign::LEAVE_THIS_CAMPAIGN.get(lang));
    if !screen.is_confirming_leave {
        return panel.child(actions(vec![button(
            copy::campaign::LEAVE_CAMPAIGN.get(lang),
            Some(Intent::AskLeave),
            ButtonKind::Quiet,
            false,
        )]));
    }
    panel
        .child(
            el("p")
                .attr("role", "alert")
                .text(copy::campaign::leave_question(lang, campaign_name)),
        )
        .child(actions(vec![
            button(
                copy::campaign::YES_LEAVE.get(lang),
                Some(Intent::LeaveCampaign),
                ButtonKind::Destructive,
                is_busy,
            ),
            button(
                copy::campaign::STAY.get(lang),
                Some(Intent::CancelEdit),
                ButtonKind::Secondary,
                false,
            ),
        ]))
}

/// The media storage fact: totals from the media service, or that they cannot be read now.
fn storage_text(storage: crate::wire_campaign::StorageView, lang: copy::Lang) -> String {
    match storage {
        crate::wire_campaign::StorageView::Known {
            committed_bytes,
            reserved_bytes,
        } => copy::campaign::storage_known(
            lang,
            committed_bytes as f64 / 1_000_000.0,
            reserved_bytes as f64 / 1_000_000.0,
        ),
        crate::wire_campaign::StorageView::Unavailable => {
            copy::campaign::NOT_AVAILABLE_NOW.get(lang).to_owned()
        }
    }
}

#[cfg(test)]
mod i18n_tests {
    use super::*;
    use crate::{
        state::Submit,
        wire_campaign::{CampaignRole, StorageView},
    };

    #[test]
    fn the_overview_renders_in_spanish_when_asked() {
        let data = CampaignOverview {
            campaign_id: "camp-1".to_owned(),
            name: "Friday table".to_owned(),
            my_role: CampaignRole::Host,
            can_invite: true,
            can_open_lobby: true,
            members: vec![MemberRow {
                display_name: "Ana".to_owned(),
                role: CampaignRole::Host,
                is_me: true,
            }],
            invitations: Vec::new(),
            join_requests: Vec::new(),
            room_code: RoomCodeState::Off,
            live_session_id: None,
            last_saved_at_ms: None,
            storage: StorageView::Unavailable,
        };
        let screen = CampaignScreen {
            campaign_id: "camp-1".to_owned(),
            overview: Remote::Ready(data),
            operation: Remote::Ready("operation-1".to_owned()),
            action: Submit::Idle,
            created_link: None,
            is_confirming_leave: false,
            settings: None,
            settings_error: None,
            can_edit_settings: false,
        };
        let text = overview(&screen, 0, copy::Lang::Es).text_content();
        assert!(text.contains("Invitar a personas"));
        assert!(text.contains("Abrir la sala de espera"));
        assert!(!text.contains("Invite people"));
        assert!(!text.contains("Open the lobby"));
    }
}
