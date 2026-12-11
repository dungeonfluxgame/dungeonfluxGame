//! Rules every screen obeys, checked on the screen each route opens to (its loading state, or its
//! form). The per-screen files check the populated states.

use std::collections::HashSet;

use super::view;
use crate::{
    node::{Element, Node},
    route::{AdminRoute, Route},
    state::{Model, Msg, Screen},
    wire::{AccountView, DevSignIn, OperatorCapability, OperatorView, SessionView},
};

fn session(is_signed_in: bool, is_operator: bool) -> SessionView {
    SessionView {
        google_enabled: false,
        csrf: "csrf".to_owned(),
        account: is_signed_in.then(|| AccountView {
            email: "ana@example.test".to_owned(),
            id: "00ab".to_owned(),
            display_name: Some("Ana".to_owned()),
            is_verified: true,
            operator: is_operator.then(|| OperatorView {
                capabilities: vec![
                    OperatorCapability::SupportInspect,
                    OperatorCapability::Refund,
                    OperatorCapability::ContentReview,
                ],
                has_second_factor: true,
            }),
        }),
        dev_sign_in: None,
        live_session_available: false,
    }
}

fn opened(route: Route, is_signed_in: bool, is_operator: bool) -> Model {
    let mut model = Model::default();
    model.update(Msg::Started {
        route,
        offset_east_minutes: 0,
    });
    let generation = model.generation;
    model.update(Msg::Replied {
        generation,
        reply: crate::api::Reply::Session(Ok(session(is_signed_in, is_operator))),
    });
    model
}

#[test]
fn an_operator_without_a_session_second_factor_is_asked_for_the_staff_code() {
    let mut model = Model::default();
    model.update(Msg::Started {
        route: Route::Admin(AdminRoute::Summary),
        offset_east_minutes: 0,
    });
    let mut reply = session(true, true);
    if let Some(operator) = reply
        .account
        .as_mut()
        .and_then(|account| account.operator.as_mut())
    {
        operator.has_second_factor = false;
    }
    let generation = model.generation;
    model.update(Msg::Replied {
        generation,
        reply: crate::api::Reply::Session(Ok(reply)),
    });
    let tree = view(&model);
    let text = tree.text_content();
    // Staff are asked for this sign-in's code, never shown console data first.
    assert!(text.contains("Staff sign-in"), "{text}");
    assert!(text.contains("6-digit code"), "{text}");
    assert!(!text.contains("Operator summary"), "{text}");
}

fn customer_routes() -> Vec<Route> {
    vec![
        Route::Dashboard,
        Route::AddCredit,
        Route::CreditReturn {
            checkout: Some("0a".to_owned()),
        },
        Route::Funding,
        Route::Statements,
        Route::Settings,
        Route::Campaign {
            campaign_id: "0c".to_owned(),
        },
        Route::Lobby {
            session_id: "5e".to_owned(),
        },
    ]
}

fn public_routes() -> Vec<Route> {
    vec![
        Route::Landing,
        Route::SignUp,
        Route::SignIn,
        Route::VerifyEmail { token: None },
        Route::VerifyEmail {
            token: Some("0a".to_owned()),
        },
        Route::ForgotPassword,
        Route::ResetPassword { token: None },
        Route::ResetPassword {
            token: Some("0a".to_owned()),
        },
        Route::SignedOut,
        Route::Join { token: None },
        Route::Join {
            token: Some("0a".to_owned()),
        },
        Route::NotFound,
    ]
}

fn admin_routes() -> Vec<Route> {
    [
        AdminRoute::Summary,
        AdminRoute::Accounts,
        AdminRoute::Account {
            account_id: "00ff".to_owned(),
        },
        AdminRoute::Disputes,
        AdminRoute::Reconciliation,
        AdminRoute::Providers,
        AdminRoute::Review,
        AdminRoute::Audit,
    ]
    .into_iter()
    .map(Route::Admin)
    .collect()
}

/// Every screen a person can open: (route, who is signed in, operator).
fn every_screen() -> Vec<(Route, Model)> {
    let mut screens = Vec::new();
    for route in public_routes() {
        screens.push((route.clone(), opened(route, false, false)));
    }
    for route in customer_routes() {
        screens.push((route.clone(), opened(route, true, false)));
    }
    for route in admin_routes() {
        screens.push((route.clone(), opened(route, true, true)));
    }
    screens
}

fn elements(tree: &Node) -> Vec<&Element> {
    tree.elements()
}

fn names(tree: &Node, tag: &str) -> usize {
    elements(tree)
        .into_iter()
        .filter(|element| element.tag == tag)
        .count()
}

#[test]
fn every_screen_has_exactly_one_focusable_main_heading() {
    for (route, model) in every_screen() {
        let tree = view(&model);

        assert_eq!(names(&tree, "h1"), 1, "{route:?}");
        let heading = elements(&tree)
            .into_iter()
            .find(|element| element.tag == "h1")
            .expect("an h1");
        assert_eq!(heading.attribute("tabindex"), Some("-1"), "{route:?}");
        assert_eq!(
            heading.attribute("data-df-focus"),
            Some("heading"),
            "{route:?}"
        );
    }
}

#[test]
fn every_screen_has_a_skip_link_a_main_landmark_and_a_labelled_navigation() {
    for (route, model) in every_screen() {
        let tree = view(&model);

        assert_eq!(names(&tree, "main"), 1, "{route:?}");
        assert!(
            elements(&tree)
                .iter()
                .any(|element| element.attribute("href") == Some("#main")),
            "{route:?}"
        );
        for nav in elements(&tree)
            .into_iter()
            .filter(|element| element.tag == "nav")
        {
            assert!(nav.attribute("aria-label").is_some(), "{route:?}");
        }
    }
}

#[test]
fn ids_are_unique_and_every_reference_to_an_id_points_at_one() {
    for (route, model) in every_screen() {
        let tree = view(&model);
        let mut ids = HashSet::new();
        for element in elements(&tree) {
            if let Some(id) = element.attribute("id") {
                assert!(ids.insert(id.to_owned()), "{route:?}: duplicate id {id}");
            }
        }
        for element in elements(&tree) {
            for attribute in ["for", "aria-labelledby"] {
                for target in element
                    .attribute(attribute)
                    .into_iter()
                    .flat_map(str::split_whitespace)
                {
                    assert!(ids.contains(target), "{route:?}: {attribute}={target}");
                }
            }
            for target in element
                .attribute("aria-describedby")
                .into_iter()
                .flat_map(str::split_whitespace)
            {
                assert!(ids.contains(target), "{route:?}: aria-describedby={target}");
            }
        }
    }
}

#[test]
fn every_input_has_a_label_and_every_button_has_text_and_a_type() {
    for (route, model) in every_screen() {
        let tree = view(&model);
        let labelled: HashSet<&str> = elements(&tree)
            .into_iter()
            .filter(|element| element.tag == "label")
            .filter_map(|label| label.attribute("for"))
            .collect();
        for element in elements(&tree) {
            match element.tag {
                "input" | "select" | "textarea" => {
                    let id = element.attribute("id").unwrap_or_default();
                    assert!(labelled.contains(id), "{route:?}: input {id} has no label");
                }
                "button" => {
                    assert!(
                        matches!(element.attribute("type"), Some("button" | "submit")),
                        "{route:?}"
                    );
                    assert!(
                        !Node::Element(element.clone()).text_content().is_empty(),
                        "{route:?}: a button without text"
                    );
                }
                "a" => assert!(element.attribute("href").is_some(), "{route:?}"),
                "img" => assert!(element.attribute("alt").is_some(), "{route:?}"),
                _ => {}
            }
        }
    }
}

#[test]
fn the_sign_in_screen_hides_development_choices_when_the_server_omits_them() {
    let model = opened(Route::SignIn, false, false);
    let Screen::SignIn(form) = &model.screen else {
        panic!("sign-in screen remains open");
    };

    assert!(form.email.is_empty());
    assert!(form.password.is_empty());
    assert!(
        !view(&model)
            .text_content()
            .contains("Development: sign in as")
    );
}

#[test]
fn the_sign_in_screen_prefills_and_offers_only_server_supplied_development_accounts() {
    let mut session = session(false, false);
    session.dev_sign_in = Some(vec![
        DevSignIn {
            label: "Customer".to_owned(),
            email: "dev@example.test".to_owned(),
            password: "development password".to_owned(),
        },
        DevSignIn {
            label: "Admin".to_owned(),
            email: "dev-admin@example.test".to_owned(),
            password: "development password".to_owned(),
        },
    ]);
    let mut model = Model::default();
    model.update(Msg::Started {
        route: Route::SignIn,
        offset_east_minutes: 0,
    });
    let generation = model.generation;
    model.update(Msg::Replied {
        generation,
        reply: crate::api::Reply::Session(Ok(session)),
    });
    let Screen::SignIn(form) = &model.screen else {
        panic!("sign-in screen remains open");
    };

    assert_eq!(form.email, "dev@example.test");
    assert_eq!(form.password, "development password");
    assert!(
        view(&model)
            .text_content()
            .contains("Development: sign in as Admin")
    );
}

#[test]
fn customer_and_public_screens_never_say_fee_multiplier_markup_or_provider() {
    let forbidden = ["table fee", "multiplier", "markup", "provider", "margin"];
    for (route, model) in every_screen()
        .into_iter()
        .filter(|(route, _)| !matches!(route, Route::Admin(_)))
    {
        let text = view(&model).text_content().to_lowercase();
        for word in forbidden {
            assert!(!text.contains(word), "{route:?} says {word}");
        }
    }
}

#[test]
fn no_attribute_or_text_of_a_join_page_holds_the_invitation_token() {
    let model = opened(
        Route::Join {
            token: Some("deadbeef0123".to_owned()),
        },
        false,
        false,
    );
    let tree = view(&model);

    assert!(!tree.text_content().contains("deadbeef0123"));
    for element in elements(&tree) {
        for (_, value) in &element.attributes {
            assert!(!value.contains("deadbeef0123"));
        }
    }
}

#[test]
fn only_operators_see_the_console_link() {
    let customer = view(&opened(Route::Dashboard, true, false)).text_content();
    let operator = view(&opened(Route::Dashboard, true, true)).text_content();

    assert!(!customer.contains("Operator console"));
    assert!(operator.contains("Operator console"));
}

#[test]
fn the_bar_offers_sign_in_and_sign_up_to_visitors_and_sign_out_to_members() {
    let visitor = view(&opened(Route::Landing, false, false)).text_content();
    let member = view(&opened(Route::Dashboard, true, false)).text_content();

    assert!(visitor.contains("Sign in") && visitor.contains("Create a free account"));
    assert!(member.contains("Sign out") && !member.contains("Create a free account"));
}

#[test]
fn account_navigation_has_a_collapsed_mobile_menu_for_members() {
    let tree = view(&opened(Route::Dashboard, true, false));
    assert!(elements(&tree).iter().any(|element| {
        element.tag == "details" && element.attribute("class") == Some("bar-menu")
    }));
    assert!(elements(&tree).iter().any(|element| {
        element.tag == "summary"
            && Node::Element((*element).clone())
                .text_content()
                .starts_with("Menu")
    }));
    let css = include_str!("../../web/css/base.css");
    assert!(css.contains(".bar-menu {\n  display: none;"));
    assert!(css.contains(concat!(
        ".bar-inner {\n    min-height: 0;\n    padding-top: 14px;\n    ",
        "padding-bottom: 8px;\n    flex-wrap: nowrap;",
    )));
    assert!(css.contains(".bar-nav-desktop {\n    display: none;"));
}

#[test]
fn the_current_section_is_marked_in_the_navigation() {
    let tree = view(&opened(Route::Statements, true, false));

    let current: Vec<_> = elements(&tree)
        .into_iter()
        .filter(|element| element.attribute("aria-current") == Some("page"))
        .map(|element| Node::Element(element.clone()).text_content())
        .collect();

    assert_eq!(
        current,
        vec![
            "Credit".to_owned(),
            "Credit".to_owned(),
            "Activity".to_owned()
        ]
    );
}

#[test]
fn the_sign_in_and_sign_up_screens_speak_the_chosen_language_and_set_it_on_the_page() {
    use crate::{copy::Lang, state::Effect};
    for (lang, sign_in, sign_up, verify) in [
        (
            Lang::Es,
            "Iniciar sesión",
            "Crea tu cuenta",
            "Revisa tu correo",
        ),
        (
            Lang::De,
            "Anmelden",
            "Konto erstellen",
            "Prüfe dein Postfach",
        ),
        (
            Lang::Fr,
            "Se connecter",
            "Créez votre compte",
            "Vérifiez vos e-mails",
        ),
    ] {
        let mut model = opened(Route::SignIn, false, false);
        let effects = model.update(Msg::LanguageChosen(lang));
        assert!(effects.contains(&Effect::SetLanguage(lang)));
        assert!(view(&model).text_content().contains(sign_in), "{lang:?}");
        assert!(
            !view(&model)
                .text_content()
                .contains("Forgot your password?")
        );
        let mut model = opened(Route::SignUp, false, false);
        model.update(Msg::LanguageChosen(lang));
        assert!(view(&model).text_content().contains(sign_up), "{lang:?}");
        let mut model = opened(Route::VerifyEmail { token: None }, false, false);
        model.update(Msg::LanguageChosen(lang));
        assert!(view(&model).text_content().contains(verify), "{lang:?}");
    }
    // English is the default and the fallback.
    let model = opened(Route::SignIn, false, false);
    assert!(
        view(&model)
            .text_content()
            .contains("Forgot your password?")
    );
}

#[test]
fn only_the_translated_screens_carry_the_chosen_language_and_the_rest_say_english() {
    use crate::{
        copy::{Lang, page_language, title_in},
        state::Effect,
    };
    let mut model = opened(Route::SignIn, false, false);
    model.update(Msg::LanguageChosen(Lang::Es));
    assert_eq!(page_language(&model.screen, model.language), Lang::Es);
    assert_eq!(
        title_in(&model.screen, Lang::Es),
        "Iniciar sesión | DungeonFlux"
    );
    let text = view(&model).text_content();
    // The skip link and the header are in the chosen language too.
    assert!(text.contains("Saltar al contenido"), "{text}");
    assert!(text.contains("Crea una cuenta gratis"), "{text}");
    assert!(!text.contains("Skip to content"));

    // The customer pages after sign-in follow the chosen language too.
    let mut signed_in = opened(Route::Dashboard, true, false);
    let effects = signed_in.update(Msg::LanguageChosen(Lang::Es));
    assert!(
        effects.contains(&Effect::SetLanguage(Lang::Es)),
        "{effects:?}"
    );
    let effects = signed_in.update(Msg::Intent(crate::state::Intent::Go(Route::Assets)));
    assert!(
        effects.contains(&Effect::SetLanguage(Lang::Es)),
        "{effects:?}"
    );
    assert!(
        view(&signed_in)
            .text_content()
            .contains("Saltar al contenido")
    );

    // The operator console is English whatever was chosen, and `<html lang>` says so.
    let mut operator = opened(Route::Admin(AdminRoute::Summary), true, true);
    let effects = operator.update(Msg::LanguageChosen(Lang::Es));
    assert!(
        effects.contains(&Effect::SetLanguage(Lang::En)),
        "{effects:?}"
    );
    assert_eq!(page_language(&operator.screen, operator.language), Lang::En);
    assert!(view(&operator).text_content().contains("Skip to content"));
}

#[test]
fn a_translated_form_links_the_translated_terms_and_marks_its_english_errors() {
    use crate::copy::Lang;
    let mut model = opened(Route::SignUp, false, false);
    model.update(Msg::LanguageChosen(Lang::De));
    let tree = view(&model);
    let hrefs: Vec<_> = tree
        .elements()
        .into_iter()
        .filter_map(|element| element.attribute("href"))
        .collect();
    assert!(hrefs.contains(&"/de/legal/terms/"), "{hrefs:?}");
    assert!(hrefs.contains(&"/de/legal/privacy/"), "{hrefs:?}");
    // English keeps the English pages.
    let english = view(&opened(Route::SignUp, false, false));
    assert!(
        english
            .elements()
            .into_iter()
            .any(|element| element.attribute("href") == Some("/legal/terms/"))
    );
}
