//! The app's stylesheet follows the public site: the same tokens, the same two typefaces, and no
//! screen file that restates a token's value as a literal (coding style 10).

const SITE: &str = include_str!("../../../docs/styles.css");

#[test]
fn native_oauth_forms_keep_the_origin_header_without_referring_account_paths() {
    let shell = include_str!("../web/index.html");
    assert!(shell.contains("<meta name=\"referrer\" content=\"strict-origin\">"));
    assert!(!shell.contains("<meta name=\"referrer\" content=\"no-referrer\">"));
}
const BASE: &str = include_str!("../web/css/base.css");
const PARTIALS: [(&str, &str); 3] = [
    ("customer.css", include_str!("../web/css/customer.css")),
    ("campaign.css", include_str!("../web/css/campaign.css")),
    ("admin.css", include_str!("../web/css/admin.css")),
];

/// The value of `--name` in the first `:root` block of `css`.
fn token(css: &str, name: &str) -> Option<String> {
    let root = css.split(":root {").nth(1)?;
    let block = root.split('}').next()?;
    let declaration = block
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(&format!("{name}:")))?;
    // `--x: value;` or several declarations on one line (the site writes them on separate lines).
    let value = declaration.split_once(':')?.1.split(';').next()?;
    Some(value.trim().to_owned())
}

const SHARED_TOKENS: [&str; 11] = [
    "--soot",
    "--black",
    "--smoke",
    "--smoke-2",
    "--ash",
    "--parchment",
    "--tallow",
    "--lantern",
    "--lantern-deep",
    "--tide",
    "--tide-dim",
];

#[test]
fn the_app_uses_the_public_sites_colour_tokens_unchanged() {
    for name in SHARED_TOKENS {
        let site = token(SITE, name);
        assert!(site.is_some(), "{name} is missing from docs/styles.css");
        assert_eq!(token(BASE, name), site, "{name}");
    }
}

#[test]
fn the_app_speaks_in_the_sites_two_typefaces() {
    for name in ["--serif", "--sans"] {
        assert_eq!(token(BASE, name), token(SITE, name), "{name}");
    }
    assert!(token(BASE, "--serif").is_some_and(|value| value.contains("Spectral")));
    assert!(token(BASE, "--sans").is_some_and(|value| value.contains("Barlow Semi Condensed")));
}

#[test]
fn screen_files_use_the_tokens_instead_of_restating_their_colours() {
    for (file, css) in PARTIALS {
        for name in SHARED_TOKENS {
            let Some(value) = token(BASE, name) else {
                continue;
            };
            assert!(
                !css.to_lowercase().contains(&value.to_lowercase()) || value == "#000",
                "{file} restates {name} ({value}); use var({name})"
            );
        }
    }
}

#[test]
fn no_stylesheet_forces_a_rule_with_important_unless_it_says_why() {
    for (file, css) in std::iter::once(("base.css", BASE)).chain(PARTIALS) {
        let lines: Vec<&str> = css.lines().collect();
        for (index, line) in lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.contains("!important"))
        {
            // The reason sits on the line or in the block just above it.
            let nearby = lines[index.saturating_sub(3)..=index].join(
                "
",
            );
            assert!(nearby.contains("/*"), "{file}: {line}");
        }
    }
}

#[test]
fn the_page_background_and_text_are_the_sites_soot_and_parchment() {
    assert!(BASE.contains("background: var(--soot);"));
    assert!(BASE.contains("color: var(--parchment);"));
    assert!(BASE.contains("color-scheme: dark;"));
}

#[test]
fn every_interactive_control_keeps_a_visible_keyboard_focus_ring() {
    assert!(BASE.contains(":focus-visible"));
    assert!(!BASE.contains("outline: none;\n}\n\nbutton"));
}

/// Owner rule: the page never honours prefers-reduced-motion, so no stylesheet asks for it.
#[test]
fn no_stylesheet_answers_a_reduced_motion_preference() {
    for (file, css) in std::iter::once(("base.css", BASE)).chain(PARTIALS) {
        assert!(!css.contains("prefers-reduced-motion"), "{file}");
    }
}

#[test]
fn the_app_uses_the_public_sites_type_and_spacing_scales_unchanged() {
    for name in [
        "--fs-xs",
        "--fs-sm",
        "--fs-md",
        "--fs-body",
        "--fs-lg",
        "--fs-h4",
        "--fs-h3",
        "--fs-h2",
        "--sp-1",
        "--sp-2",
        "--sp-3",
        "--sp-4",
        "--sp-5",
        "--sp-6",
        "--sp-7",
        "--sp-8",
        "--ash-hi",
        "--lantern-hi",
        "--on-lantern",
        "--focus",
    ] {
        let site = token(SITE, name);
        assert!(site.is_some(), "{name} is missing from docs/styles.css");
        assert_eq!(token(BASE, name), site, "{name}");
    }
}

/// Every rule of a stylesheet as (inside a media block, selectors, declarations): naive, but enough
/// for rules written one block at a time.
fn rules(css: &str) -> Vec<(bool, Vec<String>, String)> {
    css.split('}')
        .filter_map(|chunk| {
            let (head, body) = chunk.rsplit_once('{')?;
            let selectors = head.rsplit('{').next()?;
            Some((
                head.contains("@media"),
                selectors
                    .split(',')
                    .map(|selector| selector.trim().to_owned())
                    .collect(),
                body.to_owned(),
            ))
        })
        .collect()
}

fn declaration(body: &str, property: &str) -> Option<String> {
    body.lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix(&format!("{property}:")))
        .map(|value| value.trim_end_matches(';').trim().to_owned())
}

#[test]
fn a_generic_link_rule_never_paints_over_an_anchor_button() {
    // The generic hover colour must leave buttons alone.
    for (_, selectors, _) in rules(BASE) {
        assert!(
            !selectors.iter().any(|selector| selector == "a:hover"),
            "a bare `a:hover` rule would colour anchor buttons"
        );
    }
    // Every variant states its text colour for each link state outside any media block, so a phone
    // (where :hover sticks after a tap) never falls back to a link colour.
    let all = rules(BASE);
    for variant in ["gilt", "outline", "danger", "quiet"] {
        for state in [":link", ":visited", ":hover", ":active", ":focus-visible"] {
            let wanted = format!("a.btn-{variant}{state}");
            let colour = all.iter().find_map(|(in_media, selectors, body)| {
                (!in_media && selectors.contains(&wanted))
                    .then(|| declaration(body, "color"))
                    .flatten()
            });
            assert!(colour.is_some(), "{wanted} sets no text colour");
        }
    }
}

#[test]
fn no_button_variant_has_text_the_same_colour_as_its_background_in_either_media() {
    // Gilt buttons are lantern (lantern-hi on a hovering pointer): their text must be neither.
    let backgrounds = ["var(--lantern)", "var(--lantern-hi)"];
    for (in_media, selectors, body) in rules(BASE) {
        let about_gilt = selectors
            .iter()
            .any(|selector| selector.contains("btn-gilt"));
        if !about_gilt {
            continue;
        }
        if let Some(colour) = declaration(&body, "color") {
            assert!(
                !backgrounds.contains(&colour.as_str()),
                "gilt text {colour} on a gilt background ({selectors:?}, media: {in_media})"
            );
        }
        if let (Some(colour), Some(background)) = (
            declaration(&body, "color"),
            declaration(&body, "background"),
        ) {
            assert_ne!(colour, background, "{selectors:?}");
        }
    }
    // Every other variant: a rule that sets both never makes them equal.
    for (_, selectors, body) in rules(BASE) {
        if !selectors.iter().any(|selector| selector.contains(".btn-")) {
            continue;
        }
        if let (Some(colour), Some(background)) = (
            declaration(&body, "color"),
            declaration(&body, "background"),
        ) {
            assert_ne!(colour, background, "{selectors:?}");
        }
    }
}
