# Admin controls: managing users and their data, and undoing what breaks

Slice note after `planning/staff-access.md` (built). Governs: `planning/account-service-research.md`
sections 7.2, 7.5 and 10, `planning/privacy-compliance-review.md` (rights requests, erasure),
`planning/legal-risk-review.md` section 7, `planning/coding-style.md`. Tracks #2014 and #2022. Revision 3
after two critic reviews.

## Owner decisions (2026-11-30)

1. Controls: suspend / unsuspend; sign out everywhere and reset; reset profile data; delete account data.
2. Repair: restore a closed account; unstick a table or session; reverse a staff action; re-send links.
3. Who: configurable role-based access from a roles file.
4. A deleted suspended account keeps a **GDPR-compliant tombstone** (section 7).
5. Action reasons live in a **redactable reason store**; the audit row stays append-only.
6. An **admin-only immediate deletion for a child's account** (under 13, COPPA); rules for counsel.
7. A missing or broken roles file **turns staff features off**; customers are unaffected.

Changes from research: the capability `Deletion` is `AccountDeletion`; an operator deletes through the
30-day closure window (the undo), except the child path. Re-authentication for an action is the fresh
code itself on a session with a live second step; the separate 10-minute recent sign-in of
staff-access section 1 is dropped for actions (it would force a new sign-in, and so a new second step,
every 10 minutes). Owner may restore it.

## 1. Roles file

`content/staff-roles.json` (`DF_STAFF_ROLES`): `{ "schema": 1, "roles": { "<name>": ["<capability>", ...] } }`,
names `[a-z][a-z0-9-]{0,31}`, capabilities by store name. Ships `support`, `billing`, `admin` (every
store capability). It only expands `staff grant --role <name>` and labels the Staff page; it is never
live authority (the grant row's capabilities are). It is edited with deploy access only (the server's
content directory). Missing, malformed or naming an unknown capability: the staff command refuses, the
Staff page answers "roles file unavailable", the error is logged; existing grants keep working and
customers are unaffected. `StaffRole` is replaced by `StaffRoles` (loaded, validated).

## 2. Codes

Store capabilities (grant CHECK widened to cardinality 1..17 and codes 1..17; `OperatorCapabilities`
limit 17): existing `AccountRestriction` (3, suspend/unsuspend), `SessionTerminate` (5, sign out),
new `ProfileReset` (12), `AccountDeletion` (13), `AccountRestore` (14), `ActionReverse` (15),
`LinkResend` (16), `ChildDeletion` (17). Console capabilities gain the same names (and
`AccountRestriction`, `SessionTerminate`); `DisputeResponse` and `ProviderControl` still have no store
capability (tracked).

Audit actions (audit and action-proof CHECKs widened to 1..25): existing `RestrictAccount` (9,
suspend), `TerminateSession` (11); new `Unsuspend` (18), `SignOutEverywhere` (19), `ResetProfile` (20),
`CloseAccount` (21), `RestoreAccount` (22), `ReverseAction` (23), `ResendLink` (24),
`DeleteChildAccount` (25), and codes for the console's existing actions so hosted can audit them:
`DisputeEvidence` (26), `ProviderPaused` (27), `ProviderResumed` (28), `ReviewApproved` (29),
`ReviewRejected` (30), `AssetHeld` (31), `AssetReleased` (32) (CHECKs widened to 1..32; existing
`Refund`, `GoodwillCredit`, `RevealEmail`, `TerminateSession` reused). The existing single-session revoke
and portrait hold/release (`revoke_account_session`, `AssetsPort::set_hold`) move under
`SessionTerminate` and `ProfileReset` and the same action model; hosted wires the revoke to
`revoke_sessions(RevokeScope::One)`; portrait hold stays unavailable on hosted (owner O2) and works in
the preview.

## 3. Action model (one for every action)

A POST `{operation, reason, code}` by a staff session with a live second step (re-send links needs no
code). The confirm step says each action uses up the current code.
1. **Replay first.** An `operator_action_proof` with this operation id, the same operator (through its
   session proof) and the same fingerprint (action, target, the request's inputs): consumed, its
   outcome is read from the audit row by `operation_id` and returned without a new code; unconsumed
   (expired or not), step 4 is replayed (idempotent) and then step 5. A different fingerprint or
   operator is `PayloadConflict`. Re-send links has no proof: it writes its audit row directly and
   replays through the audit's `operation_id`.
2. **Refusals before the code**: no capability; target is the operator's own account or holds a current
   grant (staff are changed only by the server command); more than 10 destructive actions (suspend,
   sign out, delete, child delete) by this operator in the last hour, counted from the audit inside the
   operator's staff lock (so parallel actions cannot both pass the limit).
3. **Code**: checked like the second step under the account's staff lock, counted toward the throttle
   and the lock, and it uses up the step (the next action needs the next code). On success an unconsumed
   action proof (fingerprint, 5-minute expiry) is stored.
4. **Effect** through its owner, idempotent by the same operation id (the account store's
   `claim_operation` receipts; finance and assets by their operation ids).
5. **Consume and audit** in one operator-store transaction: proof consumed, audit row (session-proof
   basis, target, outcome `Applied` or `Unknown`), reason in the reason store. A retry after a crash
   between 4 and 5 replays 4 (idempotent) and finishes 5; migration 0087 relaxes the proof's
   `consumed_at_ms` CHECK to `>= verified_at_ms` so a late retry can still consume it. An `Unknown`
   outcome is final once recorded: staff check the account and start a new operation (the page says
   so).

**Reasons** (decision 5): `accounts.operator_reason (operation_id PRIMARY KEY, target_account, text,
redacted_at_ms)`, written in step 4 (so an effect's row can refer to it) and keyed by the operation id
the audit row also carries;
the audit row's `reason` holds the fixed text "recorded in the reason store". Deleting an account
replaces every reason that targets it with `[redacted after deletion]`. Staff are told on each reason
field not to enter personal data. Staff-command audit rows (grant, revoke, enrolment) keep their
free-text reasons in the audit row itself: they target staff, not customers. Finance's refund reasons
are finance's to redact (tracked).

**Prerequisites (phase A)**: hosted `OperatorDirectory::{append_audit, audit}` over `operator_audit`
and the reason store; `AuditEntry` carries the staff caller's session basis and a typed
`OperatorAuditTarget` (not a string), and every console `AuditAction` maps to a store code (section 2);
a store read of recent audit across accounts; exact account lookup through
`LifecycleService::find_account` (not the recent-accounts list); an account detail that shows the
account part and says "billing data unavailable" when the finance reads are.

## 4. Suspension and where it is enforced

`accounts.account_suspension (suspension_id, account_id, operation_id UNIQUE, suspended_at_ms,
suspended_by, reason_ref (the operation id), ended_at_ms, ended_by, end_operation_id UNIQUE)`, one open
row per account; the operation ids make suspend and unsuspend idempotent. Suspend: open the row, revoke
every session (one account-store transaction). Enforced by the account store where sessions are
**created** (`create_session`, and `change_password`'s replacement session: covers every sign-in path and
`verify_email_and_set_password`), checked **before a closing account is reopened** on the three paths that
reopen, at **`session_by_digest`** (an existing session is refused at once) and in **`prove_session`**. That ends every web action, including starting spending, which needs a signed-in
session (the runtime's phone and seat path starts no funded session without a portal session; to confirm
in the build). Not covered (stated on the page, tracked): a table already running keeps its seated phones until
it ends, and finance's own standing is unchanged (owner F: `finance.payer.standing` would also stop a
running table's spending). Unsuspend ends the row; the user signs in again (revoked sessions do not come
back).

## 5. The actions

| Action | Capability | Effect | Reverse |
| --- | --- | --- | --- |
| Suspend / Unsuspend | `AccountRestriction` | section 4 | each other, bound to the suspension row (refused if a newer row exists) |
| Sign out everywhere and reset | `SessionTerminate` | revoke all sessions; mail a reset link (local passwords; the provider's reset with an identity provider); a Google-only account gets no link (stated); the confirm step shows the last email change date (a takeover may have changed the address) | none |
| Sign out one session | `SessionTerminate` | the existing revoke, now code-gated | none |
| Reset profile | `ProfileReset` | chosen parts: display name to none, email preferences to defaults; portraits held (existing hold) | none: portraits are released one by one on the Assets tab; a cleared name does not come back |
| Delete account | `AccountDeletion` | an operator variant of `LifecycleService::close`: the money `closure_blockers` (purchased balance, pending holds, open dispute; finance, another owner) checked before and re-checked at retention completion, the campaign blockers inside the close transaction, naming what is outstanding; records the request date and how identity was verified (reply from the email of record); campaign members are mailed as for a user's closure | Restore within the window |
| Restore account | `AccountRestore` | `reopen_account` inside the window, only at the account holder's verified request (date and method recorded); any sign-in in the window also reopens (existing) | none: Delete again, with the holder's request |
| Delete child account | `ChildDeletion` (admin only) | immediate closure and purge without the window (a new store path: `complete_closure` and `purge_closed` refuse before the window today), after a second confirmation; money blockers shown (refund handling for counsel) | none |
| Re-send link | `LinkResend` | verification (an account-id variant of the existing resend) or reset; throttled like the user's own | none |
| Reverse | `ActionReverse` + the inverse's capability | runs the inverse with its own reason and code, pinned to the exact state the original produced (section 13); refused if superseded | itself |

Lost for good and said on the confirm step: revoked sessions, emails already sent, cancelled transfer
proposals, a cleared display name.

## 6. Deletion scope and retention

"Delete account data": the account-row purge of research 7.5 (credentials, sessions, tokens, events,
email cleared with a keyed digest kept), reasons redacted, billing records kept pseudonymously. Story
memory, media and telemetry have no purge yet (privacy review finding 4; tracked on #2022): the page
says "account data". Retention completion re-checks the money blockers before purging (today it does
not; fixed in phase B). A request blocked by money past the 45-day California clock needs the extension
notice (staff step, tracked).

## 7. Suspension tombstone (decision 4)

When a suspended account is deleted, keep only `accounts.suspension_tombstone (email_digest,
suspended_at_ms, deleted_at_ms)`: the keyed email digest research 7.5 already keeps, the dates, no
reason, no account id, no name. Purpose: stop a banned person signing straight back up (abuse
prevention). GDPR: lawful basis legitimate interests (Art. 6(1)(f)) with a recorded balancing test;
data minimised to the digest and dates; retention 2 years (`suspension_record_days` in the account tunables, `content/portal.json`,
then purged by retention); disclosed in the privacy policy; found by email on an access request and erased on a
successful objection or erasure request. A sign-up whose address matches is not refused automatically:
it is created and flagged for staff review (no solely automated decision, Art. 22). Counsel confirms the
basis, period and wording (#2022).

## 8. Pages

Console account detail: an Actions panel with only the actions the operator's capabilities allow; each
opens a confirm step (what will happen, what will not come back, reason, 6-digit code). Banners for a
suspended or closing account (who, when; the reason from the reason store). The audit log gets
"Reverse" on reversible rows. A suspended user sees "This account is suspended. Contact support." on
sign-in.

## 9. Phases

**A**: section 3 prerequisites (hosted audit, reason store, mapping, exact lookup, degraded detail);
migration `0087_admin_controls.sql` (codes, suspension, reasons; registered in `df-hosted`
`database.rs` and the persistence test runtime); roles file; the action model; suspend / unsuspend;
sign out everywhere and reset; single-session revoke and portrait hold under the model; re-send links;
`Standing::Suspended` in the console.
**B**: reset profile; delete with the retention re-check; restore; child deletion; tombstone and the
sign-up flag.
**C**: reverse. **Unstick a table**: its own note (a new operator placement port; today's ports take a
member actor and cannot end a session in play): `planning/live-tables.md`, phase **D** (live tables: see,
restart, stop and close running tables).

## 10. Acceptance

Roles file validation and the "off" behaviour; each action refuses without capability, recent sign-in,
reason or code, on self or staff targets, and past the hourly cap; replay by operation id returns the
first outcome without a code; a crash between effect and audit finishes on retry; suspension refuses
sign-in on all three paths, existing sessions at once and the second step; reasons redacted on delete;
reverse refuses a superseded state; audit rows for each with session basis. Browser: each phase's
actions at 1280 and 375 px.

## 11. As built: phase A (2026-11-30)

Differences from the text above, after the critic review of the build:
- Suspension is checked by the customer service wherever a session is issued (password,
  provider, verify-and-set-password, Google) and before a closing account is reopened, and on
  every authenticated request; the store does not refuse the insert itself, so a session created
  in a race with a suspension is unusable at once rather than never created.
- The reason is kept with the action proof when the code is accepted (step 3), so an effect's rows
  can refer to it; re-send links keeps it with the audit row.
- A refused effect (for example "already suspended" from a stale page) is recorded with outcome
  `Refused`, which uses up the admission; its retry answers "refused before" and runs nothing.
- A retry of an admitted single-session revoke that finds the session already ended counts as
  applied (the first attempt ended it).
- The account page reads billing data optionally: when finance answers unavailable (hosted today)
  it shows the account part, the staff actions and "Billing data unavailable".
- An account's audit rows on its page need `AuditInspect`, like the audit log.

Known gaps, tracked: sign out everywhere is idempotent by nature, not by operation id (a retry
after a crash also ends sessions created since and mails the reset again); its confirm step does
not yet show the last email-change date or say what a Google-only account receives; the hourly
cap's lock is per process (each action still needs its own code step); two concurrent re-sends
under one operation id both send; the account page's audit rows come from the newest 100 across
all accounts; portrait hold on hosted uses up a code before answering unavailable.

## 12. As built: phase B (2026-11-30)

- Reset profile, delete, restore, child deletion and clearing a sign-up flag run through the
  phase A action model. Delete records the request date and how the holder was confirmed with
  the reason; child deletion needs a second confirmation and refuses while money is held (refund
  handling stays with counsel), then closes with no window and runs retention's close-out at once
  (`Finishing` when a step must wait for the next pass).
- Purging an account's data redacts every staff reason about it, writes the suspension record of a
  suspended account (the keyed digest of its verified address and two dates; its suspension and
  sign-up review rows go) and, at retention, expires records past `suspension_record_days`.
- A sign-up whose verified address matches a record is flagged at verification (the database
  clock dates the flag) and shown on its account page; staff clear it after review. Records are
  looked up by address for an access request (audited without the address) and erased on a
  successful objection or erasure request (audited with the reason; no code step, as the data
  subject asked).
- Retention asks the finance owner (`df_customer::MoneyHold`, connected after start) before closing
  out a due account; money that appeared during the window keeps it closing. Until a check is
  connected (finance starts after the account service) a due account also stays closing, logged,
  and the next pass asks again: nothing is deleted unchecked.
- The memory store keeps suspension records by address (it has no service key), never shown.
- Records are looked up by `POST` (the address stays out of URLs and logs); an address that does
  not parse is `Invalid`, never "no record". Erasure writes its audit row before deleting.
- A retried action never guesses: a delete retry that finds the account open again is Unknown
  (never closed twice), a restore retry is applied only if the account is now open, a child
  deletion retry that finds the data gone is applied. Each portrait a reset holds is its own
  assets-owner operation, across every page of portraits.
- Erasing or expiring a record also deletes the sign-up reviews it raised (migration 0089 grants
  the deletes purging needs).
- Known limits: an account kept closing by money past its window can neither sign in nor be
  restored, so its holder settles through support until the 45-day notice lands; a child deletion
  whose close-out is blocked by a campaign reports `DeletionFinishing` like a step that waits.
- For counsel: whether a child's account should leave a suspension record at all (section 7 has no
  exception), and whether lookups deserve their own audit code instead of sharing code 7.

Still open (tracked): the extension notice for a request blocked by money past 45 days; purge of
story memory, media and telemetry; reverse (phase C, section 13).

## 13. Phase C: reverse (design, 2026-11-30, revision 2 after a critic review)

Unstick a table is not in this phase: it needs its own note and an operator placement port
(section 9).

**What reverses.** `POST /app/api/admin/audit/{audit_id}/reverse {operation, reason, code}` on an
audit row whose outcome is `Applied` and whose target is an account. The target comes from the row,
never the request, and the self and staff refusals run on it. The reverse runs the inverse through
the section 3 model (its own operation, reason and code), pinned to the exact state the row produced;
anything else is refused as superseded (`Refusal::ReverseSuperseded`), nothing changed.

| Row | Inverse | Capability (plus `ActionReverse`) | Pinned to |
| --- | --- | --- | --- |
| Suspend (9) | unsuspend that suspension | `AccountRestriction` | the suspension whose operation id is the row's is still open |
| Unsuspend (18) | suspend again | `AccountRestriction` | none is open and the newest suspension's end operation is the row's |
| Delete account (21) | reopen | `AccountRestore` | the account is closing under the row's operation (`account.closing_operation_id`) |

The account row records the operation of a staff closure (`close_account` takes it; a holder's own
closure records none, so a delete row that found the account already closing cannot reverse it).
Reopening clears it. The pins are checked in the account store under the account row lock:
`suspend_account` takes the operation a re-suspend must follow, `reopen_account` the closing
operation it must find (`None` keeps today's sign-in behaviour). A suspended closing account is not
reopened (unsuspend first). Reopening cancels the scheduled deletions; campaign members are not
mailed about it (as when the holder signs in to reopen).

Not reversible: restore (the Delete action, with the holder's request, does that job), sign out
(sessions do not come back), reset profile (portraits are released one by one on the Assets tab, a
cleared name does not come back), child deletion, re-send links, and the console's finance and
review events (their owners' own reversals). Reversing a delete undoes a staff action without the
holder asking: if the delete honoured the holder's request, that request stands unfulfilled, and the
confirm step says so.

**Audit.** A reverse's row carries the inverse's own action code (the hourly cap counts a suspend
made by reversing; the row is itself reversible by the same table) and a new `reverses` column
naming the original row (indexed, not unique). A code 18 or 22 row with `reverses` set was made by
Reverse, not by staff's own unsuspend or a holder's restore request; every reader of those codes
checks it, and the console shows "reverses #N". Code 23 (`ReverseAction`) is retired: never
written, shown as "Other".

**Refusals and capability.** Before the code: the row is not `Applied`, not an account, or not a
reversible kind (`Refusal::NotReversible`); an `Applied` reverse of it exists
(`ReverseSuperseded`). The console checks `ActionReverse` and the inverse's capability, and
`begin_action` checks both again (the request carries the original audit id, which is in the
fingerprint). Two reverses of one row at once: the pins let only one effect apply; the other is
recorded refused.

**Console.** The audit log shows "Reverse" on rows that are `Applied`, of a reversible kind and not
reversed yet (a reverse is always newer than its row, so the page that lists a row lists its
reverse) when the operator holds both capabilities, and "reverses #N" on reverse rows. The button
opens a confirm step (what the inverse does, what will not come back, reason, code); the server
decides.

**As built (2026-11-30).** A reverse whose outcome is `Unknown` also counts as a reverse (it may
have applied; staff check the account), so the row is not offered again. The same reverse retried
under its own operation replays its first outcome; any other operation is refused before the code.
Known limits: a delete reverse retried after a crash between its reopening and its audit row ends
`Unknown` (the cleared closing operation cannot tell its own reopening from the holder's sign-in);
delete rows written before migration 0090 still show Reverse but are refused as superseded after
the code, as their closure recorded no operation. Tested end to end: reverse of a suspension and
of that reverse, of a delete, a second reverse refused before the code, the replay, a sign-out
not reversible, no `ActionReverse`; the pins at store level on both stores; the `reverses` column
on PostgreSQL. Not yet tested: the hourly cap counting a reverse suspend, and a grant with
`ActionReverse` but not the inverse's capability (no shipped role has that).

**Acceptance.** Each of the three reverses applies once; a second reverse of the same row is refused
before the code; each pin refuses a superseded state (unsuspended already, a newer suspension,
reopened, a holder's own closure); refused without `ActionReverse` or the inverse's capability;
replay by operation id; a reverse of a reverse; the hourly cap counts a reverse suspend. Browser: the
audit log's Reverse step at 1280 and 375 px.
