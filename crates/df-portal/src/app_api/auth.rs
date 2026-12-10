//! Sign up, sign in, sign out, email verification and password reset, all through
//! `CustomerService`. Verification and reset tokens arrive in the JSON body only, never in a path
//! or query (they come from the URL fragment of the emailed link). Answers that could reveal
//! whether an address has an account are the same for both.

use axum::extract::State;

use df_account_app::wire::{
    Accepted, ApiError, CSRF_FORM, ErrorCode, ForgotPasswordRequest, Refusal, ResetOutcome,
    ResetPasswordRequest, SessionView, SignInRequest, SignUpRequest, VerifyEmailRequest,
    VerifyOutcome,
};
use df_customer::{
    AccountStore, EmailRefusal, EmailSender, LoginOutcome, PasswordRefusal, ResendOutcome,
    ResetConfirmOutcome, ResetRequestOutcome, SignupForm, SignupOutcome, SignupRefusal,
    VerifyWithPasswordOutcome,
};

use super::{
    guard::{
        ApiBody, ApiFailure, ApiResult, Nothing, Reply, SameSite, SessionPost, VisitorPost,
        clear_secret_cookie, presession_for_visitor, reply, secret_cookie,
    },
    ids,
    ports::Ports,
    session::signed_in_view,
    state::AppApiState,
};
use crate::security::{ClientInfo, PRESESSION_COOKIE, SESSION_COOKIE};

const fn email_refusal(refusal: EmailRefusal) -> Refusal {
    match refusal {
        EmailRefusal::Empty => Refusal::EmailEmpty,
        EmailRefusal::TooLong => Refusal::EmailTooLong,
        EmailRefusal::Malformed => Refusal::EmailMalformed,
    }
}

const fn password_refusal(refusal: PasswordRefusal) -> Refusal {
    match refusal {
        PasswordRefusal::TooShort => Refusal::PasswordTooShort,
        PasswordRefusal::TooLong => Refusal::PasswordTooLong,
        PasswordRefusal::MatchesEmail => Refusal::PasswordMatchesEmail,
        PasswordRefusal::Common => Refusal::PasswordCommon,
    }
}

const fn refused<T>(refusal: Refusal) -> ApiResult<T> {
    Err(ApiFailure::new(ApiError::refused(refusal)))
}

const ACCEPTED: Accepted = Accepted { accepted: true };

pub(super) async fn sign_up<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    _guard: VisitorPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<SignUpRequest>,
) -> ApiResult<Accepted> {
    if !body.is_adult {
        return refused(Refusal::AdultRequired);
    }
    if !body.is_us_resident {
        return refused(Refusal::UsResidentRequired);
    }
    if !body.accepts_terms {
        return refused(Refusal::TermsRequired);
    }
    let operation = ids::operation(&body.operation)?;
    let form = SignupForm {
        email: &body.email,
        password: &body.password,
        operation,
        adult_attested: body.is_adult && body.is_us_resident,
        terms_version: body.terms_version,
    };
    match state.service.signup(form, client).await? {
        SignupOutcome::CheckYourEmail => reply(ACCEPTED),
        SignupOutcome::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
        SignupOutcome::Refused(SignupRefusal::Email(refusal)) => refused(email_refusal(refusal)),
        SignupOutcome::Refused(SignupRefusal::Password(refusal)) => {
            refused(password_refusal(refusal))
        }
        SignupOutcome::Refused(SignupRefusal::PasswordRejected) => refused(Refusal::PasswordCommon),
        SignupOutcome::Refused(SignupRefusal::StaleForm) => {
            Err(ApiFailure::of(ErrorCode::StaleForm))
        }
        SignupOutcome::Refused(SignupRefusal::AdultAttestationRequired) => {
            refused(Refusal::AdultRequired)
        }
        SignupOutcome::Refused(SignupRefusal::TermsVersionChanged) => {
            refused(Refusal::TermsRequired)
        }
    }
}

/// Signs in with a new session and a new CSRF token; an earlier session of the caller ends, and
/// the spent pre-session cookie is cleared so a token from before sign-in is never promoted.
pub(super) async fn sign_in<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    guard: VisitorPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<SignInRequest>,
) -> ApiResult<SessionView> {
    let issued = match state
        .service
        .login(&body.email, &body.password, client)
        .await?
    {
        LoginOutcome::SignedIn(issued) => issued,
        LoginOutcome::Refused => return refused(Refusal::WrongPassword),
        LoginOutcome::VerificationRequired => {
            return Err(ApiFailure::of(ErrorCode::NotVerified));
        }
        LoginOutcome::Throttled => return Err(ApiFailure::of(ErrorCode::Throttled)),
    };
    let token = issued.token.text();
    let Some(fresh) = state.service.authenticate(&token).await? else {
        return Err(ApiFailure::of(ErrorCode::Unavailable));
    };
    if let Some(previous) = guard.caller
        && previous.session != fresh.session
        && let Err(error) = state.service.logout(&previous, client).await
    {
        df_observe::record_audit_line(
            "app_api.sign_in",
            format!(
                "APP_API sign_in previous_session_kept reason={}",
                error.label()
            ),
        );
    }
    let view = signed_in_view(&state, &fresh).await?;
    Ok(Reply::new(view)
        .with_cookie(secret_cookie(
            SESSION_COOKIE,
            &token,
            issued.max_age_s,
            SameSite::Lax,
        ))
        .with_cookie(clear_secret_cookie(PRESESSION_COOKIE, SameSite::Lax)))
}

/// Ends the session and answers with the anonymous view and a fresh pre-session token.
pub(super) async fn sign_out<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ClientInfo(client): ClientInfo,
    ApiBody(_nothing): ApiBody<Nothing>,
) -> ApiResult<SessionView> {
    state.service.logout(&caller, client).await?;
    let (secret, cookie) = presession_for_visitor(None)?;
    let mut answer = Reply::new(SessionView {
        google_enabled: state.service.google_enabled(),
        csrf: secret.form_token(CSRF_FORM),
        account: None,
        dev_sign_in: None,
    })
    .with_cookie(clear_secret_cookie(SESSION_COOKIE, SameSite::Lax));
    if let Some(cookie) = cookie {
        answer = answer.with_cookie(cookie);
    }
    Ok(answer)
}

pub(super) async fn verify_email<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    guard: VisitorPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<VerifyEmailRequest>,
) -> ApiResult<VerifyOutcome> {
    if body.password.is_empty() {
        return refused(Refusal::PasswordTooShort);
    }
    match state
        .service
        .verify_email_and_set_password(&body.token, &body.password, &body.confirmation, client)
        .await?
    {
        VerifyWithPasswordOutcome::Verified(issued) => {
            let token = issued.token.text();
            if let Some(previous) = guard.caller {
                let fresh_session = state
                    .service
                    .authenticate(&token)
                    .await
                    .ok()
                    .flatten()
                    .map(|fresh| fresh.session);
                if fresh_session != Some(previous.session)
                    && let Err(error) = state.service.logout(&previous, client).await
                {
                    df_observe::record_audit_line(
                        "app_api.verify_email",
                        format!(
                            "APP_API verify_email previous_session_kept reason={}",
                            error.label()
                        ),
                    );
                }
            }
            Ok(Reply::new(VerifyOutcome::Verified)
                .with_cookie(secret_cookie(
                    SESSION_COOKIE,
                    &token,
                    issued.max_age_s,
                    SameSite::Lax,
                ))
                .with_cookie(clear_secret_cookie(PRESESSION_COOKIE, SameSite::Lax)))
        }
        VerifyWithPasswordOutcome::AlreadyVerified => reply(VerifyOutcome::AlreadyVerified),
        VerifyWithPasswordOutcome::InvalidLink => reply(VerifyOutcome::InvalidLink),
        VerifyWithPasswordOutcome::Mismatch => refused(Refusal::PasswordMismatch),
        VerifyWithPasswordOutcome::Refused(refusal) => refused(password_refusal(refusal)),
        VerifyWithPasswordOutcome::ProviderRejectedPassword => refused(Refusal::PasswordCommon),
        VerifyWithPasswordOutcome::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

pub(super) async fn resend_verification<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(_nothing): ApiBody<Nothing>,
) -> ApiResult<Accepted> {
    match state.service.resend_verification(&caller).await? {
        ResendOutcome::Sent | ResendOutcome::AlreadyVerified => reply(ACCEPTED),
        ResendOutcome::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

pub(super) async fn forgot_password<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    _guard: VisitorPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<ForgotPasswordRequest>,
) -> ApiResult<Accepted> {
    match state
        .service
        .request_password_reset(&body.email, client)
        .await?
    {
        ResetRequestOutcome::Accepted => reply(ACCEPTED),
        ResetRequestOutcome::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

pub(super) async fn reset_password<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    _guard: VisitorPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<ResetPasswordRequest>,
) -> ApiResult<ResetOutcome> {
    let outcome = state
        .service
        .confirm_password_reset(&body.token, &body.password, &body.confirmation, client)
        .await?;
    match outcome {
        ResetConfirmOutcome::Reset => reply(ResetOutcome::Reset),
        ResetConfirmOutcome::InvalidLink => reply(ResetOutcome::InvalidLink),
        ResetConfirmOutcome::Mismatch => refused(Refusal::PasswordMismatch),
        ResetConfirmOutcome::Refused(refusal) => refused(password_refusal(refusal)),
        ResetConfirmOutcome::ProviderRejectedPassword => refused(Refusal::PasswordCommon),
        ResetConfirmOutcome::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        net::{IpAddr, SocketAddr},
        sync::Arc,
        time::Duration,
    };

    use axum::{
        body::Body,
        extract::ConnectInfo,
        http::{Method, Request, StatusCode, header},
    };
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use df_account_app::wire::{CSRF_HEADER, CURRENT_TERMS_VERSION};
    use df_customer::{
        BuiltInCommonPasswords, Client, CustomerConfig, CustomerService, DeviceLabel, FakeClock,
        HashingParameters, HostConfig, IdentitySource, LinkStyle, MailIdentity, MailPurpose,
        PublicOrigin, SignupForm, SignupOutcome, Tunables, VerifyWithPasswordOutcome,
        contract::START_MS,
        fakes::{MemoryAccountStore, RecordingMail},
    };

    use crate::{
        PortalOrigin,
        app_api::{AppApiState, TableOrigin, api_router, fakes::FakePorts},
        security::SESSION_COOKIE,
    };

    const ORIGIN: &str = "http://127.0.0.1:8099";
    const PASSWORD: &str = "lantern under the old mill";

    fn extract_mailed_token(mail: &RecordingMail, to: &str) -> String {
        let message = mail
            .messages()
            .into_iter()
            .rev()
            .find(|message| message.to == to && message.purpose == MailPurpose::VerifyEmail)
            .expect("verification mail sent");
        let (_, rest) = message.body.split_once("#token=").expect("token fragment");
        rest.chars().take_while(char::is_ascii_hexdigit).collect()
    }

    #[tokio::test]
    async fn verify_email_revokes_previous_authenticated_session_on_account_switch() {
        let mail = RecordingMail::default();
        let clock = FakeClock::at(START_MS);
        let hosts = HostConfig::new(
            PublicOrigin::parse(ORIGIN).unwrap(),
            MailIdentity::new(
                "DungeonFlux",
                "accounts@mail.example.test",
                "support@example.test",
            )
            .unwrap(),
            LinkStyle::App,
        );
        let store = MemoryAccountStore::default();
        let (service, _tasks) = CustomerService::start(
            CustomerConfig {
                hosts,
                identity: IdentitySource::local_passwords(),
                tunables: Tunables::default(),
                hashing: HashingParameters::TEST,
                maximum_concurrent_hashes: 4,
                hash_permit_wait: Duration::from_secs(5),
                provider_signup_floor: Duration::ZERO,
                dev_allow_local_passwords_on_https: false,
            },
            store,
            mail.clone(),
            Arc::new(clock.clone()),
            Arc::new(BuiltInCommonPasswords),
        )
        .await
        .unwrap();
        let ports = Arc::new(FakePorts::new(ORIGIN, Arc::new(clock), TableOrigin::none()));
        let state = AppApiState::new(service.clone(), PortalOrigin::parse(ORIGIN).unwrap(), ports);
        let app = api_router(state);

        let alice_client = Client {
            ip: Some(IpAddr::from([192, 0, 2, 10])),
            device: DeviceLabel::Unknown,
        };
        assert!(matches!(
            service
                .signup(
                    SignupForm {
                        email: "alice@example.test",
                        password: PASSWORD,
                        operation: service.new_operation().unwrap(),
                        adult_attested: true,
                        terms_version: CURRENT_TERMS_VERSION.to_owned(),
                    },
                    alice_client,
                )
                .await
                .unwrap(),
            SignupOutcome::CheckYourEmail
        ));
        mail.wait_for(1).await;
        let alice_verify_token = extract_mailed_token(&mail, "alice@example.test");
        let VerifyWithPasswordOutcome::Verified(alice_issued) = service
            .verify_email_and_set_password(&alice_verify_token, PASSWORD, PASSWORD, alice_client)
            .await
            .unwrap()
        else {
            panic!("alice verification should succeed");
        };
        let alice_session_token = alice_issued.token.text();
        let alice = service
            .authenticate(&alice_session_token)
            .await
            .unwrap()
            .expect("alice session active before switch");

        let bob_client = Client {
            ip: Some(IpAddr::from([192, 0, 2, 11])),
            device: DeviceLabel::Unknown,
        };
        assert!(matches!(
            service
                .signup(
                    SignupForm {
                        email: "bob@example.test",
                        password: PASSWORD,
                        operation: service.new_operation().unwrap(),
                        adult_attested: true,
                        terms_version: CURRENT_TERMS_VERSION.to_owned(),
                    },
                    bob_client,
                )
                .await
                .unwrap(),
            SignupOutcome::CheckYourEmail
        ));
        mail.wait_for(2).await;
        let bob_verify_token = extract_mailed_token(&mail, "bob@example.test");

        // Fetch Alice's session CSRF token from `/app/api/session`.
        let mut session_req = Request::builder()
            .method(Method::GET)
            .uri("/app/api/session")
            .header(
                header::COOKIE,
                format!("{SESSION_COOKIE}={alice_session_token}"),
            )
            .body(Body::empty())
            .unwrap();
        session_req
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(
                IpAddr::from([192, 0, 2, 10]),
                40_000,
            )));
        let session_resp = app.clone().oneshot(session_req).await.unwrap();
        assert_eq!(session_resp.status(), StatusCode::OK);
        let session_bytes = session_resp.into_body().collect().await.unwrap().to_bytes();
        let session_json: Value = serde_json::from_slice(&session_bytes).unwrap();
        let alice_csrf = session_json["csrf"].as_str().unwrap().to_owned();

        // While signed in as Alice, verify Bob's email via `/app/api/verify-email`.
        let body = json!({
            "token": bob_verify_token,
            "password": PASSWORD,
            "confirmation": PASSWORD,
        })
        .to_string();
        let mut verify_req = Request::builder()
            .method(Method::POST)
            .uri("/app/api/verify-email")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, ORIGIN)
            .header("sec-fetch-site", "same-origin")
            .header(CSRF_HEADER, alice_csrf)
            .header(
                header::COOKIE,
                format!("{SESSION_COOKIE}={alice_session_token}"),
            )
            .body(Body::from(body))
            .unwrap();
        verify_req
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(
                IpAddr::from([192, 0, 2, 10]),
                40_000,
            )));
        let verify_resp = app.oneshot(verify_req).await.unwrap();
        assert_eq!(verify_resp.status(), StatusCode::OK);
        let bob_cookie = verify_resp
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|cookie| {
                cookie
                    .split(';')
                    .next()
                    .and_then(|pair| pair.strip_prefix(&format!("{SESSION_COOKIE}=")))
            })
            .expect("new session cookie issued for bob")
            .to_owned();
        let verify_bytes = verify_resp.into_body().collect().await.unwrap().to_bytes();
        let verify_json: Value = serde_json::from_slice(&verify_bytes).unwrap();
        assert_eq!(verify_json, json!("verified"));

        // Bob's newly issued session must authenticate as a different account/session, and
        // Alice's previous session must be revoked server-side.
        let bob = service
            .authenticate(&bob_cookie)
            .await
            .unwrap()
            .expect("bob session active");
        assert_ne!(bob.account.id, alice.account.id);
        assert_ne!(bob.session, alice.session);
        assert!(
            service
                .authenticate(&alice_session_token)
                .await
                .unwrap()
                .is_none(),
            "previous authenticated session must be revoked when verify_email switches accounts"
        );
    }
}
