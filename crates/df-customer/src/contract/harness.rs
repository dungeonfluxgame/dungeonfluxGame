//! Test harness, fixture trait, and shared constants for `AccountStore` contract scenarios.

use std::{future::Future, net::IpAddr, sync::Arc, time::Duration};

use df_types::OperationId;

use crate::{
    AccountStore, Authenticated, BuiltInCommonPasswords, Client, CustomerConfig, CustomerService,
    DeviceLabel, HashingParameters, HostConfig, IdentitySource, LoginOutcome, MailPurpose,
    ServiceTasks, SignupForm, SignupOutcome, Tunables, VerifyWithPasswordOutcome,
    clock::FakeClock,
    fakes::{FakeIdentityProvider, RecordingMail},
};

/// A store under test and how to dispose of it.
pub trait Fixture: Sized {
    type Store: AccountStore + Clone;
    fn store(&self) -> Self::Store;
    fn finish(self) -> impl Future<Output = ()>;
}

/// A start time well inside the operation-id lifetime.
pub const START_MS: u64 = 1_800_000_000_000;
pub const PASSWORD: &str = "lantern under the old mill";
pub const NEW_PASSWORD: &str = "the miller keeps a second key";
pub(crate) const MINUTE_MS: u64 = 60_000;
pub(crate) const DAY_MS: u64 = 24 * 60 * MINUTE_MS;

/// The service with fakes around one store.
pub struct Harness<S> {
    pub service: CustomerService<S, RecordingMail>,
    pub mail: RecordingMail,
    pub clock: FakeClock,
    _tasks: ServiceTasks,
}

pub fn client(last_octet: u8) -> Client {
    Client {
        ip: Some(IpAddr::from([192, 0, 2, last_octet])),
        device: DeviceLabel::Desktop,
    }
}

pub(crate) fn signup_form<'a>(email: &'a str, operation: OperationId) -> SignupForm<'a> {
    SignupForm {
        email,
        password: PASSWORD,
        operation,
        adult_attested: true,
        terms_version: "terms-2026-10".to_owned(),
    }
}

impl<S: AccountStore + Clone> Harness<S> {
    pub async fn start(store: S) -> Self {
        let hosts = HostConfig::local("http://127.0.0.1:8099").expect("hosts");
        Self::start_with(store, IdentitySource::local_passwords(), hosts).await
    }

    pub async fn start_with(store: S, identity: IdentitySource, hosts: HostConfig) -> Self {
        Self::start_configured(store, identity, hosts, Duration::ZERO)
            .await
            .expect("service starts")
    }

    /// Like `start_with`, with the configured auth timing floor and the start error visible.
    pub async fn start_configured(
        store: S,
        identity: IdentitySource,
        hosts: HostConfig,
        provider_signup_floor: Duration,
    ) -> Result<Self, crate::StartError> {
        let clock = FakeClock::at(START_MS);
        let mail = RecordingMail::default();
        let mut tunables = Tunables::default();
        tunables.sign_in_failure_floor = Duration::ZERO;
        let (service, tasks) = CustomerService::start(
            CustomerConfig {
                hosts,
                identity,
                tunables,
                hashing: HashingParameters::TEST,
                maximum_concurrent_hashes: 4,
                hash_permit_wait: Duration::from_secs(5),
                provider_signup_floor,
                dev_allow_local_passwords_on_https: false,
            },
            store,
            mail.clone(),
            Arc::new(clock.clone()),
            Arc::new(BuiltInCommonPasswords),
        )
        .await?;
        service.connect_money_hold(Arc::new(crate::fakes::NoMoneyHeld));
        Ok(Self {
            service,
            mail,
            clock,
            _tasks: tasks,
        })
    }

    pub fn operation(&self) -> OperationId {
        self.service.new_operation().expect("operation id")
    }

    pub async fn sign_up(&self, email: &str) -> SignupOutcome {
        self.service
            .signup(signup_form(email, self.operation()), client(1))
            .await
            .expect("signup runs")
    }

    async fn complete_verification(&self, email: &str) -> (Authenticated, String) {
        let token = self
            .mail
            .last_token(email, MailPurpose::VerifyEmail)
            .expect("verification link");
        let VerifyWithPasswordOutcome::Verified(issued) = self
            .service
            .verify_email_and_set_password(&token, PASSWORD, PASSWORD, client(1))
            .await
            .unwrap()
        else {
            panic!("verification issues a session");
        };
        let cookie = issued.token.text();
        let caller = self
            .service
            .authenticate(&cookie)
            .await
            .unwrap()
            .expect("verification session authenticates");
        (caller, cookie)
    }

    /// Signs up and returns the session issued by email verification.
    pub async fn verified_account(&self, email: &str) -> (Authenticated, String) {
        let sent = self.mail.messages().len();
        assert_eq!(self.sign_up(email).await, SignupOutcome::CheckYourEmail);
        self.mail.wait_for(sent + 1).await;
        self.complete_verification(email).await
    }

    pub async fn log_in(&self, email: &str, password: &str) -> (Authenticated, String) {
        let LoginOutcome::SignedIn(issued) = self
            .service
            .login(email, password, client(2))
            .await
            .expect("login runs")
        else {
            panic!("login refused for {email}");
        };
        let text = issued.token.text();
        let caller = self
            .service
            .authenticate(&text)
            .await
            .unwrap()
            .expect("fresh session authenticates");
        (caller, text)
    }

    /// Verifies through the newest emailed link, then logs in.
    pub async fn verify_and_log_in(&self, email: &str) -> (Authenticated, String) {
        self.mail.wait_for(1).await;
        self.complete_verification(email).await
    }

    pub async fn is_signed_in(&self, cookie: &str) -> bool {
        self.service.authenticate(cookie).await.unwrap().is_some()
    }
}

/// A harness whose credentials live at the fake provider; links point at the account app.
pub async fn provider_harness<S: AccountStore + Clone>(
    store: S,
) -> (Harness<S>, FakeIdentityProvider) {
    let provider = FakeIdentityProvider::default();
    let hosts = HostConfig::parse(
        r#"{"schema": "dungeonflux.hosts/1", "origin": "http://127.0.0.1:8099",
            "mail": {"from_name": "DungeonFlux", "from_address": "accounts@mail.example.test",
                     "reply_to": "support@example.test"}}"#,
    )
    .expect("hosts");
    let harness =
        Harness::start_with(store, IdentitySource::provider(provider.clone()), hosts).await;
    (harness, provider)
}
