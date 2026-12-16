//! Add credit and the hosted checkout return screen (plan 9.8).

use super::super::{
    Effect, Field, FocusTarget, Intent, Model, OperationSlot, PendingCheckout, Remote, Screen,
    Submit,
};
use crate::{
    api::{ApiCall, Reply},
    money::parse_dollars,
    wire::{
        ApiError, CheckoutStatus, CheckoutView, CreateCheckoutRequest, CreditOffers, ErrorCode,
        Refusal,
    },
};

/// Waits between payment-status reads after returning from checkout (plan 9.8: backoff).
pub const CHECKOUT_POLL_DELAYS_MS: [u32; 8] =
    [1_000, 2_000, 3_000, 5_000, 8_000, 10_000, 10_000, 10_000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountChoice {
    Preset(u32),
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditForm {
    pub offers: Remote<CreditOffers>,
    pub choice: Option<AmountChoice>,
    pub custom: String,
    pub operation: Remote<String>,
    pub submit: Submit,
    /// The amount of an attempt the server may already have seen (resumed after a reload, or sent
    /// with an outcome not yet known): the server binds the operation to it, so it is shown
    /// locked and a freshly issued operation id must not replace the kept one.
    pub locked_cents: Option<u32>,
    /// The browser would not keep, read or drop the attempt reference.
    pub reference_not_kept: bool,
    /// The way to pay the customer chose, among `offers.methods`. One method on offer is chosen
    /// for them.
    pub method: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditReturn {
    pub checkout_id: Option<String>,
    pub status: Remote<CheckoutView>,
    /// Status reads made so far; past the last delay the screen offers "Check again".
    pub polls: usize,
}

impl CreditReturn {
    pub fn has_stopped_waiting(&self) -> bool {
        self.polls >= CHECKOUT_POLL_DELAYS_MS.len()
    }
}

/// Only our own pages or a processor's hosted checkout for the offers' mode may receive the
/// browser.
fn is_checkout_destination(url: &str, is_test_mode: bool) -> bool {
    crate::patch::is_allowed_destination(url, is_test_mode)
}

impl Model {
    /// Whether the loaded credit offers are in the processors' test mode; false until they load, so
    /// only the live hosts are allowed then.
    pub fn credit_is_test_mode(&self) -> bool {
        matches!(&self.screen, Screen::AddCredit(form)
            if form.offers.ready().is_some_and(|offers| offers.is_test_mode))
    }

    pub(super) fn enter_add_credit(&mut self) -> Vec<Effect> {
        self.screen = Screen::AddCredit(CreditForm {
            offers: Remote::Loading,
            choice: None,
            custom: String::new(),
            operation: Remote::Loading,
            submit: Submit::Idle,
            locked_cents: None,
            reference_not_kept: false,
            method: None,
        });
        vec![
            self.api(ApiCall::CreditOffers),
            self.issue_operation(OperationSlot::Primary),
            Effect::Recall { checkout: None },
        ]
    }

    pub(super) fn enter_credit_return(&mut self, checkout: Option<String>) -> Vec<Effect> {
        let effects = match &checkout {
            Some(checkout_id) => vec![self.api(ApiCall::Checkout {
                checkout_id: checkout_id.clone(),
            })],
            None => Vec::new(),
        };
        self.screen = Screen::CreditReturn(CreditReturn {
            status: if checkout.is_some() {
                Remote::Loading
            } else {
                Remote::Failed(ApiError::of(ErrorCode::NotFound))
            },
            checkout_id: checkout,
            polls: 0,
        });
        effects
    }

    pub(super) fn credit_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match (intent, &mut self.screen) {
            (Intent::ChooseAmount(_) | Intent::ChooseCustomAmount, Screen::AddCredit(form))
                if form.locked_cents.is_some() =>
            {
                Vec::new()
            }
            (Intent::ChooseAmount(cents), Screen::AddCredit(form)) => {
                form.choice = Some(AmountChoice::Preset(cents));
                form.submit = Submit::Idle;
                Vec::new()
            }
            (Intent::ChooseCustomAmount, Screen::AddCredit(form)) => {
                form.choice = Some(AmountChoice::Custom);
                form.submit = Submit::Idle;
                Vec::new()
            }
            (Intent::StartOver, Screen::AddCredit(form)) => {
                form.locked_cents = None;
                form.submit = Submit::Idle;
                form.operation = Remote::Loading;
                // A create still in flight must not answer for the attempt left behind: the
                // generation moves on, so its late reply is dropped, and the requests are aborted.
                self.generation += 1;
                vec![
                    Effect::CancelPending,
                    Effect::Forget { checkout: None },
                    Effect::IssueOperation {
                        generation: self.generation,
                        slot: OperationSlot::Primary,
                    },
                ]
            }
            (Intent::ChooseMethod(method), Screen::AddCredit(form)) => {
                if form
                    .offers
                    .ready()
                    .is_some_and(|offers| offers.methods.iter().any(|offered| offered.id == method))
                {
                    form.method = Some(method);
                    form.submit = Submit::Idle;
                }
                Vec::new()
            }
            (intent, _) => self.campaign_intent(intent),
        }
    }

    pub(super) fn edit_credit(&mut self, field: Field, value: &str) -> bool {
        match (&mut self.screen, field) {
            (Screen::AddCredit(form), Field::CustomAmount) if form.locked_cents.is_some() => true,
            (Screen::AddCredit(form), Field::CustomAmount) => {
                value.clone_into(&mut form.custom);
                form.choice = Some(AmountChoice::Custom);
                true
            }
            _ => false,
        }
    }

    pub(super) fn submit_credit(&mut self) -> Vec<Effect> {
        let generation = self.generation;
        let account_email = self
            .session
            .ready()
            .and_then(|session| session.account.as_ref())
            .map(|account| account.email.clone());
        let Screen::AddCredit(form) = &mut self.screen else {
            return Vec::new();
        };
        let Some(offers) = form.offers.ready() else {
            return Vec::new();
        };
        let Some(operation) = form.operation.ready().cloned() else {
            return Vec::new();
        };
        if form.submit.is_sending() {
            return Vec::new();
        }
        let amount_cents = match form.choice {
            Some(AmountChoice::Preset(cents)) => Some(cents),
            Some(AmountChoice::Custom) => parse_dollars(&form.custom).ok().filter(|cents| {
                (offers.custom_minimum_cents..=offers.custom_maximum_cents).contains(cents)
            }),
            None => None,
        };
        let Some(amount_cents) = amount_cents else {
            form.submit = Submit::Refused(ApiError::refused(Refusal::AmountOutOfRange));
            return Vec::new();
        };
        // With several ways to pay the customer must have chosen one; none is guessed.
        // A resumed attempt is already issued and replays from the server's own record, so
        // it needs no choice (a record kept before the method was stored has none).
        let needs_choice =
            offers.methods.len() > 1 && form.method.is_none() && form.locked_cents.is_none();
        if (offers.methods.is_empty() && form.locked_cents.is_none()) || needs_choice {
            form.submit = Submit::Refused(ApiError::refused(Refusal::MethodNotChosen));
            return Vec::new();
        }
        form.submit = Submit::Sending;
        form.locked_cents = Some(amount_cents);
        // Kept until the outcome is known, so a reload can resume the same operation.
        let remember = Effect::Remember {
            attempt: PendingCheckout {
                operation: operation.clone(),
                amount_cents,
                method: form.method.clone(),
                account: account_email,
            },
        };
        let call = ApiCall::CreateCheckout(CreateCheckoutRequest {
            amount_cents,
            operation,
            method: form.method.clone(),
        });
        vec![remember, Effect::Api { generation, call }]
    }

    /// A checkout attempt the browser kept across a reload: reuse its operation id and amount so
    /// the server replays the same checkout instead of starting a second one.
    pub(in crate::state) fn credit_recalled(
        &mut self,
        pending: Option<PendingCheckout>,
    ) -> Vec<Effect> {
        let Some(PendingCheckout {
            operation,
            amount_cents,
            method,
            account,
        }) = pending
        else {
            return Vec::new();
        };
        // Another person signed in on this tab never resumes someone else's attempt.
        let current = self
            .session
            .ready()
            .and_then(|session| session.account.as_ref())
            .map(|account| account.email.as_str());
        if account.as_deref().is_some_and(|kept| Some(kept) != current) {
            return Vec::new();
        }
        if matches!(self.screen, Screen::CreditReturn(_)) {
            // Back from the payment page and still waiting: replay the same operation.
            // The checkout was issued: the server replays it from its own record, whatever method
            // is named here.
            return vec![self.api(ApiCall::CreateCheckout(CreateCheckoutRequest {
                amount_cents,
                operation,
                method: None,
            }))];
        }
        let Screen::AddCredit(form) = &mut self.screen else {
            return Vec::new();
        };
        form.operation = Remote::Ready(operation);
        // The way to pay comes back with the attempt, so a reload keeps the choice the amount was
        // locked with.
        if method.is_some() {
            form.method = method;
        }
        form.choice = Some(AmountChoice::Custom);
        form.custom = format!("{}.{:02}", amount_cents / 100, amount_cents % 100);
        form.locked_cents = Some(amount_cents);
        Vec::new()
    }

    /// The browser would not start the navigation to the payment page: the attempt is kept, the
    /// form stops sending and says so, and the same submit replays the same checkout.
    pub(in crate::state) fn credit_leave_refused(&mut self) -> Vec<Effect> {
        if let Screen::AddCredit(form) = &mut self.screen {
            form.submit = Submit::Refused(ApiError::of(ErrorCode::Unavailable));
            return vec![Effect::Focus(FocusTarget::ErrorSummary)];
        }
        Vec::new()
    }

    /// The browser would not keep, read or drop the checkout reference: say so on the add-credit
    /// screen.
    pub(in crate::state) fn credit_reference_not_kept(&mut self) {
        if let Screen::AddCredit(form) = &mut self.screen {
            form.reference_not_kept = true;
        }
    }

    pub(super) fn credit_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        match (reply, &mut self.screen) {
            (Reply::CreditOffers(result), Screen::AddCredit(form)) => {
                form.offers = Remote::from_result(result);
                if let Some(offers) = form.offers.ready() {
                    // Drop a previously selected method that is no longer offered (unless a
                    // saved checkout is locked for replay).
                    if form.locked_cents.is_none()
                        && form.method.as_deref().is_some_and(|selected| {
                            !offers.methods.iter().any(|offered| offered.id == selected)
                        })
                    {
                        form.method = None;
                    }
                    // Offered one way to pay, there is nothing to choose.
                    if let [only] = offers.methods.as_slice() {
                        form.method = Some(only.id.clone());
                    }
                }
                Vec::new()
            }
            (Reply::CheckoutCreated(result), Screen::AddCredit(form)) => match result {
                // An outcome that is not known (or a busy reply while the first request may still
                // be running, or a processor that is unavailable for now) keeps the remembered
                // attempt and its amount; only a definite answer ends it. A good answer binds the
                // attempt to its checkout, which stays kept until the return resolves it.
                Err(error)
                    if matches!(
                        error.code,
                        ErrorCode::UnknownOutcome | ErrorCode::Busy | ErrorCode::Unavailable
                    ) =>
                {
                    form.submit = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
                Ok(created)
                    if is_checkout_destination(
                        &created.redirect_url,
                        form.offers
                            .ready()
                            .is_some_and(|offers| offers.is_test_mode),
                    ) =>
                {
                    vec![
                        Effect::Bind {
                            checkout: created.checkout_id.clone(),
                        },
                        Effect::Leave(created.redirect_url),
                    ]
                }
                Ok(_) => {
                    form.locked_cents = None;
                    form.submit = Submit::Refused(ApiError::of(ErrorCode::Unavailable));
                    vec![
                        Effect::Forget { checkout: None },
                        Effect::Focus(FocusTarget::ErrorSummary),
                    ]
                }
                Err(error) => {
                    // A definite refusal ends this attempt for good (a page that is over, an amount
                    // that does not match): the next one starts from a fresh operation.
                    form.locked_cents = None;
                    form.submit = Submit::Refused(error);
                    form.operation = Remote::Loading;
                    vec![
                        Effect::Forget { checkout: None },
                        Effect::IssueOperation {
                            generation,
                            slot: OperationSlot::Primary,
                        },
                        Effect::Focus(FocusTarget::ErrorSummary),
                    ]
                }
            },
            (Reply::Checkout(result), Screen::CreditReturn(screen)) => {
                let is_pending =
                    matches!(&result, Ok(view) if view.status == CheckoutStatus::Pending);
                screen.status = Remote::from_result(result);
                match CHECKOUT_POLL_DELAYS_MS.get(screen.polls) {
                    Some(delay_ms) if is_pending => {
                        screen.polls += 1;
                        vec![Effect::After {
                            generation,
                            delay_ms: *delay_ms,
                        }]
                    }
                    // Out of waiting: look at the kept attempt once so the same operation is
                    // replayed alongside the status read ("Check again" lands here again).
                    _ if is_pending => {
                        screen.polls = CHECKOUT_POLL_DELAYS_MS.len();
                        vec![Effect::Recall {
                            checkout: screen.checkout_id.clone(),
                        }]
                    }
                    // A definite status ends the kept attempt; a failed read keeps it. A cancelled
                    // payment keeps it too: the order may still be payable, and the same checkout
                    // is what continuing resumes.
                    _ if screen
                        .status
                        .ready()
                        .is_some_and(|view| view.status != CheckoutStatus::Cancelled) =>
                    {
                        vec![Effect::Forget {
                            checkout: screen.checkout_id.clone(),
                        }]
                    }
                    _ => Vec::new(),
                }
            }
            // The replayed creation on the return screen only confirms the same checkout; a
            // definite refusal ends the kept attempt, an unknown outcome or good answer is a no-op.
            (Reply::CheckoutCreated(Err(error)), Screen::CreditReturn(screen))
                if !matches!(
                    error.code,
                    ErrorCode::UnknownOutcome | ErrorCode::Busy | ErrorCode::Unavailable
                ) =>
            {
                vec![Effect::Forget {
                    checkout: screen.checkout_id.clone(),
                }]
            }
            (Reply::CheckoutCreated(_), Screen::CreditReturn(_)) => Vec::new(),
            (reply, _) => self.campaign_reply(reply),
        }
    }
}
