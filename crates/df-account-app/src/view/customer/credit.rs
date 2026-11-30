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

pub(in crate::view) fn add_credit(screen: &CreditForm) -> Node {
    tabbed_page(
        credit_tabs(&Route::AddCredit),
        "Add credit",
        Some(
            "Credit pays for table time, narration and pictures when you play. You pay on a secure payment page, then come back here.",
        ),
    )
    .child(remote(&screen.offers, "Loading amounts", |offers| {
        credit_form(screen, offers)
    }))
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

fn credit_form(screen: &CreditForm, offers: &CreditOffers) -> Node {
    let chosen = chosen_cents(screen, offers);
    let range = format!(
        "Between {} and {}.",
        money::price(offers.custom_minimum_cents),
        money::price(offers.custom_maximum_cents)
    );
    let is_custom = screen.choice == Some(AmountChoice::Custom);
    let mut body = el("div").class("credit-form");
    if offers.is_test_mode {
        body = body.child(
            el("p").child(
                el("span")
                    .class("pill pill-warn")
                    .text("Test mode: no real card is charged"),
            ),
        );
    }
    if let Some(cents) = screen.locked_cents {
        return locked_form(screen, cents, body);
    }
    let mut amounts = el("fieldset")
        .class("amounts")
        .child(el("legend").text("Choose an amount"));
    for cents in &offers.preset_amounts_cents {
        amounts = amounts.child(amount_button(
            *cents,
            screen.choice == Some(AmountChoice::Preset(*cents)),
        ));
    }
    let methods = payment_methods(screen, offers);
    let mut custom = el("div")
        .class(if is_custom {
            "custom-amount is-chosen"
        } else {
            "custom-amount"
        })
        .child(text_field(
            TextField {
                field: Field::CustomAmount,
                label: "Other amount in dollars",
                value: &screen.custom,
                kind: InputKind::Dollars,
                autocomplete: "off",
                hint: Some(&range),
            },
            screen.submit.error(),
        ));
    if is_custom {
        custom = custom.child(el("p").class("amount-state").text("Selected"));
    }
    let receive = match (chosen, screen.choice) {
        (Some(cents), _) => format!(
            "You receive {} of DungeonFlux service credit",
            money::cents(u64::from(cents))
        ),
        (None, Some(AmountChoice::Custom)) => format!(
            "Enter an amount from {} to {} to see the credit you receive.",
            money::price(offers.custom_minimum_cents),
            money::price(offers.custom_maximum_cents)
        ),
        (None, _) => "Choose an amount to see the credit you receive.".to_owned(),
    };
    // The choice on the left; on the right, lit, what it buys and the one button that pays for it.
    body.child(
        form(Form::Credit, "Add credit")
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
                    .child(el("p").class("fine").text("Tax, if any, is shown at checkout."))
                    .child(el("p").class("fine").text(
                        "Credit is for your own use and cannot be transferred to another person. Eligible unused credit can be refunded to the payment method you used.",
                    ))
                    .child(submit_control(
                        ButtonKind::Primary,
                        &screen.operation,
                        "Continue to payment",
                        "Opening the payment page",
                        screen.submit.is_sending(),
                    )),
            ),
    )
    .into()
}

/// The payment already started for this operation: the server bound it to this amount, so it is
/// shown, not offered for editing, and sending again replays that same payment.
fn locked_form(screen: &CreditForm, cents: u32, body: Element) -> Node {
    body.child(
        form(Form::Credit, "Add credit")
            .child(error_summary(screen.submit.error()))
            .child(reference_warning(screen))
            .child(
                el("p")
                    .class("receive")
                    .attr("role", "status")
                    .attr("aria-live", "polite")
                    .text(format!(
                        "Your payment of {} is already started and its amount cannot change. You receive {} of DungeonFlux service credit.",
                        money::price(cents),
                        money::cents(u64::from(cents))
                    )),
            )
            .child(submit_control(
                        ButtonKind::Primary,
                &screen.operation,
                "Continue to payment",
                "Opening the payment page",
                screen.submit.is_sending(),
            ))
            .child(
                el("p").class("actions").child(
                    el("button")
                        .class("btn btn-outline")
                        .attr("type", "button")
                        .on_click(Intent::StartOver)
                        .text("Choose a different amount"),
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
        .attr("role", "alert")
        .child(el("p").class("payment-what").text(problem.what))
        .child(el("p").text(problem.fix))
        .into()
}

/// How to pay: one button per configured processor when there is more than one to choose from, a
/// plain sentence for one, and an honest "unavailable" for none.
fn payment_methods(screen: &CreditForm, offers: &CreditOffers) -> Node {
    match offers.methods.as_slice() {
        [] => el("p")
            .class("fine")
            .attr("role", "alert")
            .text("Payment is unavailable right now, so credit cannot be added. Try again later.")
            .into(),
        [only] => el("p")
            .class("fine")
            .text(format!("You will pay with {}.", only.label))
            .into(),
        methods => {
            let mut group = el("fieldset")
                .class("payment-methods")
                .child(el("legend").text("Pay with"));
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
                    control = control.child(el("span").class("amount-state").text("Selected"));
                }
                group = group.child(control);
            }
            group.into()
        }
    }
}

fn amount_button(cents: u32, is_selected: bool) -> Node {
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
        control = control.child(el("span").class("amount-state").text("Selected"));
    }
    control.into()
}

// ------------------------------------------------------------------------------ payment return

pub(in crate::view) fn credit_return(screen: &CreditReturn) -> Node {
    let body = if screen.checkout_id.is_none() {
        missing_payment()
    } else {
        match &screen.status {
            Remote::Failed(error) => failed(*error),
            Remote::Loading => {
                payment_live(el("p").class("loading").text("Checking your payment..."))
            }
            Remote::Ready(view) => payment_live(payment_result(view, screen.has_stopped_waiting())),
        }
    };
    // The payment return stays inside Credit: its tabs lead straight on to Activity.
    tabbed_page(credit_tabs(&Route::AddCredit), "Payment status", None)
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

fn missing_payment() -> Node {
    el("div")
        .class("payment-status")
        .child(
            el("p").text(
                "We could not find a payment to show. No payment was started from this link.",
            ),
        )
        .child(
            el("p")
                .class("actions")
                .child(link("Add credit", Route::AddCredit, "btn btn-gilt"))
                .child(link(
                    "Go to your dashboard",
                    Route::Dashboard,
                    "btn btn-outline",
                )),
        )
        .into()
}

fn payment_result(view: &CheckoutView, has_stopped_waiting: bool) -> Element {
    let sentences = copy::checkout_status(view.status);
    let (pill_class, pill_words) = match view.status {
        CheckoutStatus::Pending => ("pill pill-wait", "Waiting for confirmation"),
        CheckoutStatus::Paid => ("pill pill-ok", "Paid"),
        CheckoutStatus::OnHold => ("pill pill-warn", "On hold"),
        CheckoutStatus::Failed if view.taken_back_cents >= view.amount_cents => {
            ("pill pill-bad", "Taken back")
        }
        CheckoutStatus::Failed => ("pill pill-bad", "Not paid"),
        CheckoutStatus::Cancelled => ("pill pill-warn", "Cancelled"),
        CheckoutStatus::Expired => ("pill pill-warn", "Timed out"),
    };
    let mut result = el("div")
        .class("payment-result")
        .child(el("p").child(el("span").class(pill_class).text(pill_words)))
        .child(el("p").class("payment-what").text(sentences.what));
    if !sentences.fix.is_empty() {
        result = result.child(el("p").text(sentences.fix));
    }
    if view.taken_back_cents > 0 && view.status == CheckoutStatus::Paid {
        result = result.child(el("p").text(copy::checkout_partly_taken_back(
            view.taken_back_cents,
            view.amount_cents,
        )));
    }
    // A payment that was reversed in full has no credit to show.
    if view.status != CheckoutStatus::Failed || view.taken_back_cents < view.amount_cents {
        result = result.child(el("p").class("fine").text(format!(
            "Credit amount: {}",
            money::cents(u64::from(view.amount_cents))
        )));
    }
    let mut actions = el("p").class("actions");
    match view.status {
        CheckoutStatus::Pending => {
            if has_stopped_waiting {
                result = result.child(el("p").text(
                    "This is taking longer than usual. Nothing is lost: the credit appears once, as soon as the payment is confirmed.",
                ));
                actions = actions.child(button(
                    "Check again",
                    Some(Intent::Retry),
                    ButtonKind::Primary,
                    false,
                ));
            }
            actions = actions.child(link(
                "Go to your dashboard",
                Route::Dashboard,
                "btn btn-outline",
            ));
        }
        CheckoutStatus::Paid | CheckoutStatus::OnHold => {
            actions = actions
                .child(link(
                    "Go to your dashboard",
                    Route::Dashboard,
                    "btn btn-gilt",
                ))
                .child(link("Add more credit", Route::AddCredit, "btn btn-outline"));
        }
        CheckoutStatus::Failed | CheckoutStatus::Cancelled | CheckoutStatus::Expired => {
            actions = actions
                .child(link("Try again", Route::AddCredit, "btn btn-gilt"))
                .child(link(
                    "Go to your dashboard",
                    Route::Dashboard,
                    "btn btn-outline",
                ));
        }
    }
    result.child(actions)
}
