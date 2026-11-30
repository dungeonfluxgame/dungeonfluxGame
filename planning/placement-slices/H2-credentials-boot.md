# H2: host credentials and boot module

Slice note for `planning/hosted-placement.md` (H2 row of section 8; 4.2, 5.1, 8.1, 9, 13 finding 15) after `H1-host-production-start.md`.
Files: `df-table-host/src/{text,locate/scan,speech/provider,music/backend,services/routes}.rs` (the key reads), a new
`credentials.rs` and `release.rs`, `guard.rs` and `player.rs` (the origin), `playground/{package,files}.rs` and `playground.rs`
(the boot module), `assets/playground/{index.html,boot.js,release_assets.json}`, `development/{playground.sh,release-page.py}`,
and `df-playground/src/path.rs` (one constant). Customer sees nothing; it is the prerequisite of the production TV page (H3).

## What H2 delivers

1. **No env key in production; keys from the descriptor, in zeroizing types.** `credentials::HostCredentials::from_grant` copies the
   descriptor's `providers.keys` into `SecretText`s (T0's zeroizing, `Debug`-redacted, no `Clone`); `credentials::install` holds them
   for the life of the host (the guard removes them on drop, and only if they are still the installed ones); every supplier site asks
   `credentials::key(ProviderCapability)`, which hands back a `Zeroizing` copy for one call. The sites: the Responses text backend
   (`text.rs`, whose route key is now a `RouteKey` over `Arc<Zeroizing<String>>`), the scan supplier (`locate/scan.rs`, the `image`
   capability's key), the speech adapter (`speech/provider.rs`, `voice`) and the music composer (`music/backend.rs`, `music`). In the
   production build (no `dev-surfaces`) `credentials::key` has no environment branch at all, so no key variable is read; the
   development build reads its variables only when nothing is installed. The production text backend is the Responses API only (no
   Codex executable, 5.1). Installed credentials answer alone: a capability the descriptor did not key has no key.
2. **Host header = `public_origin`.** `Audience::Table` accepts a request only when its `Host` (and `Origin`, for a change) is the
   origin's authority, written with or without the scheme's default port, on whichever address the edge connects. A placed host's
   player listener is `with_public_origin(descriptor.public_origin)`, so its announced links, `state.player_links()` and therefore the
   join link and its QR code are `public_origin + /play`, with no path prefix. `media_links.rs` signs relative media names (no host is
   ever written) and `seat/room.rs` builds its join link from `player_links`, so neither needed a change; `df-playground`'s
   `app/seat.rs` reads only the page's own query, so it needed none either.
3. **An external boot module.** `assets/playground/boot.js` holds what the page's inline module held; `index.html` has one
   `<script type="module" src="/playground/boot.js">` and no inline script, so it loads under `script-src 'self'
   'wasm-unsafe-eval'` (4.2). The package loader's page check is now: the page has exactly one script a browser runs, a module with
   that `src`, and no inline script; and the boot module (a new `boot` role, a `files` entry) imports the loader and runs it, by the
   same statement-level reading the inline module had (`script::module_runs`, which `page_runs` became). `GET /playground/boot.js` is
   served on both listeners: the verified file of the `boot` role in production, `assets/playground/boot.js` in development. The
   release build rewrites the loader name in `boot.js` (not the page) and strips its development-only block.
4. **Assets served only on a `release.json` digest match; one verification path (finding 15).**
   *Decision:* `release.json` does **not** replace or duplicate the package loader. The existing loader remains the only reader of the
   client files (it checks every file's size and digest against `manifest.json` and holds only the verified bytes). `release.json`
   is the release's own, separate statement, read by the portal too, and the host checks the **verified package** against it before it
   serves or binds anything: the `boot` and `pkg` entries must be exactly the boot module, the loader and the WebAssembly module,
   each by the digest the loader computed from the bytes it holds, and `assets_digest` must be the digest of those entries (SHA-256
   over `<id> NUL <path> NUL <sha256> LF`, ordered by id then path). A package whose manifest was swapped together with its files is
   refused because `release.json` is a second, independent statement. A refusal (package or release) is exit 72 `PackInvalid`.
   The host reports `release.json`'s `revision` and the digest it computed as `StatusReport.revision` and `assets_digest`; the
   catalog digest stays empty until S5. `--release FILE` is a required argument of a placed start.

## 8.1: TV audio, where it falls to H2

The unlock and recovery of browsers that refuse playback without a gesture (`df-playground/src/audio.rs`) is split:

- **H2 (this slice):** the boot module starts the client and nothing else; it starts no audio and assumes none can play. A boot
  failure leaves the visible "could not load, reference" text, so a TV that fails to boot says so rather than staying black.
- **H3 / runner S2 (not here):** the `/tv` page must open on a visible "start sound" gesture surface drawn by the client before the
  first scene, and `audio.rs`'s `music_blocked` is its recovery signal (a blocked start leaves the gate up; a click starts the music
  and every held cue). That is client and playout work over the display surface H3 builds; H2 supplies no such surface.
- **S1:** the fresh-profile TV start with an audible first scene is heard on a real TV browser.

## Section 13, H2 findings

- **#15 (two production asset verification paths):** decided above: one loader, `release.json` pins it.
- **#3 / #14 (first-use names):** the names H2 introduces are indexed in `planning/built-interfaces.md`.

## Acceptance map

| Criterion | Tests |
| --- | --- |
| no env key read in production; keys only from the descriptor, zeroizing | `credentials_tests::{a_descriptor_gives_a_key_to_each_capability_it_chose_and_keyed_and_to_no_other, installed_credentials_answer_for_the_host_and_are_removed_when_it_stops, a_host_that_stopped_does_not_remove_the_credentials_of_the_one_that_replaced_it, the_debug_of_credentials_names_the_keyed_capabilities_and_no_key}` (the production build asserts no key after the host stops, whatever the environment holds); `placed_start::a_placed_host_starts_from_its_frame_reports_not_ready_and_leaks_no_canary` (the running host holds the descriptor's key and no secret reaches any output); by construction the production build has no environment branch in `credentials::key` |
| Host header = `public_origin` | `placed_start` (the origin's host is served; the connected address and another host are not), `guard` unit tests of `Audience::Table` in `guard_tests` |
| external boot module, no inline script | `package_tests::{the_page_must_load_the_boot_module_and_carry_no_script_of_its_own, the_boot_module_must_import_the_loader_and_run_it, what_a_comment_or_an_unreachable_branch_says_does_not_count, a_boot_module_that_points_the_loader_elsewhere_is_refused}`; `production_surface` (the served page has no script of its own and `/playground/boot.js` imports the package's loader); `placed_start` (`/playground/boot.js` is served) |
| assets served only on a `release.json` digest match | `placed_start::a_client_that_is_not_its_release_exits_72_and_listens_nowhere` (no file, a wrong digest, a wrong assets digest, an extra entry, a malformed file, a changed boot module, no package: each exits 72 and binds nothing), `release_tests` |

## Gaps, for the coordinator

- **Provider libraries keep their own copies.** `df-providers`/`df-imagery` take the key as `&str`/`String` and hold it for their
  request; H2 wipes what the host holds, not what those libraries copy. The canary proof across crashes is S1's.
- **Models and providers still come from the environment** (`DF_TEXT_IDENTITY_MODEL`, backend names): they are not secret and K2's
  `Hosted{provider, model}` replaces them; the descriptor's `selection` is read for keys only.
- **Images (`imagegen`) read no key here**; K2 owns the hosted image provider and its key.
- **No producer of `release.json` yet.** The format and digest are fixed and tested; writing it is the release build's (E1); the
  test support writes one the same way. The package build (`playground.sh build --release`) now lists `boot.js` and its role.
- **The CSP itself and a real-browser boot under it** are E1's and S1's gates (4.2): H2 makes the page satisfy it.
- **TV audio gesture surface** is H3's (see 8.1 above).
- **The `/tv` route** does not exist yet (H3).
