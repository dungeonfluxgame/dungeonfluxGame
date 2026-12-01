# Account app translation (i18n), slice 1

Owner request 2026-11-30: "make sure the site has structured logs, i18n and a11y support", then
"Yes, start i18n". Tracks #2022. Governs: `planning/c-df-locale-d01-decision.md` (keys, explicit
misses), `c-df-locale-d02-decision.md` (one resolved locale per output, exact supported set, a
disclosed fallback), `planning/coding-style.md`, `planning/client-architecture.md` (thin client).

## Today

The public site (`docs/`) is in English, Spanish, German and French. The account app translates
only the sign-in, sign-up, verification, reset and signed-out screens (`copy/auth_locale.rs`:
`Lang` and a closed `AuthText` table, `[English, Spanish, German, French]` per line, English the
source). The language comes from `?lang=` and is kept for the browser session; `copy::is_localized`
names the translated screens and every other page is marked `lang="en"`. About 960 lines of
user-facing text sit inline in the view code.

## Decision

Extend the account app's existing surface, not a second one: the same four languages, the same
`Lang`, and compile-time tables, so a missing translation is a build error and nothing is fetched
or can show a raw key. `df-locale` (runtime catalogs, for the game client) stays as it is; moving
the account app onto loaded catalogs is a later decision if translators need files.

- `copy::Tr([&str; 4])`: one line in the four languages, `Tr::get(lang)`. Lines with values are
  functions taking `lang` that `match` it, so every language must place every value.
- Per-area modules under `copy/` hold the lines (`shell`, `customer`, `campaign`, `problems`, ...).
  View functions take `lang: Lang` explicitly; no global or thread-local language.
- A screen joins `copy::is_localized` only once all of its text is converted, so a page is never
  half in one language. Until then it stays marked `lang="en"`, as today.
- Dates use the language's month names (`money::date_time` gains the language). Amounts stay
  `$10.00` (all prices are in US dollars).
- A language picker in the page footer, on every translated screen, sets the same `?lang=` choice
  (`Msg::LanguageChosen`, kept for the browser session). Its options are named in their own
  language, with `lang` set on each.
- Refusal and problem messages stay English in this slice, as one block marked `lang="en"`
  (heading, message and retry together), and are translated as their own step next; values from
  the server (adventure names, staff-entered reasons) are shown as given and marked with their
  language when known (the adventure catalog is English).

## Order

1. The `Tr` table and footer picker; the shell (top bar, navigation, menus, loading and failure
   pages, not-found) and problems.
2. Customer pages: dashboard, credit, funding, statements, play history, media, settings.
3. Campaign pages: overview, lobby, play, launcher, join, display pairing.
4. Staff pages and the operator console last (internal; English until then is acceptable).

## Not in this slice (tracked on #2022)

Emails, server-rendered pages (`df-portal` layout and the OAuth error page), the game client and
TV, adventure content, a per-account language preference saved on the server (D02's player
preference), right-to-left languages, plural rules beyond what the four languages need here.

## Acceptance

Each converted screen renders in all four languages with `<html lang>` set; tests check one
screen per area in a non-English language and that every `Tr` line is non-empty in all four; the
picker works at 1280 and 375 px and shows only on translated screens; no English left on a
converted screen except server values and the problem blocks, which are marked `lang="en"`.
