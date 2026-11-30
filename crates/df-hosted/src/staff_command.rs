//! `df-portal-hosted staff <enrol|reset|grant|revoke|list>` (`planning/staff-access.md` section 5):
//! staff roles are granted and revoked only here, on the server, never over HTTP. It reads the
//! service's own environment and opens only the account and operator stores and the mail sender;
//! it starts nothing. Every change needs `--reason`.

use df_customer::operator_contract::{OperatorError, OperatorReason};
use df_customer::{AccountStore, EmailAddress, EmailSender, MessageBuilder};
use df_persistence::account_closure::TimeoutPolicy;
use df_persistence::account_store::PostgresAccountStore;
use df_persistence::operator_store::PostgresOperatorStore;

use crate::config::{Config, Profile};

const USAGE: &str = "usage: df-portal-hosted staff \
    <enrol|reset|revoke> --email <address> --reason <text> | \
    grant --email <address> --role <name from the roles file> --days <1-30> --reason <text> | list";

struct Arguments {
    verb: String,
    email: Option<String>,
    role: Option<String>,
    days: Option<u64>,
    reason: Option<String>,
}

fn parse(arguments: &[String]) -> Result<Arguments, String> {
    let mut iter = arguments.iter();
    let verb = iter.next().ok_or(USAGE)?.clone();
    let mut parsed = Arguments {
        verb,
        email: None,
        role: None,
        days: None,
        reason: None,
    };
    while let Some(flag) = iter.next() {
        let value = iter.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--email" => parsed.email = Some(value.clone()),
            "--role" => parsed.role = Some(value.clone()),
            "--days" => {
                let days: u64 = value.parse().map_err(|_| "--days is 1 to 30")?;
                if !(1..=30).contains(&days) {
                    return Err("--days is 1 to 30".to_owned());
                }
                parsed.days = Some(days);
            }
            "--reason" => parsed.reason = Some(value.clone()),
            _ => return Err(USAGE.to_owned()),
        }
    }
    Ok(parsed)
}

fn refused(error: OperatorError) -> String {
    format!("refused: {error:?}")
}

/// Runs one staff command and returns what to print.
pub async fn run(arguments: &[String]) -> Result<String, String> {
    let arguments = parse(arguments)?;
    let config = Config::from_env().map_err(|error| format!("configuration refused: {error:?}"))?;
    let timeout = if config.profile == Profile::Development {
        TimeoutPolicy::NotChecked
    } else {
        TimeoutPolicy::AtMostMs(10_000)
    };
    let accounts = PostgresAccountStore::open(
        config.database.clone(),
        config.transport.clone(),
        1,
        timeout,
    )
    .await
    .map_err(|error| format!("account store: {error:?}"))?;
    let store = PostgresOperatorStore::open(config.database.clone(), config.transport.clone())
        .await
        .map_err(refused)?;
    let operators = crate::operators::HostedOperators::new(
        accounts.clone(),
        store,
        config.operator_seal_keys.clone(),
        crate::operators::load_staff_roles(&config.staff_roles),
    );
    // Staff features are off while the roles file is unavailable (`planning/admin-controls.md`).
    let roles = operators
        .roles()
        .ok_or("refused: the staff roles file (DF_STAFF_ROLES) is missing or broken")?;
    let service = operators.service();
    if arguments.verb == "list" {
        let rows = service.staff().await.map_err(refused)?;
        return Ok(rows
            .iter()
            .map(|member| {
                format!(
                    "{} role={} expires_at_ms={} revoked={} two_step={:?}",
                    member.email,
                    roles
                        .matching(&member.grant.capabilities)
                        .unwrap_or("custom"),
                    member.grant.expires_at_ms,
                    member.grant.revoked_at_ms.is_some(),
                    member.mfa
                )
            })
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let email = EmailAddress::parse(arguments.email.as_deref().ok_or(USAGE)?)
        .map_err(|_| "--email is not an address")?;
    let reason = OperatorReason::parse(arguments.reason.as_deref().ok_or(USAGE)?)
        .map_err(|_| "--reason is 1 to 500 characters")?;
    let account = accounts
        .account_by_email(email.normalized())
        .await
        .map_err(|_| "account store unavailable")?
        .ok_or("no account has that email")?;
    match arguments.verb.as_str() {
        "enrol" | "reset" => {
            if arguments.verb == "reset" {
                service
                    .reset_enrolment(account.id, reason.clone())
                    .await
                    .map_err(refused)?;
            }
            let token = service
                .begin_enrolment(account.id, reason)
                .await
                .map_err(refused)?;
            let sender = crate::runtime::mail_sender(config.mail)
                .await
                .map_err(|error| format!("mail: {error:?}"))?;
            sender
                // To the account's own verified address, as stored.
                .send(
                    MessageBuilder::new(&config.hosts).staff_enrolment(
                        account
                            .email
                            .as_ref()
                            .map_or(email.display(), |stored| stored.display()),
                        &token,
                    ),
                )
                .await
                .map_err(|_| "the set-up email could not be sent; run the command again")?;
            Ok(format!("set-up link sent to {}", email.masked()))
        }
        "grant" => {
            let role = arguments.role.ok_or(USAGE)?;
            let capabilities = roles.capabilities(&role).ok_or_else(|| {
                format!(
                    "--role is one of: {}",
                    roles.names().collect::<Vec<_>>().join(", ")
                )
            })?;
            let days = arguments.days.ok_or(USAGE)?;
            let receipt = service
                .grant_capabilities(account.id, capabilities.clone(), days, reason)
                .await
                .map_err(refused)?;
            Ok(format!(
                "granted {role} to {} for {days} days (operation {})",
                email.masked(),
                receipt
                    .operation
                    .as_bytes()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            ))
        }
        "revoke" => {
            let revoked = service
                .revoke_all(account.id, reason)
                .await
                .map_err(refused)?;
            Ok(format!("revoked {revoked} grant(s) of {}", email.masked()))
        }
        _ => Err(USAGE.to_owned()),
    }
}
