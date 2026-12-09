//! The operator console against the real hosted router (#1974): an account's capabilities come
//! from its current grants in the account store, but an MFA enrolment is not a sign-in's second
//! factor. No session proof exists yet, so a granted, enrolled operator on a password-only session
//! is refused the review list like everyone else.

use super::*;

/// A direct connection to the fixture's database, as its superuser.
async fn database(fixture: &Fixture) -> Connection {
    Connection::open(
        &fixture.url.parse().unwrap(),
        &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
    )
    .await
    .unwrap()
}

/// The account id of `email`.
async fn account_of(connection: &Connection, email: &str) -> Vec<u8> {
    connection
        .client
        .query_one(
            "SELECT account_id FROM accounts.account WHERE email_normalized = $1",
            &[&email],
        )
        .await
        .unwrap()
        .get(0)
}

/// Gives `account` an active MFA enrolment and a current global grant of `capabilities`.
async fn grant_operator(connection: &Connection, account: &[u8], capabilities: &[i16]) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    connection
        .client
        .execute(
            "INSERT INTO accounts.operator_mfa (account_id, generation, credential_generation, \
                    state, seal_key_id, sealed_secret, created_at_ms, confirmed_at_ms, \
                    last_used_step) \
             SELECT account_id, 1, credential_generation, 'active', 'test-key', '\\x01', \
                    $2::bigint - 1000, $2::bigint - 1000, 0 \
               FROM accounts.account WHERE account_id = $1",
            &[&account, &now],
        )
        .await
        .unwrap();
    connection
        .client
        .execute(
            "INSERT INTO accounts.operator_grant (grant_id, account_id, capabilities, scope_kind, \
                    scope_id, version, issued_at_ms, expires_at_ms, enrolment_generation, reason) \
             VALUES (decode(replace(gen_random_uuid()::text, '-', ''), 'hex'), $1, $2, 0, NULL, \
                    1, $3::bigint - 1000, $3::bigint + 86400000, 1, 'support rota')",
            &[&account, &capabilities, &now],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_granted_enrolled_operator_on_a_password_only_session_is_refused_the_review_list() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let connection = database(fixture).await;
        // Signed in, but no grant yet: forbidden.
        let mut operator = Browser::new(hosted.router());
        operator.verified_as(fixture, "ops@example.test").await;
        let (status, _) = operator
            .request("GET", "/app/api/admin/account-reviews", Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // A current SupportInspect grant and an active MFA enrolment, read from the store, still
        // prove no second factor for this session: forbidden.
        let operator_id = account_of(&connection, "ops@example.test").await;
        grant_operator(&connection, &operator_id, &[6]).await;
        grant_operator_capability(&connection, &operator_id, 1).await;
        let (status, _) = operator
            .request("GET", "/app/api/admin/account-reviews", Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // A customer is never an operator either.
        let mut customer = Browser::new(hosted.router());
        customer.verified_as(fixture, "robin@example.test").await;
        let (status, _) = customer
            .request("GET", "/app/api/admin/account-reviews", Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        drop(connection);
    })
    .await;
}

/// Adds `capability` to the operator's grant.
async fn grant_operator_capability(connection: &Connection, account: &[u8], capability: i16) {
    connection
        .client
        .execute(
            "UPDATE accounts.operator_grant SET capabilities = capabilities || $2::smallint \
             WHERE account_id = $1",
            &[&account, &capability],
        )
        .await
        .unwrap();
}
