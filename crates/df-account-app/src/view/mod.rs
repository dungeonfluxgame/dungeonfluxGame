//! Every screen as an element tree, built from the model alone (no clock, no I/O).
//!
//! Shared rules: one `h1` per screen, focusable for navigation; every control has a visible text
//! label; a refused form shows an error summary that names the problem, the fix and links to the
//! field; loading, empty and failed states each say what is happening and what to do.

mod admin;
mod auth;
mod campaign;
mod customer;
mod google;
mod integration;
mod staff;

use crate::{
    copy,
    node::{Element, Node, el},
    route::{AdminRoute, Route},
    state::{Field, Form, Intent, Model, Notice, Remote, Screen},
    wire::ApiError,
};

/// Verbatim SRD 5.2.1 CC-BY-4.0 attribution notice required in all in-app UIs.
pub const SRD_5_2_1_ATTRIBUTION: &str = concat!(
    "This work includes material from the System Reference Document 5.2.1 ",
    "(“SRD 5.2.1”) by Wizards of the Coast LLC, available at ",
    "https://www.dndbeyond.com/srd. ",
    "The SRD 5.2.1 is licensed under the Creative Commons Attribution 4.0 ",
    "International License, available at ",
    "https://creativecommons.org/licenses/by/4.0/legalcode."
);

/// Allowlists URLs bound to `<a href>` attributes: only `https://`, `http://`, and single-leading-
/// slash relative `/` paths are accepted. Rejects protocol-relative (`//`, `/\`), `javascript:`,
/// `data:`, `vbscript:`, control characters, and whitespace.
pub(crate) fn safe_href(url: &str) -> Option<&str> {
    if url.is_empty() || url.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return None;
    }
    if url.starts_with('/') {
        return (!url.starts_with("//") && !url.starts_with("/\\")).then_some(url);
    }
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        return (!rest.is_empty() && !rest.starts_with(['/', '\\'])).then_some(url);
    }
    None
}

/// The whole page for the current model.
pub fn view(model: &Model) -> Node {
    let is_operator_screen = matches!(model.screen, Screen::Admin(_));
    let lang = copy::page_language(&model.screen, model.language);
    el("div")
        .class(if is_operator_screen {
            "shell shell-operator"
        } else {
            "shell"
        })
        .child(
            el("a")
                .class("skip")
                .attr("href", "#main")
                .text(copy::auth(lang, copy::AuthText::SkipToContent)),
        )
        .child(top_bar(model))
        .child(
            el("main")
                .attr("id", "main")
                .class("main")
                .child(notice(model, lang))
                .child(screen(model)),
        )
        .child(app_footer(model, lang))
        .into()
}

/// The footer of every page: the language picker where the page is localized, plus the required
/// verbatim SRD 5.2.1 CC-BY-4.0 attribution notice.
fn app_footer(model: &Model, lang: copy::Lang) -> Node {
    let mut footer = el("footer").class("lang-foot");
    if copy::is_localized(&model.screen) {
        let options = copy::Lang::ALL.into_iter().map(|option| {
            let is_chosen = option == model.language;
            el("button")
                .class("lang-option")
                .attr("type", "button")
                .attr("lang", option.code())
                .attr("aria-current", if is_chosen { "true" } else { "false" })
                .on_click(Intent::ChooseLanguage(option))
                .text(option.name())
                .into()
        });
        footer = footer.child(
            el("nav")
                .attr("aria-label", copy::shell::LANGUAGE.get(lang))
                .children(options),
        );
    }
    footer
        .child(el("p").class("srd-attribution").text(SRD_5_2_1_ATTRIBUTION))
        .into()
}

fn screen(model: &Model) -> Node {
    let lang = copy::page_language(&model.screen, model.language);
    match &model.screen {
        Screen::Integration(screen) => integration::view(screen),
        Screen::Booting => page_loading(copy::shell::OPENING_ACCOUNT.get(lang)),
        Screen::BootFailed(error) => failed_page(copy::shell::COULD_NOT_REACH.get(lang), *error),
        Screen::Landing => auth::landing(),
        Screen::SignUp(form) => auth::sign_up(form, model),
        Screen::SignIn(form) => auth::sign_in(form, model),
        Screen::VerifyPending(screen) => auth::verify_pending(screen, model),
        Screen::VerifyConfirm(screen) => auth::verify_confirm(screen, model),
        Screen::Forgot(form) => auth::forgot(form, model.language),
        Screen::Reset(form) => auth::reset(form, model.language),
        Screen::SignedOut => auth::signed_out(model.language),
        Screen::Dashboard(screen) => customer::dashboard(screen, model, lang),
        Screen::AddCredit(form) => customer::add_credit(form, lang),
        Screen::CreditReturn(screen) => customer::credit_return(screen, lang),
        Screen::Funding(screen) => customer::funding(screen, lang),
        Screen::Statements(screen) => customer::statements(screen, model.offset_east_minutes, lang),
        Screen::PlaySessions(screen) => customer::play_sessions(screen, model, lang),
        Screen::Assets(screen) => customer::assets(screen, model.offset_east_minutes, lang),
        Screen::Settings(screen) => customer::settings(screen, model, lang),
        Screen::Campaign(screen) => campaign::overview(screen, model.offset_east_minutes, lang),
        Screen::Lobby(screen) => campaign::lobby(screen, model, lang),
        Screen::Play(screen) => campaign::play(screen, model, lang),
        Screen::LauncherNew(screen) => campaign::launcher_new(screen, model, lang),
        Screen::Join(screen) => campaign::join(screen, model, lang),
        Screen::Admin(screen) => admin::console(screen, model),
        Screen::NotPermitted => message_page(
            copy::shell::NOT_OPERATOR_TITLE.get(lang),
            copy::shell::NOT_OPERATOR_TEXT.get(lang),
            Some((copy::shell::GO_DASHBOARD.get(lang), Route::Dashboard)),
        ),
        // No sign-in can pass the per-session second factor yet (#2014): say so plainly.
        Screen::SecondStep(form) => staff::second_step(form),
        Screen::StaffEnrol(screen) => staff::staff_enrol(screen),
        Screen::NotFound => message_page(
            copy::shell::NOT_FOUND_TITLE.get(lang),
            copy::shell::NOT_FOUND_TEXT.get(lang),
            Some((copy::shell::GO_START.get(lang), Route::Landing)),
        ),
    }
}

fn top_bar(model: &Model) -> Node {
    let account = model.account();
    let lang = copy::page_language(&model.screen, model.language);
    let t = |text: copy::AuthText| copy::auth(lang, text);
    let desktop_nav = account_nav(model, lang, "bar-nav bar-nav-desktop");
    let mobile_nav: Node = if let Some(account) = account {
        el("details")
            .class("bar-menu")
            .attr("data-df-key", model.route.name())
            .child(
                el("summary")
                    .child(
                        el("span")
                            .class("menu-open")
                            .text(copy::shell::MENU.get(lang)),
                    )
                    .child(
                        el("span")
                            .class("menu-close")
                            .text(copy::shell::CLOSE.get(lang)),
                    ),
            )
            .child(
                el("div")
                    .class("bar-menu-panel")
                    .child(account_nav(model, lang, "bar-nav"))
                    // On a phone the account menu is folded in here:
                    // who is signed in, then Sign out.
                    .child(
                        el("div")
                            .class("bar-menu-foot")
                            .child(
                                el("p")
                                    .class("account-menu-email")
                                    .text(account.email.clone()),
                            )
                            .child(button(
                                copy::shell::SIGN_OUT.get(lang),
                                Some(Intent::SignOut),
                                ButtonKind::Secondary,
                                false,
                            )),
                    ),
            )
            .into()
    } else {
        el("span").class("bar-menu").into()
    };
    let actions = match account {
        Some(account) => {
            let who = account
                .display_name
                .clone()
                .unwrap_or_else(|| account.email.clone());
            el("div").class("bar-actions bar-actions-account").child(
                el("details")
                    .class("account-menu")
                    .child(el("summary").class("account-menu-trigger").text(who))
                    .child(
                        el("div")
                            .class("account-menu-panel")
                            .child(
                                el("p")
                                    .class("account-menu-email")
                                    .text(account.email.clone()),
                            )
                            .child(button(
                                copy::shell::SIGN_OUT.get(lang),
                                Some(Intent::SignOut),
                                ButtonKind::Secondary,
                                false,
                            )),
                    ),
            )
        }
        None => el("div")
            .class("bar-actions")
            .child(link(t(copy::AuthText::SignIn), Route::SignIn, "bar-link"))
            .child(link(
                t(copy::AuthText::CreateFreeAccount),
                Route::SignUp,
                "btn btn-gilt btn-small",
            )),
    };
    el("header")
        .class("bar")
        .child(
            el("div")
                .class("bar-inner")
                .child(brand(lang))
                .child(desktop_nav)
                .child(mobile_nav)
                .child(actions),
        )
        .into()
}

fn account_nav(model: &Model, lang: copy::Lang, class: &str) -> Node {
    let mut nav = el("nav")
        .class(class)
        .attr("aria-label", copy::shell::ACCOUNT_NAV.get(lang));
    if let Some(account) = model.account() {
        let items = [
            (copy::shell::YOUR_TABLES.get(lang), Route::Dashboard),
            (copy::shell::PLAY_HISTORY.get(lang), Route::PlaySessions),
            (copy::shell::CREDIT.get(lang), Route::Statements),
            (copy::shell::ASSETS.get(lang), Route::Assets),
            (copy::shell::ACCOUNT.get(lang), Route::Settings),
        ];
        for (label, route) in items {
            nav = nav.child(nav_link(label, route, &model.route));
        }
        if account.operator.is_some() {
            nav = nav.child(nav_link(
                copy::shell::OPERATOR_CONSOLE.get(lang),
                Route::Admin(AdminRoute::Summary),
                &model.route,
            ));
        }
    }
    nav.into()
}

fn brand(lang: copy::Lang) -> Node {
    el("a")
        .class("mark")
        .attr("href", "/")
        .attr("aria-label", copy::auth(lang, copy::AuthText::HomeLabel))
        .child(el("span").class("mark-dungeon").text("Dungeon"))
        .child(el("span").class("mark-flux").text("Flux"))
        .into()
}

fn nav_link(label: &str, route: Route, current: &Route) -> Node {
    let is_current = same_section(&route, current);
    let mut anchor = el("a")
        .class(if is_current {
            "nav-link is-current"
        } else {
            "nav-link"
        })
        .attr("href", route.path())
        .on_click(Intent::Go(route))
        .text(label);
    if is_current {
        anchor = anchor.attr("aria-current", "page");
    }
    anchor.into()
}

fn same_section(link: &Route, current: &Route) -> bool {
    match (link, current) {
        (Route::Admin(_), Route::Admin(_)) => true,
        // Credit is one place: activity, adding credit, the payment return and table pace.
        (Route::Statements, Route::Funding | Route::AddCredit | Route::CreditReturn { .. }) => true,
        (Route::PlaySessions, Route::Share { .. }) => true,
        (Route::Settings, Route::DeveloperTokens) => true,
        (
            Route::Dashboard,
            Route::Campaign { .. } | Route::Lobby { .. } | Route::Join { .. } | Route::Play { .. },
        ) => true,
        _ => link == current,
    }
}

fn notice(model: &Model, lang: copy::Lang) -> Node {
    let Some(notice) = model.notice else {
        return el("div").class("notice-slot").into();
    };
    let message = match notice {
        Notice::SignInToContinue => copy::shell::NOTICE_SIGN_IN.get(lang).to_owned(),
        Notice::SessionEnded => copy::shell::NOTICE_SESSION_ENDED.get(lang).to_owned(),
        Notice::EmailVerified => copy::shell::NOTICE_EMAIL_VERIFIED.get(lang).to_owned(),
        Notice::SignOutFailed => copy::shell::NOTICE_SIGN_OUT_FAILED.get(lang).to_owned(),
        Notice::PasswordChanged => copy::shell::NOTICE_PASSWORD_CHANGED.get(lang).to_owned(),
        Notice::AccountClosed { delete_after_ms } => copy::shell::notice_account_closed(
            lang,
            &crate::money::date_in(lang, delete_after_ms, model.offset_east_minutes),
        ),
    };
    el("div")
        .class("notice-slot")
        .child(
            el("p")
                .class("notice")
                .attr("role", "status")
                .attr("tabindex", "-1")
                .attr("data-df-focus", "notice")
                .text(message),
        )
        .into()
}

/// The pages of the Credit section, so activity, adding credit and table pace read as one place.
pub(crate) fn credit_tabs(current: &Route, lang: copy::Lang) -> Node {
    let items = [
        (copy::shell::ACTIVITY.get(lang), Route::Statements),
        (copy::shell::ADD_CREDIT.get(lang), Route::AddCredit),
        (copy::shell::SPENDING_LIMITS.get(lang), Route::Funding),
    ];
    el("nav")
        .class("subnav")
        .attr("aria-label", copy::shell::CREDIT.get(lang))
        .children(items.into_iter().map(|(label, route)| {
            let is_current = &route == current;
            let mut anchor = el("a")
                .class(if is_current {
                    "subnav-link is-current"
                } else {
                    "subnav-link"
                })
                .attr("href", route.path())
                .on_click(Intent::Go(route))
                .text(label);
            if is_current {
                anchor = anchor.attr("aria-current", "page");
            }
            anchor.into()
        }))
        .into()
}

/// A link that the app handles without a page load.
pub(crate) fn link(label: &str, route: Route, class: &str) -> Node {
    el("a")
        .class(class)
        .attr("href", route.path())
        .on_click(Intent::Go(route))
        .text(label)
        .into()
}

/// A link that opens in a new tab: the browser's to follow, never intercepted by the page.
pub(crate) fn new_tab_link(label: &str, href: &str, class: &str) -> Element {
    el("a")
        .class(class)
        .attr("href", href.to_owned())
        .attr("target", "_blank")
        .attr("rel", "noopener")
        .text(label)
}

/// Play now, or an adventure's Play: in standalone live-session mode launches a live session
/// directly (`POST /app/api/live-session`); otherwise opens the game launcher's Play now tab with
/// this page's key, which the click keeps on the device for that tab (`Intent::LauncherOpened`).
/// Until the key is here (in placed-host mode), and for an account that is not verified, it is
/// drawn as an unavailable control.
pub(crate) fn launcher_link(
    label: &str,
    accessible_name: &str,
    adventure: Option<String>,
    model: &Model,
    class: &str,
) -> Node {
    let is_verified = model.account().is_some_and(|account| account.is_verified);
    if model.live_session_available() {
        let kind = if class.contains("btn-gilt") {
            ButtonKind::Primary
        } else {
            ButtonKind::Secondary
        };
        return button_named(
            label,
            accessible_name,
            Some(Intent::StartLiveSession {
                session_id: None,
                adventure_id: adventure,
            }),
            kind,
            !is_verified || model.starting_live_session.is_sending(),
        );
    }
    match model.play_operation.ready().filter(|_| is_verified) {
        Some(operation) => new_tab_link(
            label,
            &Route::launcher_new(adventure, Some(operation.clone()), None).path(),
            class,
        )
        .attr("aria-label", accessible_name.to_owned())
        .on_click(Intent::LauncherOpened(operation.clone()))
        .into(),
        None => el("span")
            .class(class)
            .attr("role", "link")
            .attr("aria-disabled", "true")
            .attr("aria-label", accessible_name.to_owned())
            .text(label)
            .into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonKind {
    /// The one main action of a screen or form (gilt).
    Primary,
    Secondary,
    /// Removes, closes or revokes something.
    Destructive,
    Quiet,
}

impl ButtonKind {
    const fn class(self) -> &'static str {
        match self {
            Self::Primary => "btn btn-gilt",
            Self::Secondary => "btn btn-outline",
            Self::Destructive => "btn btn-danger",
            Self::Quiet => "btn btn-quiet",
        }
    }

    const fn small_class(self) -> &'static str {
        match self {
            Self::Primary => "btn btn-gilt btn-small",
            Self::Secondary => "btn btn-outline btn-small",
            Self::Destructive => "btn btn-danger btn-small",
            Self::Quiet => "btn btn-quiet btn-small",
        }
    }
}

fn button_with_class(
    class: &str,
    label: &str,
    accessible_name: &str,
    intent: Option<Intent>,
    is_busy: bool,
) -> Node {
    let mut control = el("button")
        .class(class)
        .attr("type", if intent.is_some() { "button" } else { "submit" })
        .flag("disabled", is_busy)
        .text(label);
    if accessible_name != label {
        control = control.attr("aria-label", accessible_name);
    }
    if is_busy {
        control = control.attr("aria-busy", "true");
    }
    if let Some(intent) = intent {
        control = control.on_click(intent);
    }
    control.into()
}

/// A `type=button` control with a click intent, or `type=submit` when `intent` is `None`.
pub(crate) fn button(label: &str, intent: Option<Intent>, kind: ButtonKind, is_busy: bool) -> Node {
    button_named(label, label, intent, kind, is_busy)
}

/// A button whose accessible name says more than its short visible label (a row of "Play" buttons
/// each names its own adventure).
pub(crate) fn button_named(
    label: &str,
    accessible_name: &str,
    intent: Option<Intent>,
    kind: ButtonKind,
    is_busy: bool,
) -> Node {
    button_with_class(kind.class(), label, accessible_name, intent, is_busy)
}

/// A compact row action button whose accessible name says more than its short visible label so a
/// screen reader can tell repeated rows apart.
pub(crate) fn small_button_named(
    label: &str,
    accessible_name: &str,
    intent: Intent,
    kind: ButtonKind,
    is_busy: bool,
) -> Node {
    button_with_class(
        kind.small_class(),
        label,
        accessible_name,
        Some(intent),
        is_busy,
    )
}

/// A `type=button` control that cannot be pressed yet (disabled, not busy), paired with nearby
/// copy explaining why.
pub(crate) fn disabled_button(label: &str, kind: ButtonKind) -> Node {
    el("button")
        .class(kind.class())
        .attr("type", "button")
        .flag("disabled", true)
        .text(label)
        .into()
}

/// An inline confirmation dialog panel (`role="dialog"`), with a focusable heading marked for
/// `FocusTarget::Dialog` and linked via `aria-labelledby`.
pub(crate) fn dialog_panel(class: &str, title_id: &str, title: &str) -> Element {
    el("section")
        .class(class)
        .attr("role", "dialog")
        .attr("aria-labelledby", title_id)
        .child(
            el("h2")
                .attr("id", title_id)
                .attr("tabindex", "-1")
                .attr("data-df-focus", "dialog")
                .text(title),
        )
}

/// A stateful `<button type="button">` element with custom `class` and `aria-pressed`, returned as
/// an [`Element`] so callers can append extra child nodes (such as a selected-state badge).
pub(crate) fn toggle_button_el(
    class: &str,
    label: impl Into<String>,
    intent: Intent,
    is_pressed: bool,
) -> Element {
    el("button")
        .class(class)
        .attr("type", "button")
        .attr("aria-pressed", if is_pressed { "true" } else { "false" })
        .on_click(intent)
        .text(label)
}

/// A filter chip: pressed when it is the one in force, and it says so to assistive technology.
pub(crate) fn toggle_button(label: &str, intent: Intent, is_pressed: bool) -> Node {
    let class = if is_pressed {
        "btn btn-outline btn-small is-pressed"
    } else {
        "btn btn-outline btn-small"
    };
    toggle_button_el(class, label, intent, is_pressed).into()
}

/// The submit button: while sending it says so and cannot be pressed twice (the server still
/// enforces idempotency; plan 11).
pub(crate) fn submit_button(label: &str, sending_label: &str, is_sending: bool) -> Node {
    button(
        if is_sending { sending_label } else { label },
        None,
        ButtonKind::Primary,
        is_sending,
    )
}

pub(crate) fn form(form: Form, label: &str) -> Element {
    el("form")
        .class("form")
        .attr("novalidate", "")
        .attr("aria-label", label)
        .on_submit(Intent::Submit(form))
}

pub(crate) fn heading(title: &str) -> Element {
    el("h1")
        .attr("tabindex", "-1")
        .attr("data-df-focus", "heading")
        .text(title)
}

pub(crate) fn page(title: &str, lede: Option<&str>) -> Element {
    titled_page("page", title, lede)
}

/// A short centred page for one form or one message (sign in, sign up, verify, reset).
pub(crate) fn form_page(title: &str, lede: Option<&str>) -> Element {
    titled_page("page is-form", title, lede)
}

/// A page whose content (tables, columns) uses the full width instead of the form measure.
pub(crate) fn page_wide(title: &str, lede: Option<&str>) -> Element {
    titled_page("page is-wide", title, lede)
}

/// A wide page inside a section with sibling pages: the section's tabs come first, right under the
/// bar, so they stay put while the title and content under them change.
pub(crate) fn tabbed_page(tabs: Node, title: &str, lede: Option<&str>) -> Element {
    let mut section = el("section")
        .class("page is-wide has-tabs")
        .child(tabs)
        .child(heading(title));
    if let Some(lede) = lede {
        section = section.child(el("p").class("lede").text(lede));
    }
    section
}

fn titled_page(class: &str, title: &str, lede: Option<&str>) -> Element {
    let mut section = el("section").class(class).child(heading(title));
    if let Some(lede) = lede {
        section = section.child(el("p").class("lede").text(lede));
    }
    section
}

pub(crate) fn page_loading(what: &str) -> Node {
    page(what, None).child(loading(what)).into()
}

pub(crate) fn loading(what: &str) -> Node {
    el("p")
        .class("loading")
        .attr("role", "status")
        .text(format!("{what}..."))
        .into()
}

/// A failed read: what happened, what to do, and a retry.
pub(crate) fn failed(error: ApiError) -> Node {
    let problem = copy::problem(error);
    el("div")
        .class("problem")
        .attr("lang", "en")
        .attr("role", "alert")
        .child(el("p").class("problem-what").text(problem.what))
        .child(el("p").text(problem.fix))
        .child(button(
            "Try again",
            Some(Intent::Retry),
            ButtonKind::Secondary,
            false,
        ))
        .into()
}

fn failed_page(title: &str, error: ApiError) -> Node {
    page(title, None).child(failed(error)).into()
}

pub(crate) fn message_page(title: &str, body: &str, action: Option<(&str, Route)>) -> Node {
    let mut section = page(title, Some(body));
    if let Some((label, route)) = action {
        section = section.child(
            el("p")
                .class("actions")
                .child(link(label, route, "btn btn-gilt")),
        );
    }
    section.into()
}

/// Renders a remote value: loading line, failure with retry, or the ready content.
pub(crate) fn remote<T>(value: &Remote<T>, what: &str, ready: impl FnOnce(&T) -> Node) -> Node {
    match value {
        Remote::Loading => loading(what),
        Remote::Failed(error) => failed(*error),
        Remote::Ready(value) => ready(value),
    }
}

/// The error summary of a refused form, focused after the refusal.
pub(crate) fn error_summary(error: Option<ApiError>) -> Node {
    let Some(error) = error else {
        return el("div").class("error-slot").into();
    };
    let problem = copy::problem(error);
    // Error words are English on every screen, so a translated page marks them as such.
    let mut summary = el("div")
        .class("error-summary")
        .attr("lang", "en")
        .attr("role", "alert")
        .attr("tabindex", "-1")
        .attr("data-df-focus", "error-summary")
        .child(el("h2").text("There is a problem"));
    let field = error.refusal.and_then(copy::refusal_field);
    summary = match field {
        Some(field) => summary.child(
            el("p").child(
                el("a")
                    .attr("href", format!("#{}", field.name()))
                    .text(problem.what),
            ),
        ),
        None => summary.child(el("p").text(problem.what)),
    };
    if !problem.fix.is_empty() {
        summary = summary.child(el("p").text(problem.fix));
    }
    summary.into()
}

/// The refusal message for `field`, when the form's error is about it.
fn field_error(field: Field, error: Option<ApiError>) -> Option<&'static str> {
    let refusal = error?.refusal?;
    (copy::refusal_field(refusal) == Some(field)).then(|| copy::refusal_message(refusal))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputKind {
    Text,
    Email,
    Password,
    /// A dollar amount typed as text (`inputmode=decimal`).
    Dollars,
    /// A calendar date chosen with the browser's date picker (`YYYY-MM-DD`).
    Date,
    /// A short code of digits (`inputmode=numeric`), such as a staff two-step code.
    Digits,
}

/// A labelled input with an optional hint and its inline error.
pub(crate) struct TextField<'a> {
    pub field: Field,
    pub label: &'a str,
    pub value: &'a str,
    pub kind: InputKind,
    pub autocomplete: &'a str,
    pub hint: Option<&'a str>,
}

pub(crate) fn text_field(spec: TextField<'_>, error: Option<ApiError>) -> Node {
    let id = spec.field.name();
    let message = field_error(spec.field, error);
    let mut described = Vec::new();
    let mut wrapper = el("div").class(if message.is_some() {
        "field has-error"
    } else {
        "field"
    });
    wrapper = wrapper.child(el("label").attr("for", id).text(spec.label));
    if let Some(hint) = spec.hint {
        described.push(format!("{id}-hint"));
        wrapper = wrapper.child(
            el("p")
                .class("hint")
                .attr("id", format!("{id}-hint"))
                .text(hint),
        );
    }
    if let Some(message) = message {
        described.push(format!("{id}-error"));
        wrapper = wrapper.child(
            el("p")
                .class("field-error")
                .attr("lang", "en")
                .attr("id", format!("{id}-error"))
                .text(message),
        );
    }
    let (kind, input_mode) = match spec.kind {
        InputKind::Text => ("text", None),
        InputKind::Email => ("email", None),
        InputKind::Password => ("password", None),
        InputKind::Dollars => ("text", Some("decimal")),
        InputKind::Digits => ("text", Some("numeric")),
        InputKind::Date => ("date", None),
    };
    let mut input = el("input")
        .attr("id", id)
        .attr("name", id)
        .attr("type", kind)
        .attr("autocomplete", spec.autocomplete)
        .attr("value", spec.value)
        .bind(spec.field);
    if let Some(mode) = input_mode {
        input = input.attr("inputmode", mode);
    }
    if !described.is_empty() {
        input = input.attr("aria-describedby", described.join(" "));
    }
    if message.is_some() {
        input = input.attr("aria-invalid", "true");
    }
    wrapper.child(input).into()
}

pub(crate) fn checkbox(
    field: Field,
    label: &str,
    is_checked: bool,
    error: Option<ApiError>,
) -> Node {
    let id = field.name();
    let message = field_error(field, error);
    let mut input = el("input")
        .attr("id", id)
        .attr("name", id)
        .attr("type", "checkbox")
        .flag("checked", is_checked)
        .bind(field);
    if message.is_some() {
        input = input
            .attr("aria-invalid", "true")
            .attr("aria-describedby", format!("{id}-error"));
    }
    let mut wrapper = el("div")
        .class(if message.is_some() {
            "check has-error"
        } else {
            "check"
        })
        .child(input)
        .child(el("label").attr("for", id).text(label));
    if let Some(message) = message {
        wrapper = wrapper.child(
            el("p")
                .class("field-error")
                .attr("lang", "en")
                .attr("id", format!("{id}-error"))
                .text(message),
        );
    }
    wrapper.into()
}

/// One radio choice with a title and a description line.
pub(crate) struct RadioChoice<'a> {
    pub field: Field,
    pub value: &'a str,
    pub title: String,
    pub detail: String,
    pub is_checked: bool,
}

pub(crate) fn radio_group(
    legend: &str,
    field: Field,
    choices: Vec<RadioChoice<'_>>,
    error: Option<ApiError>,
) -> Node {
    let message = field_error(field, error);
    let mut set = el("fieldset")
        .class(if message.is_some() {
            "choices has-error"
        } else {
            "choices"
        })
        .attr("id", field.name())
        .child(el("legend").text(legend));
    if let Some(message) = message {
        set = set
            .attr("aria-describedby", format!("{}-error", field.name()))
            .child(
                el("p")
                    .class("field-error")
                    .attr("lang", "en")
                    .attr("id", format!("{}-error", field.name()))
                    .text(message),
            );
    }
    for choice in choices {
        let id = format!("{}-{}", choice.field.name(), choice.value);
        set = set.child(
            el("div")
                .class(if choice.is_checked {
                    "choice is-checked"
                } else {
                    "choice"
                })
                .child(
                    el("input")
                        .attr("id", id.clone())
                        .attr("type", "radio")
                        .attr("name", choice.field.name())
                        .attr("value", choice.value)
                        .flag("checked", choice.is_checked)
                        .bind(choice.field),
                )
                .child(
                    el("label")
                        .attr("for", id)
                        .child(el("span").class("choice-title").text(choice.title))
                        .child(el("span").class("choice-detail").text(choice.detail)),
                ),
        );
    }
    set.into()
}

/// A definition row: a label and its value.
pub(crate) fn fact(label: &str, value: impl Into<String>) -> Node {
    el("div")
        .class("fact")
        .child(el("dt").text(label))
        .child(el("dd").text(value))
        .into()
}

pub(crate) fn facts(rows: Vec<Node>) -> Node {
    el("dl").class("facts").children(rows).into()
}

/// A neutral note (where something stands, what to expect): not a success, so no "Done".
pub(crate) fn note_line(message: impl Into<String>) -> Node {
    el("p")
        .class("note")
        .attr("role", "status")
        .text(message)
        .into()
}

pub(crate) fn status_line(message: impl Into<String>) -> Node {
    el("p")
        .class("success")
        .attr("role", "status")
        .text(message)
        .into()
}

#[cfg(test)]
mod view_tests;

#[cfg(test)]
mod i18n_tests {
    use super::*;
    use crate::copy::Lang;

    /// The not-found page in Spanish.
    fn not_found_in_spanish() -> Model {
        let mut model = Model::default();
        model.screen = Screen::NotFound;
        model.language = Lang::Es;
        model
    }

    #[test]
    fn the_not_found_page_follows_the_chosen_language() {
        let text = view(&not_found_in_spanish()).text_content();
        assert!(text.contains("No encontramos esa página"), "{text}");
        assert!(!text.contains("We could not find that page"), "{text}");
    }

    #[test]
    fn the_footer_offers_each_language_by_code_and_presses_the_chosen_one() {
        let tree = view(&not_found_in_spanish());
        let footer = tree
            .elements()
            .into_iter()
            .find(|element| element.tag == "footer")
            .expect("every page has a language footer");
        assert_eq!(footer.attribute("class"), Some("lang-foot"));
        let buttons: Vec<_> = tree
            .elements()
            .into_iter()
            .filter(|element| element.tag == "button" && element.attribute("lang").is_some())
            .collect();
        let codes: Vec<&str> = buttons
            .iter()
            .filter_map(|element| element.attribute("lang"))
            .collect();
        assert_eq!(codes, ["en", "es", "de", "fr"]);
        let pressed: Vec<&str> = buttons
            .iter()
            .filter(|element| element.attribute("aria-current") == Some("true"))
            .filter_map(|element| element.attribute("lang"))
            .collect();
        assert_eq!(pressed, ["es"]);
    }

    #[test]
    fn every_page_renders_the_exact_verbatim_srd_5_2_1_attribution() {
        let expected = concat!(
            "This work includes material from the System Reference Document 5.2.1 ",
            "(“SRD 5.2.1”) by Wizards of the Coast LLC, available at ",
            "https://www.dndbeyond.com/srd. ",
            "The SRD 5.2.1 is licensed under the Creative Commons Attribution 4.0 ",
            "International License, available at ",
            "https://creativecommons.org/licenses/by/4.0/legalcode."
        );
        let text = view(&Model::default()).text_content();
        assert!(text.contains(expected), "{text}");
    }

    #[test]
    fn safe_href_allows_http_https_and_single_slash_paths_and_refuses_unsafe_schemes() {
        for allowed in [
            "https://s.tables.example/tv?k=abc",
            "http://127.0.0.1:8099/tv",
            "/app/dashboard",
            "/assets/a.webp",
            "/",
        ] {
            assert_eq!(safe_href(allowed), Some(allowed), "{allowed}");
        }
        for refused in [
            "",
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            " javascript:alert(1)",
            "java\nscript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "//evil.example/path",
            "/\\evil.example/path",
            "https:///evil.example",
            "https://",
            "https://evil.example/a b",
            "https://evil.example/a\nb",
            "evil.example/relative",
        ] {
            assert_eq!(safe_href(refused), None, "{refused}");
        }
    }

    #[test]
    fn shared_session_funding_copy_uses_compute_authorization_not_pot_framing() {
        for lang in Lang::ALL {
            for text in [
                copy::campaign::SHARED_POT_TITLE.get(lang),
                copy::campaign::SHARED_POT_DETAIL.get(lang),
                copy::launcher::SHARED_POT.get(lang),
                copy::credit::AVAILABLE_IN_POT.get(lang),
                copy::credit::YOUR_SHARE_OF_POT.get(lang),
            ] {
                let lower = text.to_lowercase();
                for forbidden in ["pot", "bote", "topf", "cagnotte"] {
                    assert!(
                        !lower.contains(forbidden),
                        "{lang:?} contained '{forbidden}' in: {text}"
                    );
                }
            }
        }
    }
}
