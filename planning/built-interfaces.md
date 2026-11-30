# Built interfaces

Owner, 2026-11-29: "make sure to create documentation for these interfaces as you create them so later
code knows it exists". This is the index of interfaces that exist in the code today: public types,
traits, functions, routes, CLI verbs, cargo features, config keys, log/event names and file formats
other code is meant to use. `planning/subsystem-interfaces.md` holds the planned contracts; this file
holds what is built. Before adding a type, route, verb or helper, search here and in the code
(AGENTS.md, "Read the code before you write it"), and extend what exists.

Rules:
- **What is listed.** Every published item: anything made visible for use outside its own module
  (a `pub` or `pub(crate)` type, trait, function, constant or static meant for other modules or
  crates, a route, CLI verb, cargo feature, config key, event or log name, or file format), whether or
  not a caller exists yet. A member of a listed parent (field, method, enum variant, associated type or
  constant) is named in its parent's entry instead of getting its own, and so is every other public
  path the item can be imported from: a `pub use` re-export in the same or another crate, under the same
  or another name, with its build condition if it has one (`df_portal::OriginRefusal` (native only);
  `AudioQueue` (wasm only)). A condition inherited from the enclosing module or crate counts too. An item, member or re-export that exists only under a build condition (a target or a
  cargo feature) says so where it is named: `type (native only)`, `module (dev-surfaces)`,
  `connect_browser (wasm only)`. Private helpers are not listed.
- **Where the contract lives.** Where the item is declared: rustdoc on a Rust item or member; a
  comment beside a cargo feature in `Cargo.toml`; the comment on the declaration in its `.proto` file
  for a generated RPC service, method or message, whose entry also names the generated Rust items
  callers use (the client method and the server trait method, e.g. `ActionServiceClient::submit_machine_intent`
  and `ActionService::submit_machine_intent`); the usage text of a CLI verb; the doc comment or
  schema where a route, config key, event or log name (kind `event`), or file format is declared. This
  index only says that the item exists, where, and what it is for; it never restates the contract.
- **When it changes.** Adding, removing, renaming or moving a published item, member or re-export,
  changing the builds it exists in, or changing what it is for, updates the index in the same commit. A change to the contract alone needs no index
  edit when the item already has its entry; an item found without one gets its entry in that change. Removing a member or a re-export removes only that name from the item's entry; removing a parent deletes its
  entry and corrects any planning text that describes it as built (planned contracts stay). An entry's
  path is where the item is declared; moving the declaration updates the path. A member has no path of
  its own, so moving only a member (an impl block, say) needs no index edit.
- **Who edits.** Workers write entry text in their handoff report; the coordinator, who integrates
  changes one at a time, applies it here, so two workers never edit this file at once. Callers are not
  listed; find them with `rg`. Entries go under the owning crate, newest last.

Entry format:

```
  feature, config, event, file format; name any other kind plainly). What it is for in one line. Members: `field`, `method`, `Variant`,
  `AssocType`. Also importable as: `other_crate::Name` (native only), `Alias` (wasm only). Added: #issue, date.
```

## df-hosted

- **`database::MIGRATIONS`** (`crates/df-hosted/src/database.rs`) — `pub(crate)` const `&[(i32, &str)]`: the ordered hosted migration registry `apply` runs. Visible to crate tests so the fresh-database regression compares each ledger with the files its own registry owns. Entry 64 (`0064_hosted_authority_demo_guard.sql`) added: #1952.
- **`DF_CUSTOMER_PRICES` / `Config::customer_prices`** (`crates/df-hosted/src/config.rs`) - config. The customer price catalog, chosen on its own (default `customer-prices.json` beside the portal config named by `DF_PORTAL_CONFIG`, default `content/portal.json`). Added: #1952.
- **`database::migrate(&mut Connection) -> Result<(), DatabaseError>`** (`crates/df-hosted/src/database.rs`) — fn, test builds only (`#[cfg(test)]`): applies the hosted migrations and publishes the customer prices from `finance::DEFAULT_CUSTOMER_PRICES`, a path relative to the working directory. Production startup does not call it.
- **`database::migrate_with_prices(&mut Connection, &Path) -> Result<(), DatabaseError>`** (`crates/df-hosted/src/database.rs`) — `pub(crate)` fn: applies the hosted migrations, then publishes the customer prices read from the given path (`Config::customer_prices`). A price failure is audited and returned as `DatabaseError::Connect`. Used by hosted startup and the test fixtures.
- **`finance::publish_customer_prices(&mut tokio_postgres::Client, &Path) -> PortResult<()>`** (`crates/df-hosted/src/finance.rs`) — `pub(crate)` async fn: reads the customer price file at the caller-provided path on a blocking thread and publishes its price version. The path is always the caller's (`Config::customer_prices`), never chosen here. Callers: hosted startup (`runtime.rs`) and `database::migrate_with_prices`. An unreadable file is `PortError::Unavailable`; a parse or publish failure returns that step's port error.
- **`finance::DEFAULT_CUSTOMER_PRICES`** (`crates/df-hosted/src/finance.rs`) — `pub(crate)` const `&str`, test builds only (`#[cfg(test)]`): the customer price file `database::migrate` reads, relative to the working directory. Added: #1952.

## df-persistence

- **`0052_imagery_authority_evidence.sql`** (`crates/df-persistence/migrations/0052_imagery_authority_evidence.sql`) — file format. Its `df_local_demo` grants (`USAGE`, and `SELECT, UPDATE(active)` on `grants`) apply only when `df_local_demo.grants` exists at apply time, so a fresh hosted database migrates to head without the demo schema. Also importable as: `IMAGERY_AUTHORITY_EVIDENCE_MIGRATION_SQL` (`crates/df-persistence/src/imagery_identity.rs`, native only). Added: #1952, 2026-11-29.
- **`df_persistence::account_store::account_migrations() -> &'static [(i32, &'static str)]`** (`crates/df-persistence/src/account_store/pool.rs`, re-exported from `account_store`; native only) — fn: the account store's ordered `(number, sql)` migrations, exported for tests of the hosting stack. Added: #1952, 2026-11-29.
- **`df_persistence::media_catalog::media_ledger_migrations() -> &'static [(i32, &'static str)]`** (`crates/df-persistence/src/media_catalog.rs`) and **`df_persistence::imagery_migrations::imagery_ledger_migrations() -> &'static [(i32, &'static str)]`** (`crates/df-persistence/src/imagery_migrations.rs`) — fns, native only: the media and imagery ledgers' ordered `(number, sql)` migrations, exported (with `account_store::account_migrations`) so hosting-stack tests can check which file each ledger owns. Added: #1952.
- **`0064_hosted_authority_demo_guard.sql`** (`crates/df-persistence/migrations/0064_hosted_authority_demo_guard.sql`) — file format, hosted ledger entry 64: replaces `imagery.lock_hosted_authority_evidence` so a database without `df_local_demo.grants`, or whose definer lacks the privileges that lookup needs, answers 0 (unproven) instead of raising. The file's header comment is the contract. Added: #1952.

## Development tooling

- **`development/scripts/check-version-compatibility.sh <base-commit> [<head-commit>]`** — CLI verb: the migration immutability gate CI runs (`.github/workflows/version-compatibility.yml`). Fails when a published migration below any `migrations/` directory of the base commit is changed or removed, or when a tree entry under a `migrations` component is not a mode 100644 file with an allowed path; holds the one recorded exception (the #1952 edit to 0052). Exit codes and rules are in its usage text. Added: #1952 (all migration directories, path and mode rules, recorded exception).
- **`development/scripts/test-check-version-compatibility.sh`** — CLI verb, no arguments: the gate's regression runner; builds scratch repositories under `artifacts/tmp/` and prints one PASS or FAIL line per case. CI runs it before the gate. Added: #1952.
