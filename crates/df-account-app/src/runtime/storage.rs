use web_sys::Window;

use crate::{
    state::{PendingCheckout, PendingTableAction},
    wire_campaign::PlacementAction,
};

/// Where a checkout attempt is kept until its outcome is resolved; per tab, gone when it closes.
/// The value is `operation|amount_cents|checkout_id|method|account`, the checkout empty until the
/// server issued it.
const PENDING_CHECKOUT_KEY: &str = "dungeonflux.credit.pending";

/// Where the dashboard keeps the Play now key of the launcher tab it opens. It is the device's
/// (the new tab shares it; a tab's own storage would not), one key at a time, so only the latest
/// link the dashboard opened presses Play now by itself. A key is an operation id, not a secret.
const LAUNCHER_KEY: &str = "dungeonflux.launcher.key";

/// Where a table's action whose answer may be lost is kept until its replay is answered; per tab,
/// so a reload finds it, per table, so another table's action never replaces it, and per account,
/// so another account that signs in on this device neither finds it, sends it nor erases it. The
/// key is this prefix, the session id, a dot and the account's stable id (hex); the value is
/// `operation|action|revision`.
const PENDING_TABLE_ACTION_KEY: &str = "dungeonflux.table.pending.";

/// The tab's session storage is missing, refused the call, or held text that is not an attempt.
pub(super) struct StorageRefused;

fn launcher_storage(window: &Window) -> Result<web_sys::Storage, StorageRefused> {
    window.local_storage().ok().flatten().ok_or(StorageRefused)
}

pub(super) fn keep_launcher_key(window: &Window, operation: &str) -> Result<(), StorageRefused> {
    launcher_storage(window)?
        .set_item(LAUNCHER_KEY, operation)
        .map_err(|_| StorageRefused)
}

pub(super) fn kept_launcher_key(window: &Window) -> Result<String, StorageRefused> {
    launcher_storage(window)?
        .get_item(LAUNCHER_KEY)
        .ok()
        .flatten()
        .ok_or(StorageRefused)
}

fn table_action_prefix(session_id: &str) -> String {
    format!("{PENDING_TABLE_ACTION_KEY}{session_id}.")
}

fn table_action_key(session_id: &str, account: &str) -> String {
    format!("{}{}", table_action_prefix(session_id), account)
}

pub(super) fn remember_table_action(
    window: &Window,
    session_id: &str,
    pending: &PendingTableAction,
) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    let key = table_action_key(session_id, &pending.account);
    storage
        .set_item(
            &key,
            &format!(
                "{}|{}|{}",
                pending.operation,
                pending.action.key(),
                pending.revision
            ),
        )
        .map_err(|_| StorageRefused)?;
    // Written is not kept until it reads back: a storage that drops writes must not look kept.
    match storage.get_item(&key) {
        Ok(Some(text)) if text.starts_with(&pending.operation) => Ok(()),
        _ => Err(StorageRefused),
    }
}

/// Drops this account's kept action for this table; nobody else's is touched.
pub(super) fn forget_table_action(
    window: &Window,
    session_id: &str,
    account: &str,
) -> Result<(), StorageRefused> {
    checkout_storage(window)?
        .remove_item(&table_action_key(session_id, account))
        .map_err(|_| StorageRefused)
}

/// The keys of every account's kept actions for this table.
fn table_action_keys(
    storage: &web_sys::Storage,
    session_id: &str,
) -> Result<Vec<String>, StorageRefused> {
    let prefix = table_action_prefix(session_id);
    let count = storage.length().map_err(|_| StorageRefused)?;
    let mut keys = Vec::new();
    for index in 0..count {
        if let Some(key) = storage.key(index).map_err(|_| StorageRefused)?
            && key.starts_with(&prefix)
        {
            keys.push(key);
        }
    }
    Ok(keys)
}

/// Drops the actions other accounts kept for this table, on this device only.
pub(super) fn forget_other_accounts(
    window: &Window,
    session_id: &str,
    keep_account: &str,
) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    let keep = table_action_key(session_id, keep_account);
    for key in table_action_keys(&storage, session_id)? {
        if key != keep {
            storage.remove_item(&key).map_err(|_| StorageRefused)?;
        }
    }
    Ok(())
}

/// This account's kept action for this table, when readable, and whether another account kept one.
pub(super) fn recall_table_action(
    window: &Window,
    session_id: &str,
    account: &str,
) -> Result<(Option<PendingTableAction>, bool), StorageRefused> {
    let storage = checkout_storage(window)?;
    let own_key = table_action_key(session_id, account);
    let has_other = table_action_keys(&storage, session_id)?
        .iter()
        .any(|key| *key != own_key);
    let Some(text) = storage.get_item(&own_key).map_err(|_| StorageRefused)? else {
        return Ok((None, has_other));
    };
    let fields: Vec<&str> = text.split('|').collect();
    let [operation, action, revision] = fields.as_slice() else {
        return Err(StorageRefused);
    };
    Ok((
        Some(PendingTableAction {
            account: account.to_owned(),
            operation: (*operation).to_owned(),
            action: PlacementAction::from_key(action).ok_or(StorageRefused)?,
            revision: revision.parse().map_err(|_| StorageRefused)?,
        }),
        has_other,
    ))
}

fn checkout_storage(window: &Window) -> Result<web_sys::Storage, StorageRefused> {
    window
        .session_storage()
        .ok()
        .flatten()
        .ok_or(StorageRefused)
}

pub(super) fn remember_checkout(
    window: &Window,
    attempt: &PendingCheckout,
) -> Result<(), StorageRefused> {
    // Fields are `operation|amount|checkout|method|account`; the checkout is empty until issued.
    checkout_storage(window)?
        .set_item(
            PENDING_CHECKOUT_KEY,
            &format!(
                "{}|{}||{}|{}",
                attempt.operation,
                attempt.amount_cents,
                attempt.method.as_deref().unwrap_or_default(),
                attempt.account.as_deref().unwrap_or_default()
            ),
        )
        .map_err(|_| StorageRefused)
}

/// Ties the kept attempt to the checkout issued for it. An attempt already bound to another
/// checkout is left alone.
pub(super) fn bind_checkout(window: &Window, checkout: &str) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    let Some(text) = storage
        .get_item(PENDING_CHECKOUT_KEY)
        .map_err(|_| StorageRefused)?
    else {
        return Ok(());
    };
    let mut fields: Vec<&str> = text.split('|').collect();
    // Only an attempt not yet bound to a checkout is bound.
    if fields.len() < 3 || !fields[2].is_empty() {
        return Ok(());
    }
    fields[2] = checkout;
    storage
        .set_item(PENDING_CHECKOUT_KEY, &fields.join("|"))
        .map_err(|_| StorageRefused)
}

/// Drops the kept attempt. With `only`, an attempt bound to a different checkout (or to none) is
/// left alone, so resolving one return never erases another attempt.
pub(super) fn forget_checkout(window: &Window, only: Option<&str>) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    if let Some(only) = only {
        let kept = storage
            .get_item(PENDING_CHECKOUT_KEY)
            .map_err(|_| StorageRefused)?;
        if kept.as_deref().and_then(|text| text.split('|').nth(2)) != Some(only) {
            return Ok(());
        }
    }
    storage
        .remove_item(PENDING_CHECKOUT_KEY)
        .map_err(|_| StorageRefused)
}

/// The kept attempt. With `checkout`, only an attempt bound to exactly that checkout is returned,
/// so a return never replays an unrelated attempt from the same tab.
pub(super) fn recall_checkout(
    window: &Window,
    checkout: Option<&str>,
) -> Result<Option<PendingCheckout>, StorageRefused> {
    let Some(text) = checkout_storage(window)?
        .get_item(PENDING_CHECKOUT_KEY)
        .map_err(|_| StorageRefused)?
    else {
        return Ok(None);
    };
    let fields: Vec<&str> = text.split('|').collect();
    let operation = fields.first().ok_or(StorageRefused)?;
    let amount_cents = fields
        .get(1)
        .ok_or(StorageRefused)?
        .parse()
        .map_err(|_| StorageRefused)?;
    let bound = fields.get(2).copied().filter(|bound| !bound.is_empty());
    if checkout.is_some_and(|wanted| bound != Some(wanted)) {
        return Ok(None);
    }
    let text = |index: usize| {
        fields
            .get(index)
            .copied()
            .filter(|field| !field.is_empty())
            .map(str::to_owned)
    };
    Ok(Some(PendingCheckout {
        operation: (*operation).to_owned(),
        amount_cents,
        method: text(3),
        account: text(4),
    }))
}
