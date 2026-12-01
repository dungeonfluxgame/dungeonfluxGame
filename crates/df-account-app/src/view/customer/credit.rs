//! The customer add-credit and payment-return screens.

use super::submit_control;
use crate::view::{
    ButtonKind, InputKind, TextField, button, credit_tabs, error_summary, failed, form, link,
    remote, tabbed_page, text_field,
};
use crate::{
    copy, money,
    node::{Element, Node, el},
    route::Route,
    state::{AmountChoice, CreditForm, CreditReturn, Field, Form, Intent, Remote},
    wire::{CheckoutStatus, CheckoutView, CreditOffers},
};

pub(in crate::view) fn add_credit(screen: &CreditForm, lang: crate::copy::Lang) -> Node {
    tabbed_page(
        credit_tabs(&Route::AddCredit, lang),
        copy::shell::ADD_CREDIT.get(lang),
        Some(copy::credit::ADD_CREDIT_LEDE.get(lang)),
    )
    .child(remote(
        &screen.offers,
        copy::credit::LOADING_AMOUNTS.get(lang),
        |offers| credit_form(screen, offers, lang),
    ))
    .into()
}

/// The cents the person has chosen, when the choice is a usable amount.
fn chosen_cents(screen: &CreditForm, offers: &CreditOffers) -> Option<u32> {
    match screen.choice? {
        AmountChoice::Preset(cents) => Some(cents),
        AmountChoice::Custom => money::parse_dollars(&screen.custom).ok().filter(|cents| {
            (offers.custom_minimum_cents..=offers.custom_maximum_cents).contains(cents)
        }),
    }
}

fn credit_form(screen: &CreditForm, offers: &CreditOffers, lang: copy::Lang) -> Node {
    let chosen = chosen_cents(screen, offers);
    let range = copy::credit::between(
        lang,
        &money::price(offers.custom_minimum_cents),
        &money::price(offers.custom_maximum_cents),
    );
    let is_custom = screen.choice == Some(AmountChoice::Custom);
    let mut body = el("div").class("credit-form");
    if offers.is_test_mode {
        body = body.child(
            el("p").child(
                el("span")
                    .class("pill pill-warn")
                    .text(copy::credit::TEST_MODE.get(lang)),
            ),
        );
    }
    if let Some(cents) = screen.locked_cents {
        return locked_form(screen, cents, body, lang);
    }
    let mut amounts = el("fieldset")
        .class("amounts")
        .child(el("legend").text(copy::credit::CHOOSE_AMOUNT.get(lang)));
    for cents in &offers.preset_amounts_cents {
        amounts = amounts.child(amount_button(
            *cents,
            screen.choice == Some(AmountChoice::Preset(*cents)),
            lang,
        ));
    }
    let methods = payment_methods(screen, offers, lang);
    let mut custom = el("div")
        .class(if is_custom {
            "custom-amount is-chosen"
        } else {
            "custom-amount"
        })
        .child(text_field(
            TextField {
                field: Field::CustomAmount,
                label: copy::credit::OTHER_AMOUNT.get(lang),
                value: &screen.custom,
                kind: InputKind::Dollars,
                autocomplete: "off",
                hint: Some(&range),
            },
            screen.submit.error(),
        ));
    if is_custom {
        custom = custom.child(
            el("p")
                .class("amount-state")
                .text(copy::credit::SELECTED.get(lang)),
        );
    }
    let receive = match (chosen, screen.choice) {
        (Some(cents), _) => copy::credit::you_receive(lang, &money::cents(u64::from(cents))),
        (None, Some(AmountChoice::Custom)) => copy::credit::enter_between(
            lang,
            &money::price(offers.custom_minimum_cents),
            &money::price(offers.custom_maximum_cents),
        ),
        (None, _) => copy::credit::CHOOSE_TO_SEE.get(lang).to_owned(),
    };
    // The choice on the left; on the right, lit, what it buys and the one button that pays for it.
    body.child(
        form(Form::Credit, copy::shell::ADD_CREDIT.get(lang))
            .child(
                el("div")
                    .class("credit-choose")
                    .child(error_summary(screen.submit.error()))
                    .child(reference_warning(screen))
                    .child(amounts)
                    .child(custom)
                    .child(methods),
            )
            .child(
                el("div")
                    .class("credit-total panel-lit")
                    .child(
                        el("p")
                            .class("receive")
                            .attr("role", "status")
                            .attr("aria-live", "polite")
                            .text(receive),
                    )
                    // TODO(B): the exact tax and total come with the processor port; until then the
                    // checkout page shows them.
                    .child(
                        el("p")
                            .class("fine")
                            .text(copy::credit::TAX_AT_CHECKOUT.get(lang)),
                    )
                    .child(
                        el("p")
                            .class("fine")
                            .text(copy::credit::CREDIT_TERMS.get(lang)),
                    )
                    .child(submit_control(
                        ButtonKind::Primary,
                        &screen.operation,
                        copy::credit::CONTINUE_TO_PAYMENT.get(lang),
                        copy::credit::OPENING_PAYMENT_PAGE.get(lang),
                        screen.submit.is_sending(),
                    )),
            ),
    )
    .into()
}

/// The payment already started for this operation: the server bound it to this amount, so it is
/// shown, not offered for editing, and sending again replays that same payment.
fn locked_form(screen: &CreditForm, cents: u32, body: Element, lang: copy::Lang) -> Node {
    body.child(
        form(Form::Credit, copy::shell::ADD_CREDIT.get(lang))
            .child(error_summary(screen.submit.error()))
            .child(reference_warning(screen))
            .child(
                el("p")
                    .class("receive")
                    .attr("role", "status")
                    .attr("aria-live", "polite")
                    .text(copy::credit::payment_started(
                        lang,
                        &money::price(cents),
                        &money::cents(u64::from(cents)),
                    )),
            )
            .child(submit_control(
                ButtonKind::Primary,
                &screen.operation,
                copy::credit::CONTINUE_TO_PAYMENT.get(lang),
                copy::credit::OPENING_PAYMENT_PAGE.get(lang),
                screen.submit.is_sending(),
            ))
            .child(
                el("p").class("actions").child(
                    el("button")
                        .class("btn btn-outline")
                        .attr("type", "button")
                        .on_click(Intent::StartOver)
                        .text(copy::credit::CHOOSE_DIFFERENT_AMOUNT.get(lang)),
                ),
            ),
    )
    .into()
}

/// Said when the browser would not keep the payment reference, so a reload cannot resume it.
fn reference_warning(screen: &CreditForm) -> Node {
    if !screen.reference_not_kept {
        return el("div").class("error-slot").into();
    }
    let problem = copy::CHECKOUT_REFERENCE_NOT_KEPT;
    el("div")
        .class("error-summary")
        .attr("lang", "en")
        .attr("role", "alert")
        .child(el("p").class("payment-what").text(problem.what))
        .child(el("p").text(problem.fix))
        .into()
}

/// How to pay: one button per configured processor when there is more than one to choose from, a
/// plain sentence for one, and an honest "unavailable" for none.
fn payment_methods(screen: &CreditForm, offers: &CreditOffers, lang: copy::Lang) -> Node {
    match offers.methods.as_slice() {
        [] => el("p")
            .class("fine")
            .attr("role", "alert")
            .text(copy::credit::PAYMENT_UNAVAILABLE.get(lang))
            .into(),
        [only] => el("p")
            .class("fine")
            .text(copy::credit::will_pay_with(lang, &only.label))
            .into(),
        methods => {
            let mut group = el("fieldset")
                .class("payment-methods")
                .child(el("legend").text(copy::credit::PAY_WITH.get(lang)));
            for method in methods {
                let is_selected = screen.method.as_deref() == Some(method.id.as_str());
                let mut control = el("button")
                    .class(if is_selected {
                        "btn btn-outline method is-selected"
                    } else {
                        "btn btn-outline method"
                    })
                    .attr("type", "button")
                    .attr("aria-pressed", if is_selected { "true" } else { "false" })
                    .on_click(Intent::ChooseMethod(method.id.clone()))
                    .text(method.label.clone());
                if is_selected {
                    control = control.child(
                        el("span")
                            .class("amount-state")
                            .text(copy::credit::SELECTED.get(lang)),
                    );
                }
                group = group.child(control);
            }
            group.into()
        }
    }
}

fn amount_button(cents: u32, is_selected: bool, lang: copy::Lang) -> Node {
    let mut control = el("button")
        .class(if is_selected {
            "btn btn-outline amount is-selected"
        } else {
            "btn btn-outline amount"
        })
        .attr("type", "button")
        .attr("aria-pressed", if is_selected { "true" } else { "false" })
        .on_click(Intent::ChooseAmount(cents))
        .text(money::price(cents));
    if is_selected {
        control = control.child(
            el("span")
                .class("amount-state")
                .text(copy::credit::SELECTED.get(lang)),
        );
    }
    control.into()
}

// ------------------------------------------------------------------------------ payment return

pub(in crate::view) fn credit_return(screen: &CreditReturn, lang: crate::copy::Lang) -> Node {
    let body = if screen.checkout_id.is_none() {
        missing_payment(lang)
    } else {
        match &screen.status {
            Remote::Failed(error) => failed(*error),
            Remote::Loading => payment_live(
                el("p")
                    .class("loading")
                    .text(copy::credit::CHECKING_PAYMENT.get(lang)),
            ),
            Remote::Ready(view) => {
                payment_live(payment_result(view, screen.has_stopped_waiting(), lang))
            }
        }
    };
    // The payment return stays inside Credit: its tabs lead straight on to Activity.
    tabbed_page(
        credit_tabs(&Route::AddCredit, lang),
        copy::shell::PAYMENT_STATUS.get(lang),
        None,
    )
    .child(body)
    .into()
}

/// The persistent polite live region: a change of payment state is announced, not shouted.
fn payment_live(content: Element) -> Node {
    el("div")
        .class("payment-status")
        .attr("role", "status")
        .attr("aria-live", "polite")
        .child(content)
        .into()
}

fn missing_payment(lang: copy::Lang) -> Node {
    el("div")
        .class("payment-status")
        .child(el("p").text(copy::credit::NO_PAYMENT_TO_SHOW.get(lang)))
        .child(
            el("p")
                .class("actions")
                .child(link(
                    copy::shell::ADD_CREDIT.get(lang),
                    Route::AddCredit,
                    "btn btn-gilt",
                ))
                .child(link(
                    copy::shell::GO_DASHBOARD.get(lang),
                    Route::Dashboard,
                    "btn btn-outline",
                )),
        )
        .into()
}

fn payment_result(view: &CheckoutView, has_stopped_waiting: bool, lang: copy::Lang) -> Element {
    let sentences = copy::credit::checkout_status(lang, view.status);
    let (pill_class, pill_words) = match view.status {
        CheckoutStatus::Pending => ("pill pill-wait", copy::credit::PILL_WAITING.get(lang)),
        CheckoutStatus::Paid => ("pill pill-ok", copy::credit::PILL_PAID.get(lang)),
        CheckoutStatus::OnHold => ("pill pill-warn", copy::credit::PILL_ON_HOLD.get(lang)),
        CheckoutStatus::Failed if view.taken_back_cents >= view.amount_cents => {
            ("pill pill-bad", copy::credit::PILL_TAKEN_BACK.get(lang))
        }
        CheckoutStatus::Failed => ("pill pill-bad", copy::credit::PILL_NOT_PAID.get(lang)),
        CheckoutStatus::Cancelled => ("pill pill-warn", copy::credit::PILL_CANCELLED.get(lang)),
        CheckoutStatus::Expired => ("pill pill-warn", copy::credit::PILL_TIMED_OUT.get(lang)),
    };
    let mut result = el("div")
        .class("payment-result")
        .child(el("p").child(el("span").class(pill_class).text(pill_words)))
        .child(el("p").class("payment-what").text(sentences.what));
    if !sentences.fix.is_empty() {
        result = result.child(el("p").text(sentences.fix));
    }
    if view.taken_back_cents > 0 && view.status == CheckoutStatus::Paid {
        result = result.child(el("p").text(copy::credit::checkout_partly_taken_back(
            lang,
            &money::cents(u64::from(view.taken_back_cents)),
            &money::cents(u64::from(
                view.amount_cents.saturating_sub(view.taken_back_cents),
            )),
        )));
    }
    // A payment that was reversed in full has no credit to show.
    if view.status != CheckoutStatus::Failed || view.taken_back_cents < view.amount_cents {
        result = result.child(el("p").class("fine").text(copy::credit::credit_amount(
            lang,
            &money::cents(u64::from(view.amount_cents)),
        )));
    }
    let mut actions = el("p").class("actions");
    match view.status {
        CheckoutStatus::Pending => {
            if has_stopped_waiting {
                result = result.child(el("p").text(copy::credit::TAKING_LONGER.get(lang)));
                actions = actions.child(button(
                    copy::shell::CHECK_AGAIN.get(lang),
                    Some(Intent::Retry),
                    ButtonKind::Primary,
                    false,
                ));
            }
            actions = actions.child(link(
                copy::shell::GO_DASHBOARD.get(lang),
                Route::Dashboard,
                "btn btn-outline",
            ));
        }
        CheckoutStatus::Paid | CheckoutStatus::OnHold => {
            actions = actions
                .child(link(
                    copy::shell::GO_DASHBOARD.get(lang),
                    Route::Dashboard,
                    "btn btn-gilt",
                ))
                .child(link(
                    copy::credit::ADD_MORE_CREDIT.get(lang),
                    Route::AddCredit,
                    "btn btn-outline",
                ));
        }
        CheckoutStatus::Failed | CheckoutStatus::Cancelled | CheckoutStatus::Expired => {
            actions = actions
                .child(link(
                    copy::shell::TRY_AGAIN.get(lang),
                    Route::AddCredit,
                    "btn btn-gilt",
                ))
                .child(link(
                    copy::shell::GO_DASHBOARD.get(lang),
                    Route::Dashboard,
                    "btn btn-outline",
                ));
        }
    }
    result.child(actions)
}

#[cfg(test)]
mod i18n_tests {
    use super::*;
    use crate::{
        copy::Lang,
        state::Submit,
        wire::{CreditOffers, PaymentMethod},
    };

    #[test]
    fn add_credit_in_spanish_shows_spanish_heading_and_button() {
        let screen = CreditForm {
            locked_cents: None,
            reference_not_kept: false,
            offers: Remote::Ready(CreditOffers {
                is_test_mode: false,
                methods: vec![PaymentMethod {
                    id: "stripe".to_owned(),
                    label: "Card".to_owned(),
                }],
                preset_amounts_cents: vec![1000, 2000, 5000],
                custom_minimum_cents: 500,
                custom_maximum_cents: 50_000,
            }),
            choice: None,
            custom: String::new(),
            operation: Remote::Ready("op-credit".to_owned()),
            submit: Submit::Idle,
            method: Some("stripe".to_owned()),
        };
        let text = add_credit(&screen, Lang::Es).text_content();
        assert!(text.contains("Añadir crédito"));
        assert!(text.contains("Continuar al pago"));
        assert!(!text.contains("Continue to payment"));
        assert!(!text.contains("Choose an amount"));
    }
}
