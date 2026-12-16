//! Faithful in-memory fake `IdentityProvider` for tests.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use crate::{
    provider::{
        Authentication, CallerContext, CreateUser, IdentityFailure, IdentityProvider,
        IdentityProviderKind, ProviderUser, ResetFinish, ResetStart, SetPassword,
    },
    records::EmailAddress,
};

struct FakeUser {
    subject: String,
    email: EmailAddress,
    password: String,
    verified: bool,
}

#[derive(Default)]
struct FakeProviderState {
    users: Vec<FakeUser>,
    next: u64,
    reset_tokens: HashMap<String, String>,
    sessions: Vec<(String, String)>,
    require_verified: bool,
    rejected_passwords: Vec<String>,
    fail_next: Option<IdentityFailure>,
    reset_delay: Option<std::time::Duration>,
    calls: Vec<&'static str>,
}

impl FakeProviderState {
    fn is_password_rejected(&self, password: &str) -> bool {
        self.rejected_passwords
            .iter()
            .any(|rejected| rejected == password)
    }

    fn find_by_email(&self, email: &EmailAddress) -> Option<&FakeUser> {
        self.users
            .iter()
            .find(|user| user.email.normalized() == email.normalized())
    }
}

/// A faithful fake identity provider: addresses are trimmed and lowercased and unique, a wrong
/// password and an unknown address answer alike, an unverified address is refused when the
/// provider requires verification (the WorkOS dashboard setting), reset tokens are single-use
/// and end the user's sessions, and every authentication opens a provider session that stays
/// open until ended. `fail_next` makes the next call fail as the provider would when it is down.
#[derive(Clone, Default)]
pub struct FakeIdentityProvider {
    state: Arc<Mutex<FakeProviderState>>,
}

impl FakeIdentityProvider {
    fn state(&self) -> MutexGuard<'_, FakeProviderState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the provider refuses to authenticate an address it has not verified.
    pub fn require_verified(&self, required: bool) {
        self.state().require_verified = required;
    }

    /// Passwords the provider's own policy refuses.
    pub fn reject_password(&self, password: &str) {
        self.state().rejected_passwords.push(password.to_owned());
    }

    /// The next call fails with `failure` (and changes nothing).
    pub fn fail_next(&self, failure: IdentityFailure) {
        self.state().fail_next = Some(failure);
    }

    /// The next `begin_password_reset` takes this long (a slow provider).
    pub fn delay_next_reset(&self, delay: std::time::Duration) {
        self.state().reset_delay = Some(delay);
    }

    /// A user an operator made at the provider, outside any sign-up of ours.
    pub fn add_user(&self, email: &str, password: &str, verified: bool) -> String {
        let mut state = self.state();
        state.next += 1;
        let subject = format!("fake-user-{}", state.next);
        if let Ok(email) = EmailAddress::parse(email) {
            state.users.push(FakeUser {
                subject: subject.clone(),
                email,
                password: password.to_owned(),
                verified,
            });
        }
        subject
    }

    pub fn has_user(&self, email: &str) -> bool {
        EmailAddress::parse(email).is_ok_and(|email| self.state().find_by_email(&email).is_some())
    }

    pub fn is_verified(&self, email: &str) -> bool {
        EmailAddress::parse(email).is_ok_and(|email| {
            self.state()
                .users
                .iter()
                .any(|user| user.email.normalized() == email.normalized() && user.verified)
        })
    }

    /// Provider sessions opened and not yet ended.
    pub fn open_sessions(&self) -> usize {
        self.state().sessions.len()
    }

    /// The names of the calls made so far, oldest first.
    pub fn calls(&self) -> Vec<&'static str> {
        self.state().calls.clone()
    }

    fn begin(state: &mut FakeProviderState, call: &'static str) -> Result<(), IdentityFailure> {
        state.calls.push(call);
        match state.fail_next.take() {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }

    fn user_view(user: &FakeUser) -> ProviderUser {
        ProviderUser {
            subject: user.subject.clone(),
            email: user.email.clone(),
            email_verified: user.verified,
        }
    }
}

impl IdentityProvider for FakeIdentityProvider {
    fn kind(&self) -> IdentityProviderKind {
        IdentityProviderKind::Fake
    }

    async fn create_user(
        &self,
        email: &EmailAddress,
        password: &str,
        _caller: CallerContext,
    ) -> Result<CreateUser, IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "create_user")?;
        if state.find_by_email(email).is_some() {
            return Ok(CreateUser::EmailNotAvailable);
        }
        if state.is_password_rejected(password) {
            return Ok(CreateUser::PasswordRejected);
        }
        state.next += 1;
        let user = FakeUser {
            subject: format!("fake-user-{}", state.next),
            email: email.clone(),
            password: password.to_owned(),
            verified: false,
        };
        let view = Self::user_view(&user);
        state.users.push(user);
        Ok(CreateUser::Created(view))
    }

    async fn authenticate(
        &self,
        email: &EmailAddress,
        password: &str,
        _caller: CallerContext,
    ) -> Result<Authentication, IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "authenticate")?;
        let Some(user) = state.users.iter().find(|user| {
            user.email.normalized() == email.normalized() && user.password == password
        }) else {
            return Ok(Authentication::InvalidCredentials);
        };
        if !user.verified && state.require_verified {
            return Ok(Authentication::EmailVerificationRequired);
        }
        let view = Self::user_view(user);
        let session = format!("fake-session-{}-{}", view.subject, state.sessions.len() + 1);
        state.sessions.push((view.subject.clone(), session.clone()));
        Ok(Authentication::Authenticated {
            user: view,
            provider_session: Some(session),
        })
    }

    async fn find_user(
        &self,
        email: &EmailAddress,
    ) -> Result<Option<ProviderUser>, IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "find_user")?;
        Ok(state.find_by_email(email).map(Self::user_view))
    }

    async fn mark_email_verified(&self, subject: &str) -> Result<(), IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "mark_email_verified")?;
        if let Some(user) = state.users.iter_mut().find(|user| user.subject == subject) {
            user.verified = true;
        }
        Ok(())
    }

    async fn set_password(
        &self,
        subject: &str,
        password: &str,
    ) -> Result<SetPassword, IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "set_password")?;
        if state.is_password_rejected(password) {
            return Ok(SetPassword::Rejected);
        }
        if let Some(user) = state.users.iter_mut().find(|user| user.subject == subject) {
            user.password = password.to_owned();
        }
        state.sessions.retain(|(owner, _)| owner != subject);
        Ok(SetPassword::Set)
    }

    async fn begin_password_reset(
        &self,
        email: &EmailAddress,
    ) -> Result<ResetStart, IdentityFailure> {
        let delay = self.state().reset_delay.take();
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        let mut state = self.state();
        Self::begin(&mut state, "begin_password_reset")?;
        let Some(subject) = state.find_by_email(email).map(|user| user.subject.clone()) else {
            return Ok(ResetStart::NoSuchUser);
        };
        state.next += 1;
        let token = format!("fake-reset-token-{:06}", state.next);
        state.reset_tokens.insert(token.clone(), subject);
        Ok(ResetStart::Started { token })
    }

    async fn finish_password_reset(
        &self,
        token: &str,
        new_password: &str,
    ) -> Result<ResetFinish, IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "finish_password_reset")?;
        if state.is_password_rejected(new_password) {
            return Ok(ResetFinish::PasswordRejected);
        }
        let Some(subject) = state.reset_tokens.remove(token) else {
            return Ok(ResetFinish::InvalidToken);
        };
        state.sessions.retain(|(owner, _)| *owner != subject);
        let Some(user) = state.users.iter_mut().find(|user| user.subject == subject) else {
            return Ok(ResetFinish::InvalidToken);
        };
        user.password = new_password.to_owned();
        // A completed reset proves control of the mailbox.
        user.verified = true;
        Ok(ResetFinish::Reset(Self::user_view(user)))
    }

    async fn end_session(&self, provider_session: &str) -> Result<(), IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "end_session")?;
        state.sessions.retain(|(_, id)| id != provider_session);
        Ok(())
    }

    async fn delete_user(&self, subject: &str) -> Result<(), IdentityFailure> {
        let mut state = self.state();
        Self::begin(&mut state, "delete_user")?;
        state.users.retain(|user| user.subject != subject);
        state.sessions.retain(|(owner, _)| owner != subject);
        state.reset_tokens.retain(|_, owner| owner != subject);
        Ok(())
    }
}
