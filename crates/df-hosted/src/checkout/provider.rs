//! One bounded Stripe session request, with no automatic redirect, retry or proxy.

use std::time::Duration;

use serde::Deserialize;

use super::settings::Settings;

pub(super) struct Provider {
    client: reqwest::Client,
    endpoint: reqwest::Url,
    pub(super) settings: Settings,
    origin: String,
}

#[derive(Debug)]
pub(super) enum Error {
    Configuration,
    Transport(reqwest::Error),
    Rejected,
    Response,
    Database(tokio_postgres::Error),
    Finance(df_portal::app_api::ports::PortError),
    Mismatch,
    InProgress,
    AtCapacity,
    /// The processor answered 429 or 5xx: its state is unknown, so the call is retried.
    Unavailable,
    /// The processor has not finished the payment yet (pending capture, order not approved).
    NotReady,
    /// The checkout was never issued to the customer and its window to be issued has passed: it is
    /// closed, and nothing can have been paid.
    Ended,
    /// The effective published price version is a proposed pilot: no new purchase is admitted.
    PricesNotApproved,
    /// The checkout would push the account over the closed-loop credit balance ceiling.
    BalanceCapExceeded,
}

impl Error {
    /// The failure of a processor reply that was not a success, by its typed status. A refusal of
    /// our own credentials (401, 403) or a timeout (408) is as unavailable as a 5xx: the cause is
    /// on our side or the processor's, not in what the caller sent, so the call is retried.
    pub(super) fn from_status(status: reqwest::StatusCode) -> Self {
        if matches!(
            status,
            reqwest::StatusCode::TOO_MANY_REQUESTS
                | reqwest::StatusCode::UNAUTHORIZED
                | reqwest::StatusCode::FORBIDDEN
                | reqwest::StatusCode::REQUEST_TIMEOUT
        ) || status.is_server_error()
        {
            Self::Unavailable
        } else {
            Self::Rejected
        }
    }

    pub(super) fn audit(&self) {
        self.audit_processor(super::Processor::STRIPE);
    }

    pub(super) fn audit_for(&self, processor: &str) {
        self.audit_processor(super::Processor::named(processor));
    }

    pub(super) fn audit_processor(&self, processor: super::Processor) {
        let class = match self {
            Self::Configuration => "configuration",
            Self::Transport(cause) => {
                if cause.is_timeout() {
                    "timeout"
                } else {
                    "transport"
                }
            }
            Self::Rejected => "processor_refused",
            Self::Response => "processor_response",
            Self::Database(cause) => cause.code().map_or("database", |code| code.code()),
            Self::Finance(cause) => match cause {
                df_portal::app_api::ports::PortError::Forbidden => "account_refused",
                _ => "finance",
            },
            Self::Mismatch => "receipt_mismatch",
            Self::InProgress => "creation_in_progress",
            Self::AtCapacity => "creation_limit",
            Self::Unavailable => "processor_unavailable",
            Self::NotReady => "processor_not_ready",
            Self::Ended => "creation_window_ended",
            Self::PricesNotApproved => "prices_not_approved",
            Self::BalanceCapExceeded => "balance_cap_exceeded",
        };
        let event = match processor {
            super::Processor::PAYPAL => "hosted.paypal_failed",
            _ => "hosted.stripe_failed",
        };
        df_observe::record_audit_line(
            event,
            format!("SPEND {}_failed error={class}", processor.name()),
        );
    }
}

#[derive(Deserialize)]
pub(super) struct Session {
    pub(super) id: String,
    pub(super) url: String,
    pub(super) livemode: bool,
}

impl Provider {
    pub(super) fn new(settings: Settings, origin: &str) -> Result<Self, Error> {
        #[cfg(test)]
        if let Some(endpoint) = settings.endpoint.clone() {
            return Ok(Self::loopback(settings, origin, &endpoint));
        }
        let endpoint = reqwest::Url::parse("https://api.stripe.com/v1/checkout/sessions")
            .map_err(|_| Error::Configuration)?;
        Self::at_endpoint(settings, origin, endpoint)
    }

    fn at_endpoint(
        settings: Settings,
        origin: &str,
        endpoint: reqwest::Url,
    ) -> Result<Self, Error> {
        let origin_url = reqwest::Url::parse(origin).map_err(|_| Error::Configuration)?;
        if origin_url.host_str().is_none()
            || origin_url.query().is_some()
            || origin_url.fragment().is_some()
            || origin_url.path() != "/"
            || !origin_url.username().is_empty()
            || origin_url.password().is_some()
            || !matches!(origin_url.scheme(), "https" | "http")
        {
            return Err(Error::Configuration);
        }
        let client =
            crate::mail::hardened_https_client(Duration::from_secs(5), Duration::from_secs(9))
                .map_err(Error::Transport)?;
        Ok(Self {
            client,
            endpoint,
            settings,
            origin: origin.trim_end_matches('/').to_owned(),
        })
    }

    #[cfg(test)]
    pub(super) fn loopback(settings: Settings, origin: &str, endpoint: &str) -> Self {
        let endpoint = reqwest::Url::parse(endpoint).unwrap();
        assert_eq!(endpoint.scheme(), "http");
        assert!(
            endpoint
                .host_str()
                .unwrap()
                .parse::<std::net::IpAddr>()
                .unwrap()
                .is_loopback()
        );
        Self::at_endpoint(settings, origin, endpoint).unwrap()
    }

    pub(super) async fn create(&self, operation: &str, cents: u32) -> Result<Session, Error> {
        let amount = cents.to_string();
        let success = format!("{}/app/funds?checkout={operation}", self.origin);
        let cancel = format!("{}/app/credit", self.origin);
        let fields = [
            ("mode", "payment"),
            ("payment_method_types[0]", "card"),
            ("line_items[0][price_data][currency]", "usd"),
            ("line_items[0][price_data][unit_amount]", amount.as_str()),
            (
                "line_items[0][price_data][product_data][name]",
                "DungeonFlux credit",
            ),
            ("line_items[0][quantity]", "1"),
            ("metadata[operation_id]", operation),
            ("success_url", success.as_str()),
            ("cancel_url", cancel.as_str()),
        ];
        let mut response = self
            .client
            .post(self.endpoint.clone())
            .basic_auth(&self.settings.secret_key, None::<&str>)
            .header("Idempotency-Key", operation)
            .form(&fields)
            .send()
            .await
            .map_err(Error::Transport)?;
        let session: Session = read_json(&mut response).await?;
        let url = reqwest::Url::parse(&session.url).map_err(|_| Error::Response)?;
        if url.scheme() != "https"
            || url.host_str() != Some("checkout.stripe.com")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || session.id.is_empty()
            || session.id.len() > 255
            || session.livemode == self.settings.is_test_mode
        {
            return Err(Error::Response);
        }
        Ok(session)
    }

    /// What Stripe now says became of a payment: its charge's refunded total and its disputes.
    pub(super) async fn intent_state(&self, intent: &str) -> Result<IntentState, Error> {
        if !is_intent_id(intent) {
            return Err(Error::Mismatch);
        }
        #[derive(Deserialize)]
        struct Charge {
            id: String,
            amount_refunded: u64,
        }
        #[derive(Deserialize)]
        struct Intent {
            latest_charge: Option<Charge>,
        }
        #[derive(Deserialize)]
        struct Page {
            data: Vec<DisputeSeen>,
        }
        let mut url = self
            .endpoint
            .join(&format!("/v1/payment_intents/{intent}"))
            .map_err(|_| Error::Configuration)?;
        url.query_pairs_mut()
            .append_pair("expand[]", "latest_charge");
        let mut response = self
            .client
            .get(url)
            .basic_auth(&self.settings.secret_key, None::<&str>)
            .send()
            .await
            .map_err(Error::Transport)?;
        let found: Intent = read_json(&mut response).await?;
        let mut url = self
            .endpoint
            .join("/v1/disputes")
            .map_err(|_| Error::Configuration)?;
        url.query_pairs_mut()
            .append_pair("payment_intent", intent)
            .append_pair("limit", "100");
        let mut response = self
            .client
            .get(url)
            .basic_auth(&self.settings.secret_key, None::<&str>)
            .send()
            .await
            .map_err(Error::Transport)?;
        let page: Page = read_json(&mut response).await?;
        Ok(IntentState {
            // A charge with nothing refunded is still reported (as zero), so a refund that failed
            // or was canceled lowers what was recorded.
            refunded: found
                .latest_charge
                .map(|charge| (charge.id, charge.amount_refunded)),
            disputes: page.data,
        })
    }

    /// The payment intent of one charge: how a dispute that carries no intent is tied to a
    /// receipt. `None` when the charge has none (it was not made through a checkout here).
    pub(super) async fn intent_for_charge(&self, charge: &str) -> Result<Option<String>, Error> {
        if !charge.starts_with("ch_")
            || charge.len() > 255
            || !charge
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(Error::Mismatch);
        }
        let url = self
            .endpoint
            .join(&format!("/v1/charges/{charge}"))
            .map_err(|_| Error::Configuration)?;
        let mut response = self
            .client
            .get(url)
            .basic_auth(&self.settings.secret_key, None::<&str>)
            .send()
            .await
            .map_err(Error::Transport)?;
        #[derive(Deserialize)]
        struct Charge {
            payment_intent: Option<String>,
        }
        let charge: Charge = read_json(&mut response).await?;
        Ok(charge.payment_intent)
    }

    /// One checkout session as Stripe reports it now: the authority for whether it was paid or
    /// expired when no notification said so.
    pub(super) async fn retrieve(&self, session: &str) -> Result<RetrievedSession, Error> {
        if !is_session_id(session) {
            return Err(Error::Mismatch);
        }
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| Error::Configuration)?
            .push(session);
        let mut response = self
            .client
            .get(url)
            .basic_auth(&self.settings.secret_key, None::<&str>)
            .send()
            .await
            .map_err(Error::Transport)?;
        read_json(&mut response).await
    }

    /// The checkout session that created `intent`, when it is one of this deployment's: Stripe is
    /// the authority for which checkout a refund or dispute belongs to.
    pub(super) async fn session_for_intent(
        &self,
        intent: &str,
    ) -> Result<Option<IntentSession>, Error> {
        if !is_intent_id(intent) {
            return Err(Error::Mismatch);
        }
        let mut url = self.endpoint.clone();
        url.query_pairs_mut()
            .append_pair("payment_intent", intent)
            .append_pair("limit", "2");
        let mut response = self
            .client
            .get(url)
            .basic_auth(&self.settings.secret_key, None::<&str>)
            .send()
            .await
            .map_err(Error::Transport)?;
        #[derive(Deserialize)]
        struct Page {
            data: Vec<Found>,
        }
        #[derive(Deserialize)]
        struct Found {
            id: String,
            livemode: bool,
            #[serde(default)]
            metadata: Option<Metadata>,
        }
        #[derive(Deserialize)]
        struct Metadata {
            operation_id: Option<String>,
        }
        let page: Page = read_json(&mut response).await?;
        let mut mine = page
            .data
            .into_iter()
            .filter(|found| found.livemode != self.settings.is_test_mode)
            .filter_map(|found| {
                let operation = found.metadata?.operation_id?;
                Some(IntentSession {
                    id: found.id,
                    operation_id: operation,
                })
            });
        let found = mine.next();
        if mine.next().is_some() {
            return Err(Error::Mismatch);
        }
        Ok(found)
    }
}

/// A checkout session as Stripe reports it now: the paid-session fields plus where it stands.
#[derive(Deserialize)]
pub(super) struct RetrievedSession {
    #[serde(flatten)]
    pub(super) session: super::webhook::PaidSession,
    /// `open`, `complete` or `expired`.
    pub(super) status: String,
    /// `paid`, `unpaid` or `no_payment_required`.
    pub(super) payment_status: String,
}

/// What Stripe reports about one payment: the charge and its refunded total (when anything was
/// refunded) and its disputes.
pub(super) struct IntentState {
    pub(super) refunded: Option<(String, u64)>,
    pub(super) disputes: Vec<DisputeSeen>,
}

/// One dispute as Stripe lists it.
#[derive(Deserialize)]
pub(super) struct DisputeSeen {
    pub(super) id: String,
    pub(super) amount: u64,
    pub(super) status: String,
}

/// The checkout session behind a payment intent.
pub(super) struct IntentSession {
    pub(super) id: String,
    pub(super) operation_id: String,
}

/// Stripe checkout session ids are `cs_` and letters, digits and underscores.
pub(super) fn is_session_id(value: &str) -> bool {
    value.starts_with("cs_")
        && value.len() <= 255
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Stripe payment intent ids are `pi_` and letters, digits and underscores.
pub(super) fn is_intent_id(value: &str) -> bool {
    value.starts_with("pi_")
        && value.len() <= 255
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Reads one bounded JSON reply; a status that is not a success is typed by [`Error::from_status`].
async fn read_json<T: serde::de::DeserializeOwned>(
    response: &mut reqwest::Response,
) -> Result<T, Error> {
    if !response.status().is_success() {
        return Err(Error::from_status(response.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(Error::Transport)? {
        if bytes.len() + chunk.len() > 65_536 {
            return Err(Error::Response);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Response)
}

impl super::processor::SessionGateway for Provider {
    fn is_test_mode(&self) -> bool {
        self.settings.is_test_mode
    }

    fn verifies(&self, header: &str, body: &[u8], now_s: u64) -> bool {
        super::webhook::verify(&self.settings.webhook_secret, header, body, now_s)
    }

    fn retrieve<'a>(
        &'a self,
        session: &'a str,
    ) -> super::processor::Boxed<'a, Result<RetrievedSession, Error>> {
        Box::pin(Provider::retrieve(self, session))
    }

    fn intent_for_charge<'a>(
        &'a self,
        charge: &'a str,
    ) -> super::processor::Boxed<'a, Result<Option<String>, Error>> {
        Box::pin(Provider::intent_for_charge(self, charge))
    }

    fn intent_state<'a>(
        &'a self,
        intent: &'a str,
    ) -> super::processor::Boxed<'a, Result<IntentState, Error>> {
        Box::pin(Provider::intent_state(self, intent))
    }

    fn create<'a>(
        &'a self,
        operation: &'a str,
        cents: u32,
    ) -> super::processor::Boxed<'a, Result<Session, Error>> {
        Box::pin(Provider::create(self, operation, cents))
    }

    fn session_for_intent<'a>(
        &'a self,
        intent: &'a str,
    ) -> super::processor::Boxed<'a, Result<Option<IntentSession>, Error>> {
        Box::pin(Provider::session_for_intent(self, intent))
    }
}
