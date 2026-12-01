//! The customer table pace screen.

use super::{section, submit_control};
use crate::view::{
    ButtonKind, InputKind, RadioChoice, TextField, button, checkbox, credit_tabs, error_summary,
    fact, facts, form, link, radio_group, remote, status_line, tabbed_page, text_field,
};
use crate::{
    copy, money,
    node::{Node, el},
    route::Route,
    state::{AllocateEdit, Field, Form, FundingScreen, Intent, PaceEdit},
    wire::{CampaignFunding, FundingView, FundsState, PacePreset, SessionFunding},
};

pub(in crate::view) fn funding(screen: &FundingScreen, lang: crate::copy::Lang) -> Node {
    tabbed_page(
        credit_tabs(&Route::Funding, lang),
        copy::shell::SPENDING_LIMITS.get(lang),
        Some(copy::credit::FUNDING_LEDE.get(lang)),
    )
    .child(remote(
        &screen.funding,
        copy::credit::LOADING_PACE.get(lang),
        |funding| funding_content(screen, funding, lang),
    ))
    .into()
}

fn funding_content(screen: &FundingScreen, funding: &FundingView, lang: copy::Lang) -> Node {
    let mut content = el("div").class("funding");
    if funding.is_proposed_pricing {
        content = content.child(
            el("p")
                .class("pricing-note")
                .child(
                    el("span")
                        .class("pill pill-proposed")
                        .text(copy::credit::PROPOSED_PILOT_PRICING.get(lang)),
                )
                .text(copy::credit::PROPOSED_PILOT_NOTE.get(lang)),
        );
    }
    content = content.child(preset_list(funding, lang));
    let mut campaigns = section(
        "campaigns-pace-title",
        copy::credit::YOUR_CAMPAIGNS.get(lang),
    );
    if funding.campaigns.is_empty() {
        campaigns = campaigns
            .child(el("p").text(copy::credit::NOT_IN_CAMPAIGN.get(lang)))
            .child(el("p").class("actions").child(link(
                copy::shell::GO_DASHBOARD.get(lang),
                Route::Dashboard,
                "btn btn-outline",
            )));
    } else {
        campaigns = campaigns.child(
            el("div").class("stack").children(
                funding
                    .campaigns
                    .iter()
                    .map(|campaign| campaign_panel(screen, funding, campaign, lang)),
            ),
        );
    }
    content.child(campaigns).into()
}

fn preset_price_words(lang: copy::Lang, offer_ceiling: Option<u32>) -> Option<String> {
    offer_ceiling.map(|ceiling| copy::credit::an_hour_at_most(lang, &money::price(ceiling)))
}

/// The paces side by side: each one's name, its hourly maximum, then what it is for.
fn preset_list(funding: &FundingView, lang: copy::Lang) -> Node {
    let rows = funding.presets.iter().map(|offer| {
        let price = match preset_price_words(lang, offer.ceiling_cents_per_hour) {
            Some(price) => format!("{price}."),
            None => copy::credit::you_choose_between(
                lang,
                &money::price(funding.custom_minimum_cents_per_hour),
                &money::price(funding.custom_maximum_cents_per_hour),
            ),
        };
        el("div")
            .class("pace")
            .child(el("dt").text(copy::credit::preset_name(lang, offer.preset)))
            .child(
                el("dd")
                    .child(el("span").class("pace-price").text(price))
                    .child(
                        el("span")
                            .class("pace-detail")
                            .text(copy::credit::preset_description(lang, offer.preset)),
                    ),
            )
            .into()
    });
    section("paces-title", copy::credit::THE_PACES.get(lang))
        .child(el("dl").class("paces").children(rows))
        .into()
}

fn campaign_panel(
    screen: &FundingScreen,
    funding: &FundingView,
    campaign: &CampaignFunding,
    lang: copy::Lang,
) -> Node {
    let title_id = format!("pace-{}", campaign.campaign_id);
    // The campaign's name on the left; its pace, the change and its table's funding on the right.
    let mut panel = el("div").class("campaign-pace-body").child(facts(vec![
        fact(
            copy::credit::CURRENT_PACE.get(lang),
            copy::credit::preset_name(lang, campaign.preset),
        ),
        fact(
            copy::credit::HOURLY_MAXIMUM.get(lang),
            copy::credit::an_hour_at_most(lang, &money::price(campaign.ceiling_cents_per_hour)),
        ),
    ]));
    if screen.saved_campaign.as_deref() == Some(campaign.campaign_id.as_str()) {
        panel = panel.child(status_line(copy::credit::pace_saved(lang, &campaign.name)));
    }
    let editing = screen
        .edit
        .as_ref()
        .filter(|edit| edit.campaign_id == campaign.campaign_id);
    panel = match (campaign.can_choose_pace, editing) {
        (true, Some(edit)) => panel.child(pace_form(funding, campaign, edit, lang)),
        (true, None) => panel.child(button(
            copy::credit::CHANGE_PACE.get(lang),
            Some(Intent::EditPace {
                campaign_id: campaign.campaign_id.clone(),
            }),
            ButtonKind::Secondary,
            false,
        )),
        (false, _) => panel.child(
            el("p")
                .class("fine")
                .text(copy::credit::ONLY_HOST_CHOOSES_PACE.get(lang)),
        ),
    };
    if let Some(session) = &campaign.session {
        panel = panel.child(session_funding(screen, campaign, session, lang));
    }
    el("section")
        .class("panel campaign-pace")
        .attr("aria-labelledby", title_id.clone())
        .child(el("h3").attr("id", title_id).text(campaign.name.clone()))
        .child(panel)
        .into()
}

fn pace_form(
    funding: &FundingView,
    campaign: &CampaignFunding,
    edit: &PaceEdit,
    lang: copy::Lang,
) -> Node {
    let error = edit.submit.error();
    let choices = funding
        .presets
        .iter()
        .map(|offer| RadioChoice {
            field: Field::PacePreset,
            value: copy::preset_value(offer.preset),
            title: copy::credit::preset_name(lang, offer.preset).to_owned(),
            detail: match preset_price_words(lang, offer.ceiling_cents_per_hour) {
                Some(price) => format!(
                    "{price}. {}",
                    copy::credit::preset_description(lang, offer.preset)
                ),
                None => copy::credit::preset_description(lang, offer.preset).to_owned(),
            },
            is_checked: offer.preset == edit.preset,
        })
        .collect();
    let mut pace = form(
        Form::Pace,
        &copy::credit::change_pace_for(lang, &campaign.name),
    )
    .child(error_summary(error))
    .child(radio_group(
        copy::credit::PACE.get(lang),
        Field::PacePreset,
        choices,
        error,
    ));
    if edit.preset == PacePreset::Custom {
        let hint = copy::credit::hourly_between(
            lang,
            &money::price(funding.custom_minimum_cents_per_hour),
            &money::price(funding.custom_maximum_cents_per_hour),
        );
        pace = pace.child(text_field(
            TextField {
                field: Field::CustomCeiling,
                label: copy::credit::HOURLY_MAXIMUM_IN_DOLLARS.get(lang),
                value: &edit.custom,
                kind: InputKind::Dollars,
                autocomplete: "off",
                hint: Some(&hint),
            },
            error,
        ));
    }
    pace.child(
        el("div")
            .class("actions")
            .child(submit_control(
                ButtonKind::Primary,
                &edit.operation,
                copy::credit::SAVE_PACE.get(lang),
                copy::credit::SAVING_PACE.get(lang),
                edit.submit.is_sending(),
            ))
            .child(button(
                copy::shell::CANCEL.get(lang),
                Some(Intent::CancelEdit),
                ButtonKind::Quiet,
                false,
            )),
    )
    .into()
}

fn funds_row(state: FundsState, lang: copy::Lang) -> Node {
    let (class, words) = match state {
        FundsState::Funded => ("pill pill-ok", copy::credit::FUNDED.get(lang)),
        FundsState::Low => ("pill pill-warn", copy::credit::LOW.get(lang)),
        FundsState::FundingRequired => ("pill pill-bad", copy::credit::FUNDING_REQUIRED.get(lang)),
    };
    el("div")
        .class("fact")
        .child(el("dt").text(copy::credit::FUNDING_LABEL.get(lang)))
        .child(el("dd").child(el("span").class(class).text(words)))
        .into()
}

fn session_funding(
    screen: &FundingScreen,
    campaign: &CampaignFunding,
    session: &SessionFunding,
    lang: copy::Lang,
) -> Node {
    let mut rows = vec![
        funds_row(session.funds, lang),
        fact(
            copy::credit::AVAILABLE_IN_POT.get(lang),
            money::balance(session.pot_available_micro_dollars),
        ),
        fact(
            copy::credit::HELD_FOR_PENDING.get(lang),
            money::balance(session.open_holds_micro_dollars),
        ),
        fact(
            copy::credit::SPENT_SO_FAR.get(lang),
            money::charge(session.spent_micro_dollars),
        ),
        fact(
            copy::credit::YOUR_SHARE_OF_POT.get(lang),
            money::balance(session.own_allocation_micro_dollars),
        ),
        fact(
            copy::credit::LEFT_OF_YOUR_SHARE.get(lang),
            money::balance(session.own_remaining_micro_dollars),
        ),
    ];
    if let Some(minutes) = session.runway_at_ceiling_minutes {
        rows.push(fact(
            copy::credit::LASTS_AT_CEILING.get(lang),
            copy::credit::runway(lang, minutes),
        ));
    }
    if let Some(minutes) = session.runway_at_recent_rate_minutes {
        rows.push(fact(
            copy::credit::LASTS_AT_RECENT_RATE.get(lang),
            copy::credit::runway(lang, minutes),
        ));
    }
    rows.push(fact(
        copy::credit::CONTRIBUTIONS.get(lang),
        if session.contributions_visible {
            copy::credit::CONTRIBUTIONS_VISIBLE.get(lang)
        } else {
            copy::credit::CONTRIBUTIONS_HIDDEN.get(lang)
        },
    ));
    let heading_id = format!("table-funding-{}", session.session_id);
    let allocating = screen
        .allocation
        .as_ref()
        .filter(|edit| edit.session_id == session.session_id);
    let action = match allocating {
        Some(edit) => allocate_form(campaign, edit, lang),
        None => button(
            copy::credit::ADD_CREDIT_TO_THIS_TABLE.get(lang),
            Some(Intent::EditAllocation {
                session_id: session.session_id.clone(),
            }),
            ButtonKind::Primary,
            false,
        ),
    };
    el("div")
        .class("session-funding")
        .child(
            el("h4")
                .attr("id", heading_id)
                .text(copy::credit::THIS_TABLE_FUNDING.get(lang)),
        )
        .child(facts(rows))
        .child(action)
        .into()
}

fn allocate_form(campaign: &CampaignFunding, edit: &AllocateEdit, lang: copy::Lang) -> Node {
    let error = edit.submit.error();
    form(
        Form::Allocate,
        &copy::credit::add_credit_to(lang, &campaign.name),
    )
    .child(error_summary(error))
    .child(text_field(
        TextField {
            field: Field::AllocateAmount,
            label: copy::credit::AMOUNT_TO_ADD.get(lang),
            value: &edit.amount,
            kind: InputKind::Dollars,
            autocomplete: "off",
            hint: Some(copy::credit::COMES_FROM_CREDIT.get(lang)),
        },
        error,
    ))
    .child(checkbox(
        Field::AllocateConsent,
        copy::credit::AGREE_HOST_SPENDING.get(lang),
        edit.consents_to_host_spending,
        error,
    ))
    .child(
        el("div")
            .class("actions")
            .child(submit_control(
                ButtonKind::Primary,
                &edit.operation,
                copy::credit::ADD_TO_THE_TABLE.get(lang),
                copy::credit::ADDING_TO_THE_TABLE.get(lang),
                edit.submit.is_sending(),
            ))
            .child(button(
                copy::shell::CANCEL.get(lang),
                Some(Intent::CancelEdit),
                ButtonKind::Quiet,
                false,
            )),
    )
    .into()
}
