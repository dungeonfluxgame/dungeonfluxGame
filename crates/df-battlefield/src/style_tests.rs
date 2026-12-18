//! Regression guards for the battlefield and character creator stylesheets.

const STYLES: [(&str, &str); 4] = [
    (
        "battle-theme.css",
        include_str!("../static/battle-theme.css"),
    ),
    ("battle-dice.css", include_str!("../static/battle-dice.css")),
    ("index.html", include_str!("../static/index.html")),
    ("creator.html", include_str!("../static/creator.html")),
];

#[test]
fn battlefield_styles_do_not_gate_motion_on_prefers_reduced_motion() {
    for (name, css) in STYLES {
        assert!(
            !css.contains("prefers-reduced-motion"),
            "{name} must not contain a prefers-reduced-motion media query"
        );
    }
}
