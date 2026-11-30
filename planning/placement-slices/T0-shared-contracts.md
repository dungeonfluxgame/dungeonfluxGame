# T0: shared table-link contracts

Slice note for `planning/hosted-placement.md` (T0; 2.2, 2.3, 2.7, 3.1-3.3, 3.5, 9, 13) and `in-host-runner.md` A13/S5. Pure library code in
`crates/df-campaign/src/table_link/{token,descriptor,callback,status}.rs`; no I/O, no wall clock (a `Clock` is passed in). Customer sees nothing.
Section 13 lists no finding for T0; the decisions below close the gaps T0 found while freezing the names.

## Decisions

1. **Keys are derived, not stored.** `KeyRoot` (portal only) derives `link_key(session, link_generation)`, `control_key`, `edge_token` and
   `callback_token` (per placement and generation) by HKDF-SHA-256 written over the workspace's `hmac`/`sha2` (one 32-byte block; no new
   crate). Each input is a length-prefixed label, the identity and the generation, so the five secrets are independent: none is a function of
   another, and a token is not a MAC under a different derived key.
2. **New dependencies: `zeroize` only** (already in `Cargo.lock`). `serde` becomes non-optional in `df-campaign` (the `routes` feature no
   longer names it) because the descriptor is serde. Constant-time comparison is `hmac::verify_slice` for MACs and a small XOR fold for
   secret equality, so `subtle` is not added.
3. **Secrets** are `Zeroizing` newtypes (`LinkKey`, `ControlKey`, `EdgeToken`, `CallbackToken`, `KeyRoot`, `SecretText`, `LinkToken`): no
   `Clone` (a copy is `duplicate()`), `Debug` prints the type and "redacted". `StartDescriptor`'s `Debug` prints field names only. Error
   types carry a closed cause and never any part of the input (serde's message is dropped on purpose; it can echo a value).
4. **Token grammar is enforced both ways.** A non-join role has epoch `0`; a seat grant names its member; no other role does. `mint`
   refuses otherwise and `verify` reads the same rule as `Malformed`. Numbers must be canonical decimal. Check order after parsing: MAC,
   session, generation, role, join epoch, expiry (`now_s >= expires_s` refuses), spent nonce. The token keeps seconds (`expires_s`) because
   the frozen text says so; everything new is `_ms`. Default lifetimes are `LinkRole::default_lifetime_s` (5 min, 12 h, 2 h, 10 min, 60 s).
5. **Spent nonces** are a trait (`SpentNonces`), implemented by H3 over the campaign root; T0 does not persist.
6. **Control HMAC** input is `method 0x00 path 0x00 SHA-256(body) ts(8 bytes BE) nonce(16 bytes)`. The design text lists the same fields
   without separators; the separators and fixed widths remove ambiguity, and this is the frozen form. Skew is 30 s either way; the nonce is
   recorded only after the MAC verified (an unauthenticated caller cannot fill the cache); a full cache of live nonces refuses new ones
   (`CacheFull`) and entries leave when `ts + 30 s` passes.
7. **Heartbeat answer** is a `SealedAnswer {body, mac}`: the MAC covers a domain tag, the report's nonce and the exact body text, so no
   canonical-JSON rule is needed, and an answer to another report fails as `BadMac`. Freshness (`issued_at_ms` inside `claim_retry_window`)
   is `HeartbeatAnswer::is_fresh`; the member lease and the "equal revision accepted, replay not" rule stay with the host (H3).
8. **Descriptor** carries `version = 1` (a field added later is a version bump, since unknown fields are refused). Checks in `from_frame`:
   64 KiB, schema, version, `--expect-placement` equality, `public_origin` shape (`http|https://host[:port]`, nothing after; scheme policy
   is H1's), `max_seats > 0`, `trace_parent` at most 128 characters, `providers` at most 8 KiB serialized, a key for every chosen provider.
   `DescriptorError::exit` gives `ProviderKeyMissing` or `DescriptorRejected`.
9. **Names the design left open (proposed here, frozen with T0; a change is a coordinated edit):**
   - `CreditSignal {ok, low, spent}` (A7: `spent` pauses with cause `Credit`, `low` warns).
   - `DescriptorLimits {max_pending_admissions, member_lease_ms, claim_retry_window_ms, heartbeat_interval_ms, lease_safety_margin_ms}`: the
     section 9 config keys the host enforces.
   - `ProviderGrant {selection: [{capability, provider, model}], keys: [{provider, key}]}`; K1/K2 may extend it (version bump).
   - `EndCause {completed, manager_ended, abandoned, drained, faulted}`, `PauseCause` (A7's five), `StartPhase {idle, pending, starting,
     active}`, `Presence {tv_connected, phones}`, `DrainIntent {end, cancel, restart, idle}` (6.5; `abandon` has no host drain).
   - `GrantState` is tagged `none|granted|activated|aborted` with the grant's `OperationId`; `HeadSession {session, phase, cause}`.
10. **Not in T0:** the bodies of the lifecycle calls (`start_requested`, `ended`, `dispatch_*`, `usage`; the runner's outbox, S3/S5), the
    portal-side bearer and peer-credential check (A1), spent-nonce and display issuance storage (H3), and the byte-for-byte JSON of
    `StatusReport` fields S5 may still need (`start_phase`, `EndCause`): S5 extends them with a version note here.

## Acceptance map (all in `table_link/tests.rs`)

| Criterion | Tests |
| --- | --- |
| token round trip on a controlled clock | `every_role_round_trips_on_a_controlled_clock`, `a_token_is_good_until_its_expiry_second_and_not_at_it` |
| every refusal | `each_refusal_names_its_cause`, `the_mac_is_checked_before_anything_the_token_claims`, `changing_any_signed_field_or_the_key_breaks_the_mac`, `malformed_text_is_refused_without_a_signature_check`, `a_seat_grant_needs_its_member_and_no_other_role_has_one`, `a_new_join_epoch_leaves_the_tv_and_seated_phones_alone` |
| `deny_unknown_fields` | `a_descriptor_refuses_unknown_fields_at_every_level`, `a_status_report_round_trips_and_refuses_unknown_fields`, `heartbeat_reports_and_calls_are_closed_vocabularies`, `an_answer_with_an_unknown_field_is_not_a_heartbeat_answer` |
| no `Debug` of secrets | `no_debug_output_carries_a_secret`, `a_descriptor_debug_prints_field_names_only`, `a_refused_descriptor_maps_to_its_start_exit_and_says_nothing_of_the_frame` |
| `StartExit` | `start_exits_use_codes_64_to_73_in_the_documented_order`, `a_refused_descriptor_maps_to_its_start_exit_...` |
| control HMAC | `a_signed_control_request_verifies_once`, `the_mac_covers_method_path_body_time_and_nonce`, `skew_is_thirty_seconds_either_way`, `the_nonce_cache_forgets_with_the_window_and_is_bounded`, `malformed_authorizations_are_refused`, `a_sealed_heartbeat_answer_opens_only_for_its_report` |
| derived-secret independence | `derived_secrets_are_distinct_deterministic_and_bound_to_their_inputs` |

Gaps: the canary test against a started host (H1) and the host's use of every refusal (H3) are theirs. `Zeroizing` wipes the owned
buffers; serde_json's intermediate output buffer when the placer serializes the frame is wiped only through `to_frame`'s `Zeroizing<Vec<u8>>`.

## Round 2 decisions (Sol round 1)

- **Heartbeat body is a secret**: `SealedAnswer.body` is `SecretText`; sealing writes into a `SecretBuffer` (wiped on growth); `Debug` of the envelope prints field names only; no `Clone`.
- **Strict decoding**: `GrantState::None {}`, `RunState::AwaitingClaim {}` and `Preparing {}` are struct variants, so unknown fields are refused on every tagged variant.
- **Replay**: the nonce cache never reads the wall clock for expiry. It keeps a monotone estimate of now (highest admitted timestamp plus injected monotonic time); a request more than 30 s behind it is `Stale`. A wall-clock step back cannot revive an evicted request.
- **Providers (5.1)**: text must be chosen and keyed (exit 65); an unkeyed other medium is unavailable, not a refusal (`key_for`); duplicates refuse the frame (`ProviderConflict`).
- **Readiness**: `Ended` matches `Ended` only for `End` and `Abandoned`; `StartAborted` never matches. An unclaimed table is never ready.
- **Symmetry**: `to_frame` runs the reader's checks (version, origin, providers, size); the origin rule is exact (labels, port 1 to 65535).
- **No third-party type**: `to_frame` returns `SecretBuffer`.

## Round 3 decisions (Sol round 2)

- **Replay estimate** is anchored at the receiver's time capped at the request's timestamp, so a request signed up to 30 s ahead never makes one signed for now `Stale`. Entries are dropped only when that estimate says they are older than the skew. Cost, stated and tested: after a wall-clock step back of more than the skew, requests signed for the rolled-back time are `Stale` until monotonic time catches up (the heartbeat retries); this is what keeps an evicted request from being revived.
- **Readiness** is `RunState::is_ready_for`, false for `AwaitingClaim` and every `Ended`; `matches_terminal` is the end reconciliation (`End`, `Abandoned`).
- **Room code** in `StatusReport` is a `SecretText`; the report has no `Clone`.
- **Inbound heartbeat**: the body travels as hex and decodes from the borrowed input straight into a wiped `SecretBuffer`; no unescaped scratch copy exists. The provider keys inside the body are read from that buffer by `serde_json::from_slice`, whose strings are hex or token text without escapes.
- **Origins**: IPv4-shaped hosts must be valid IPv4; labels at most 63 bytes, host at most 253.
- **Limits** are enforced by a size-limited writer while serializing (`SecretBuffer::with_limit`).

## Round 4 decisions (Sol round 3)

- **Replay estimate converges.** It is also capped at the receiver's wall time plus what is left of the skew since the last admission (and re-anchored at the capped value), so after a wall-clock step back of any size, traffic recovers within the skew window of the last admission (tested at steps of 10, 31, 81 and 3600 s with 120 s advance on both clocks). Limit, stated: a step back larger than the skew can make a request that has already aged out of the cache look fresh again, because it is then indistinguishable from one signed for the corrected time.
- **Inbound heartbeat.** `SealedAnswer` is read only by `from_slice`, which refuses any backslash before parsing; the typed refusal carries none of the input; the private wire body type rejects non-borrowed text without echoing it.
- **Debug.** `HeartbeatAnswer` prints revisions and counts; `SafetyProfile` prints counts.
- **Origins** follow the WHATWG "ends in a number" rule: a last label of digits or `0x` plus hex digits must be an exact dotted-decimal IPv4.
