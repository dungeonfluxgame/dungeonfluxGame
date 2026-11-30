# Staff access: two-step sign-in, role presets and the Staff page

Slice note for the operator console's first hosted use. Governs: `planning/account-service-research.md`
sections 7.2 (session lifetimes) and 10 (operator capability, enrolment, lost device, seal keys, pages),
`planning/service-operations.md` "Recovery and operator access", `planning/support-inbox-research.md`
section 7, `planning/privacy-compliance-review.md` sections 6-7, `planning/legal-risk-review.md` sections
6-7 and its owner checklist, `planning/coding-style.md` ("Interface shape", "Swappable boundaries").
Tracks #2014. Revision 3 after two critic reviews.

## Owner decisions (2026-11-30)

1. Internal roles served now: **Support agent** and **Billing and finance**. Sales, operations, safety and
   staff administration are not built in this slice.
2. First slice: staff two-step sign-in and role presets.
3. Roles are **granted and revoked only by a server command**, never from a web page (section 10.1 kept).
   The website gets a read-only Staff page.
4. The business must be **US compliant**; section 8 says what this slice does and what is tracked.

Changes from research section 10.1, recorded here:
- No separate operator login page or cookie. Staff sign in on the one account site (LAUNCH D28) and pass a
  second step per sign-in session (D34), recorded in `accounts.operator_session_proof`.
- Showing the enrolment secret needs a **recent sign-in** (the session signed in within the 10-minute
  recent-authentication window of 7.2), not a password retype: hosted sign-in is at an identity provider or
  Google, where the portal holds no password.

## 1. Role presets and what each opens after this slice

`df_customer::operator_contract::StaffRole::{Support, Billing}` with `capabilities()`; the command expands
the role and the grant row stores capabilities, so a later preset change never rewrites a grant.

| Role | Capabilities | Opens on hosted after this slice |
| --- | --- | --- |
| `support` | `SupportInspect`, `GoodwillCredit`, `SessionInspect`, `SupportTriage` | Staff page |
| `billing` | `SupportInspect`, `Refund`, `AuditInspect` | the audit log, Staff page |

The summary, account search and account detail read the finance service's operator ports, which answer
`unavailable` on hosted today (owner F, `df-hosted/src/finance.rs`); they open once F wires those reads,
a prerequisite tracked separately. Goodwill credit and refunds stay refused on hosted until per-action
proofs exist (`operator_action_proof`, section 10.1: a recent sign-in plus a code on each money action),
the next slice. A new console capability `AuditInspect` (`df-account-app` `wire.rs`) maps from the store's
and is required by the audit route (`df-portal` `admin.rs`), so support no longer reads the audit log.
`SessionInspect` and `SupportTriage` have no console page yet.

Account detail returns the **masked** email unless the caller holds `EmailReveal` (neither preset does),
and a failed audit write refuses the view instead of being ignored.

## 2. Authenticator codes (TOTP) — built

`df_customer::totp`: RFC 6238 over HMAC-SHA1, 6 digits, 30 s step, one step of skew either way; a step at
or before `last_used_step` is refused, so every code works once (confirming enrolment uses up the current
step: the page says to wait for the next code before the first second step). 20-byte secret from the OS
generator, shown as base32 and an `otpauth://` URI; the client draws the QR from the URI. Tested against the
RFC 6238 SHA-1 vectors. Dependencies: `sha1 =0.11.0` (same digest as `hmac =0.13.0`).

## 3. Sealed secrets (port)

`df_customer::SecretSealer` (trait): `seal(account, generation, &TotpSecret) -> SealedOperatorSecret`
and `open(account, generation, &SealedOperatorSecret) -> Result<TotpSecret, SealError>`.
- Production adapter: ChaCha20-Poly1305 (`chacha20poly1305 =0.10.1`, added to the licence inventory).
  Stored `ciphertext` = 12-byte random nonce, then ciphertext, then tag. Associated data binds the account
  id, the MFA generation and the key id, so a sealed secret cannot be moved to another row or generation.
- Keys: `DF_PORTAL_OPERATOR_SEAL_KEYS` = `id:hex64[,id:hex64[,id:hex64]]`, current first (the inline-hex
  convention of `DF_CAMPAIGN_CODE_KEY`). Absent: staff access is off and every staff route answers
  `unavailable`; malformed: startup refuses. A secret sealed under a missing key id fails closed (re-enrol).
- A successful second step re-seals a secret whose key id is not the current one, so old keys retire.
- Fake: a fixed key, constructible only with the test fakes or the fake ports (the preview); hosted
  composition never builds it.

## 4. Service and store

`df_customer::OperatorService` gains the staff methods; the store does no code checking or unsealing.

| Service method | Rule |
| --- | --- |
| `begin_enrolment(account, reason)` (command) | seal a fresh secret; store `pending` with generation + 1; issue a 15-minute single-use ticket for that generation; audit `PrepareEnrolment`. Refused while the row is `active` at the account's current credential generation (use `reset`). |
| `reset_enrolment(account, reason)` (command) | row to `revoked`, generation + 1: every grant (whose `enrolment_generation` no longer matches) and every proof ends; audit `Revoke`. Then `begin_enrolment`. |
| `reveal_enrolment(token, caller)` | caller is the ticket's account, signed in within 10 minutes; ticket unexpired, unconsumed, its `enrolment_generation` equals the row's `generation`, row `pending`, its `credential_generation` equals the account's; returns the secret's base32 and URI. Repeatable until confirmed; throttled and audited. |
| `confirm_enrolment(token, caller, code)` | the same checks; code accepted; consume ticket, row `active`, `confirmed_at_ms`, `last_used_step`; audit `ConfirmEnrolment`. |
| `prove_session(account, session, code)` | under the row lock: account active, the row `active` at its generation and credential generation, the account's one current grant, code accepted for an unused step; insert a proof (`grant_id`, `grant_version`, generations; absolute 8 h, idle 15 min); re-seal if needed; audit `VerifyMfa`. |
| `session_grant(account, session, now)` | refused if the account has more than one current grant; the proof of this session is live only if: the `web_session` is unrevoked, unexpired and at the account's credential generation; the proof is unexpired, unrevoked and seen within 15 minutes; the MFA row is `active` with the proof's generations; the grant is current with the proof's `grant_version`. Returns the grant's capabilities and touches `last_seen_at_ms` (at most every minute). |
| `grant(account, role, days, reason)` (command) | revokes any current grant first (one current grant per account), then `Grant`; needs a confirmed enrolment (store rule). A new grant ends earlier proofs through `grant_version`. |
| `revoke(account, reason)` (command) | one `RevokeOperator` per current grant with its expected version. |
| `staff(now)` | accounts with a grant issued in the last 90 days: masked email, role (matching preset or "custom"), expiry, revoked, MFA state; at most 100 rows (the store's page limit). |

`OperatorStore` gains the matching storage methods over `0035_operator_access.sql` (no migration): the MFA
row is one per account, so a new enrolment is an UPDATE that raises `generation`. Postgres adapter in
`df-persistence::operator_store`; in-memory fake in `df_customer::fakes` (`test-fakes`). The 90-day TOTP
retirement of 10.1 is deferred and tracked.

Throttle (built durable, not in memory): 5 refused codes per account in 15 minutes answer `Throttled`.
The lock is durable too: failed codes are counted on the MFA row's audit (`VerifyMfa` refusals in
`operator_audit` over the last 24 hours); at the 20th the service calls `reset_enrolment` itself, which
ends grants and proofs, and only `staff reset` plus `staff enrol` recovers. Reveal and confirm attempts
count too.

Audit: enrolment, confirmation, second step, refusals, grant, revoke and reset are rows in
`accounts.operator_audit` (existing actions), plus the `df_observe` audit lines of section 9. Hosted
`OperatorDirectory::{append_audit, audit}` are wired to that table, with the session proof as the basis;
console page views are audited as `InspectAccount` / `InspectAudit` with a fixed reason text (the column
needs one: "account detail viewed", "audit log viewed"); actions carry the operator's reason. Reset is
audited as `Revoke` with the account as its target.

## 5. Server command (`df-portal-hosted staff ...`)

A subcommand of the hosted binary that builds only what it needs from the service's environment file:
the account store, operator store, sealer, mail sender and hosts (`StaffConfig::from_env`; no payment or
provider keys). Each run takes a fresh operation id and prints it with the receipt. Every command needs
`--reason` (1-500 characters).

- `staff enrol --email <e>` mails a single-use link (`MailPurpose::StaffEnrolment`, label
  `staff_enrolment`, to the account's own verified address; the token in the fragment, App link style).
- `staff reset --email <e>` (lost device, locked out, or credential change) then mails a new link.
- `staff grant --email <e> --role support|billing --days <1-30>`.
- `staff revoke --email <e>`.
- `staff list`.

## 6. Routes (portal, JSON, CSRF and origin guards on every POST)

| Route | Does |
| --- | --- |
| `POST /app/api/staff/enrolment` `{token}` | reveal (section 4) |
| `POST /app/api/staff/enrolment/confirm` `{token, code}` | confirm |
| `POST /app/api/staff/second-step` `{code}` | prove this session |
| `GET /app/api/staff` | the Staff page rows, for any operator with a live proof |

`OperatorDirectory::grant(account)` becomes `grant(account, session)`, answering from `session_grant`.

## 7. Pages (df-account-app)

- **Staff two-step** (replaces "Operator access is not available yet"): 6-digit code field
  (`inputmode="numeric"`, `autocomplete="one-time-code"`), "Continue", throttle and lock messages, and a
  lost-device line ("Ask the account owner to reset your authenticator").
- **Set up two-step** (`/app/staff/enrol#token=...`, the token removed from the address like other
  links): when the sign-in is older than 10 minutes, "Sign in again, then open the link in the email
  again" (the link stays valid for its 15 minutes); then the QR, the base32
  secret with copy, and the first-code field; then "Done. Use the next code to sign in."
- **Staff** (console nav, read-only): role, what it allows in words, expiry, two-step status; masked emails.

## 8. US compliance

This slice (consistent with FTC reasonable-security enforcement and state data-security laws; whether the
FTC Safeguards Rule applies to a prepaid-credit service is for counsel): two-step sign-in for every staff
session; least-privilege role presets; grants that expire within 30 days and one current grant per person;
a reason on every grant, revoke and reset; staff actions and page views in the append-only audit; masked
customer emails unless `EmailReveal`; no secret, code or token in logs; money actions held until per-action proofs exist.

Tracked in one issue, each item "verify with counsel" unless product-only: state privacy rights intake
(access, delete, correct; 45-day clock; identity check) and a "Do Not Sell or Share" / Global Privacy
Control statement; CAN-SPAM (unsubscribe and postal address in marketing mail, accurate sender); DMCA
designated agent and takedown/counter-notice; prepaid credit, money transmission, credit expiry, dormancy
and unclaimed property; sales tax on digital services (with the accountant); COPPA actual-knowledge
process; personal-data breach runbook and state notice duties; ROSCA and state auto-renewal rules before any
auto-reload; OFAC screening through the processor; financial-record retention versus erasure; WCAG 2.2 AA
review; published legal entity name and address; staff offboarding and periodic access review; audit-log
retention period; two-step sign-in on processor, database, cloud and server admin accounts; per-action
proofs and the 90-day authenticator retirement (product).

## 9. Observability

Audit lines `staff.enrolment_begun|enrolment_revealed|enrolled|second_step|second_step_refused|locked|granted|revoked|reset`,
each with the operator's account hash, outcome and correlation; never a code, secret, token or full email.

## 10. Preview and acceptance

Preview (example only): `ops@example.test` is enrolled with a fixed test secret and holds one grant with
every console capability (the Staff page shows "custom"; no proof, so the second step shows); `new-staff@example.test` has a pending enrolment whose link is in the
dev outbox and printed at startup. A loopback-only, example-only `GET /preview/staff-code?email=` answers
the current code for a seeded staff account (the preview control's rules: `DF_PREVIEW_PLACEMENT`-style
switch, no `Origin`), so an evaluator can complete the steps.

Acceptance: RFC vectors; a code never accepted twice; one step of skew only; ticket single use, 15-minute
expiry and generation-bound (an older ticket never reveals a newer secret); reveal needs a recent sign-in;
grant refused without confirmed enrolment; one current grant; second step per session; idle 15 min and
absolute 8 h; sign-out, password change, revoke, reset and a new grant each end the proof; console routes
refuse without a proof; throttle and 24-hour lock; sealing binds account and generation and a missing key
fails closed; the command refuses without a reason; audit rows for each event. Browser: enrolment with a
QR, the second step, the Staff page and (in the preview, whose finance fake answers) the console, at
1280 px and 375 px; on hosted only the audit log and the Staff page open until F's reads exist.

## 11. Built (2026-11-30) and what is left

Built in four commits on `phone-client` (#2014): sections 1-7 and 10, with these differences from the
text above.
- The staff command reads the service's whole environment (`Config::from_env`), not a narrow
  `StaffConfig`; on the server the environment file has every key, so this only matters for running it
  elsewhere.
- Both refusal limits are durable (counted from `operator_audit`), not one in memory.
- The staff list holds at most 100 rows (the store's page limit).

Left, tracked: hosted `OperatorDirectory::{append_audit, audit}` still answer unavailable (owner B); the
console's audit actions (`wire::AuditAction`) and the store's (`OperatorAuditAction`) need one mapping
before that is wired. Per-action proofs for refunds and goodwill credit. The 90-day authenticator
retirement. A narrow `StaffConfig` for the command.

