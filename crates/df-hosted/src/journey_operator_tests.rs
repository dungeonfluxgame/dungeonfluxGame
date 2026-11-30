//! The operator console against the real hosted router (#1974): an account is an operator only
//! through a current grant in the account store (active MFA enrolment of the grant's generation),
//! and a support operator lists every account's review rows.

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
            "INSERT INTO accounts.operator_mfa (account_id, generation, credential_generation, state, \
                    seal_key_id, sealed_secret, created_at_ms, confirmed_at_ms, last_used_step) \
             SELECT account_id, 1, credential_generation, 'active', 'test-key', '\\x01', $2::bigint - 1000, \
                    $2::bigint - 1000, 0 FROM accounts.account WHERE account_id = $1",
            &[&account, &now],
        )
        .await
        .unwrap();
    connection
        .client
        .execute(
            "INSERT INTO accounts.operator_grant (grant_id, account_id, capabilities, scope_kind, \
                    scope_id, version, issued_at_ms, expires_at_ms, enrolment_generation, reason) \
             VALUES (decode(replace(gen_random_uuid()::text, '-', ''), 'hex'), $1, $2, 0, NULL, 1, $3::bigint - 1000, $3::bigint + 86400000, 1, \
                    'support rota')",
            &[&account, &capabilities, &now],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_support_operator_lists_every_accounts_reviews_through_the_hosted_console() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        // A customer whose purchase took an external refund the available credit could not cover.
        let mut customer = Browser::new(hosted.router());
        customer.verified_as(fixture, "robin@example.test").await;
        customer.top_up().await;
        let connection = database(fixture).await;
        let customer_id = account_of(&connection, "robin@example.test").await;
        connection
            .client
            .batch_execute(&format!(
                "SET session_replication_role = replica; \
                 INSERT INTO finance.account_review (processor, refund_ref, payer_account_id, lot_id, \
                        reason, shortfall_micro_dollars, raised_at_ms) \
                 SELECT coalesce(processor, 'fake'), 'pay_x:re_1', payer_account_id, lot_id, \
                        'external_refund_over_available', 7000000, 1 \
                   FROM finance.funding_lot WHERE payer_account_id = '\\x{}' AND class = 'purchased'; \
                 SET session_replication_role = origin",
                df_commerce::finance_ids::hex(&customer_id)
            ))
            .await
            .unwrap();
        // Signed in, but no grant yet: forbidden.
        let mut operator = Browser::new(hosted.router());
        operator.verified_as(fixture, "ops@example.test").await;
        let (status, _) = operator
            .request("GET", "/app/api/admin/account-reviews", Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // A grant without SupportInspect is still forbidden here.
        let operator_id = account_of(&connection, "ops@example.test").await;
        grant_operator(&connection, &operator_id, &[6]).await;
        let (status, _) = operator
            .request("GET", "/app/api/admin/account-reviews", Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // With SupportInspect the operator reads the customer's review.
        grant_operator_capability(&connection, &operator_id, 1).await;
        let (status, reviews) = operator
            .request(
                "GET",
                &format!(
                    "/app/api/admin/account-reviews?account={}",
                    df_commerce::finance_ids::hex(&customer_id)
                ),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{reviews}");
        assert_eq!(reviews[0]["refund_ref"], json!("pay_x:re_1"));
        assert_eq!(reviews[0]["shortfall_micro_dollars"], json!(7_000_000));
        assert_eq!(reviews[0]["open"], json!(true));
        // The customer is never an operator.
        let (status, _) = customer
            .request("GET", "/app/api/admin/account-reviews", Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // A revoked enrolment ends the grant at once.
        connection
            .client
            .execute(
                "UPDATE accounts.operator_mfa SET state = 'revoked' WHERE account_id = $1",
                &[&operator_id],
            )
            .await
            .unwrap();
        let (status, _) = operator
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
            "UPDATE accounts.operator_grant SET capabilities = capabilities || $2::smallint WHERE account_id = $1",
            &[&account, &capability],
        )
        .await
        .unwrap();
}
