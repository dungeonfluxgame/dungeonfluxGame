//! The app's URLs: the only place a path is parsed or built.
//!
//! Emailed tokens arrive in the fragment (`#token=`, never sent to a server or a `Referer`) or,
//! from older links, the query. `path` never writes a token back, so the app replaces the address
//! with the token-free path before it posts the token.

/// Where every app path lives (B mounts the bundle here).
pub const APP_BASE: &str = "/app";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Landing,
    SignUp,
    SignIn,
    VerifyEmail {
        token: Option<String>,
    },
    ForgotPassword,
    ResetPassword {
        token: Option<String>,
    },
    SignedOut,
    Dashboard,
    GoogleWelcome,
    AddCredit,
    CreditReturn {
        checkout: Option<String>,
    },
    Funding,
    Statements,
    PlaySessions,
    Assets,
    Settings,
    DeveloperTokens,
    Share {
        session_id: String,
    },
    Campaign {
        campaign_id: String,
    },
    Lobby {
        session_id: String,
    },
    /// The session page: what the table is doing, the television link and the phone join.
    Play {
        session_id: String,
    },
    /// The game launcher's Play now tab, opened from the dashboard: it presses Play now with the
    /// key the dashboard kept for it (so a reload repeats the same press, never a second table)
    /// and then replaces its address with the session's launcher (`Play`) or, when the host must
    /// still approve the price, the lobby. A key the dashboard did not keep (a link from anywhere
    /// else) is never pressed by itself: the host presses Start.
    LauncherNew(Box<LauncherPress>),
    /// A staff member's authenticator set-up link (token in the fragment,
    /// `planning/staff-access.md` section 7).
    StaffEnrol {
        token: Option<String>,
    },
    /// An invitation link (token in the fragment) or, without a token, the room-code form.
    Join {
        token: Option<String>,
    },

    Admin(AdminRoute),
    NotFound,
}

/// The press a launcher tab makes (`Route::LauncherNew`), boxed so every route stays small.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherPress {
    /// The catalog adventure to start; the catalog default when absent.
    pub adventure: Option<String>,
    /// The press's key; a fresh one is taken when absent.
    pub operation: Option<String>,
    /// The open table this press closes, while a replacement's answer is not known.
    pub replace: Option<String>,
}

impl Route {
    /// The launcher tab's route for this press.
    pub fn launcher_new(
        adventure: Option<String>,
        operation: Option<String>,
        replace: Option<String>,
    ) -> Self {
        Self::LauncherNew(Box::new(LauncherPress {
            adventure,
            operation,
            replace,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminRoute {
    Summary,
    Accounts,
    Account {
        account_id: String,
    },
    Disputes,
    Reconciliation,
    Providers,
    Review,
    Audit,
    /// The read-only staff list.
    Staff,
    /// Suspension records by address (dates only; `planning/admin-controls.md` section 7).
    SuspensionRecords,
    /// Live game tables (`planning/live-tables.md` phase D).
    Tables,
    /// One live game table's diagnostic detail.
    Table {
        session_id: String,
    },
}

/// Who a route is for; the server decides access, this only picks the screen to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Anyone,
    /// Screens for people who are not signed in (a signed-in person goes to the dashboard).
    SignedOut,
    Customer,
    Operator,
}

impl Route {
    /// Parses a location's path, query (without `?`) and fragment (without `#`).
    pub fn parse(path: &str, query: &str, fragment: &str) -> Self {
        let Some(rest) = path.strip_prefix(APP_BASE) else {
            return Self::NotFound;
        };
        let rest = rest.trim_matches('/');
        let token = || parameter(fragment, "token").or_else(|| parameter(query, "token"));
        match rest.split('/').collect::<Vec<_>>().as_slice() {
            [""] => Self::Landing,
            ["sign-up"] => Self::SignUp,
            ["sign-in"] => Self::SignIn,
            ["verify-email"] => Self::VerifyEmail { token: token() },
            ["forgot-password"] => Self::ForgotPassword,
            ["reset-password"] => Self::ResetPassword { token: token() },
            ["signed-out"] => Self::SignedOut,
            ["dashboard"] if parameter(query, "welcome").as_deref() == Some("1") => {
                Self::GoogleWelcome
            }
            ["dashboard"] | ["campaigns"] => Self::Dashboard,
            ["credit"] => Self::AddCredit,
            ["credit", "return"] => Self::CreditReturn {
                checkout: parameter(query, "checkout"),
            },
            ["funding"] => Self::Funding,
            ["statements"] => Self::Statements,
            ["sessions"] => Self::PlaySessions,
            ["assets"] => Self::Assets,
            // Security is part of the one account page; old links land there.
            ["settings"] | ["security"] => Self::Settings,
            ["settings", "developer-tokens"] => Self::DeveloperTokens,
            ["sessions", id, "share"] if is_identifier(id) => Self::Share {
                session_id: (*id).to_owned(),
            },
            ["campaigns", "new"] => Self::Dashboard,
            ["campaigns", id] if is_identifier(id) => Self::Campaign {
                campaign_id: (*id).to_owned(),
            },
            ["sessions", id, "lobby"] if is_identifier(id) => Self::Lobby {
                session_id: (*id).to_owned(),
            },
            ["sessions", id, "play"] if is_identifier(id) => Self::Play {
                session_id: (*id).to_owned(),
            },
            ["launcher", "new"] => Self::launcher_new(
                list_value(query, "adventure").filter(|value| is_slug(value)),
                parameter(query, "operation"),
                parameter(query, "replace"),
            ),
            ["join"] => Self::Join { token: token() },
            ["staff", "enrol"] => Self::StaffEnrol { token: token() },
            ["display"] => Self::NotFound,
            ["admin"] => Self::Admin(AdminRoute::Summary),
            ["admin", "accounts"] => Self::Admin(AdminRoute::Accounts),
            ["admin", "accounts", id] if is_identifier(id) => Self::Admin(AdminRoute::Account {
                account_id: (*id).to_owned(),
            }),
            ["admin", "disputes"] => Self::Admin(AdminRoute::Disputes),
            ["admin", "reconciliation"] => Self::Admin(AdminRoute::Reconciliation),
            ["admin", "providers"] => Self::Admin(AdminRoute::Providers),
            ["admin", "review"] => Self::Admin(AdminRoute::Review),
            ["admin", "audit"] => Self::Admin(AdminRoute::Audit),
            ["admin", "staff"] => Self::Admin(AdminRoute::Staff),
            ["admin", "suspension-records"] => Self::Admin(AdminRoute::SuspensionRecords),
            ["admin", "tables"] => Self::Admin(AdminRoute::Tables),
            ["admin", "tables", id] if is_identifier(id) => Self::Admin(AdminRoute::Table {
                session_id: (*id).to_owned(),
            }),
            _ => Self::NotFound,
        }
    }

    /// The address bar form of this route. Tokens are never written back.
    pub fn path(&self) -> String {
        let tail = match self {
            Self::Landing | Self::NotFound => "",
            Self::SignUp => "sign-up",
            Self::SignIn => "sign-in",
            Self::VerifyEmail { .. } => "verify-email",
            Self::ForgotPassword => "forgot-password",
            Self::ResetPassword { .. } => "reset-password",
            Self::SignedOut => "signed-out",
            Self::Dashboard | Self::GoogleWelcome => "dashboard",
            Self::AddCredit => "credit",
            Self::CreditReturn { checkout: Some(id) } => {
                return format!("{APP_BASE}/credit/return?checkout={id}");
            }
            Self::CreditReturn { checkout: None } => "credit/return",
            Self::Funding => "funding",
            Self::Statements => "statements",
            Self::PlaySessions => "sessions",
            Self::Assets => "assets",
            Self::Settings => "settings",
            Self::DeveloperTokens => "settings/developer-tokens",
            Self::Share { session_id } => return format!("{APP_BASE}/sessions/{session_id}/share"),
            Self::Campaign { campaign_id } => return format!("{APP_BASE}/campaigns/{campaign_id}"),
            Self::Lobby { session_id } => return format!("{APP_BASE}/sessions/{session_id}/lobby"),
            Self::Play { session_id } => return format!("{APP_BASE}/sessions/{session_id}/play"),
            Self::LauncherNew(press) => {
                let query: Vec<String> = [
                    ("adventure", &press.adventure),
                    ("operation", &press.operation),
                    ("replace", &press.replace),
                ]
                .into_iter()
                .filter_map(|(key, value)| value.as_ref().map(|value| format!("{key}={value}")))
                .collect();
                return if query.is_empty() {
                    format!("{APP_BASE}/launcher/new")
                } else {
                    format!("{APP_BASE}/launcher/new?{}", query.join("&"))
                };
            }
            Self::Join { .. } => "join",
            Self::StaffEnrol { .. } => "staff/enrol",
            Self::Admin(admin) => return format!("{APP_BASE}/admin{}", admin.tail()),
        };
        if tail.is_empty() {
            format!("{APP_BASE}/")
        } else {
            format!("{APP_BASE}/{tail}")
        }
    }

    /// A fixed name for log lines: never the path, which can carry an id, and never a token.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Landing => "landing",
            Self::SignUp => "sign_up",
            Self::SignIn => "sign_in",
            Self::VerifyEmail { .. } => "verify_email",
            Self::ForgotPassword => "forgot_password",
            Self::ResetPassword { .. } => "reset_password",
            Self::SignedOut => "signed_out",
            Self::Dashboard | Self::GoogleWelcome => "dashboard",
            Self::AddCredit => "add_credit",
            Self::CreditReturn { .. } => "credit_return",
            Self::Funding => "funding",
            Self::Statements => "statements",
            Self::PlaySessions => "play_sessions",
            Self::Assets => "assets",
            Self::Settings => "settings",
            Self::DeveloperTokens => "developer_tokens",
            Self::Share { .. } => "share",
            Self::Campaign { .. } => "campaign",
            Self::Lobby { .. } => "lobby",
            Self::Play { .. } => "play",
            Self::LauncherNew(_) => "launcher_new",
            Self::Join { .. } => "join",
            Self::StaffEnrol { .. } => "staff_enrol",
            Self::Admin(_) => "admin",
            Self::NotFound => "not_found",
        }
    }

    /// Whether the address bar holds a secret that must be removed before anything else runs.
    pub fn carries_token(&self) -> bool {
        matches!(
            self,
            Self::VerifyEmail { token: Some(_) }
                | Self::ResetPassword { token: Some(_) }
                | Self::Join { token: Some(_) }
                | Self::StaffEnrol { token: Some(_) }
        )
    }

    pub fn audience(&self) -> Audience {
        match self {
            Self::Landing
            | Self::VerifyEmail { .. }
            | Self::ResetPassword { .. }
            | Self::Join { .. }
            | Self::SignedOut
            | Self::NotFound => Audience::Anyone,
            Self::SignUp | Self::SignIn | Self::ForgotPassword => Audience::SignedOut,
            Self::Dashboard
            | Self::GoogleWelcome
            | Self::AddCredit
            | Self::CreditReturn { .. }
            | Self::Funding
            | Self::Statements
            | Self::PlaySessions
            | Self::Assets
            | Self::Settings
            | Self::DeveloperTokens
            | Self::Share { .. }
            | Self::Campaign { .. }
            | Self::Lobby { .. }
            | Self::Play { .. }
            | Self::LauncherNew(_)
            | Self::StaffEnrol { .. } => Audience::Customer,
            Self::Admin(_) => Audience::Operator,
        }
    }
}

impl AdminRoute {
    fn tail(&self) -> String {
        match self {
            Self::Summary => String::new(),
            Self::Accounts => "/accounts".to_owned(),
            Self::Account { account_id } => format!("/accounts/{account_id}"),
            Self::Disputes => "/disputes".to_owned(),
            Self::Reconciliation => "/reconciliation".to_owned(),
            Self::Providers => "/providers".to_owned(),
            Self::Review => "/review".to_owned(),
            Self::Audit => "/audit".to_owned(),
            Self::Staff => "/staff".to_owned(),
            Self::SuspensionRecords => "/suspension-records".to_owned(),
            Self::Tables => "/tables".to_owned(),
            Self::Table { session_id } => format!("/tables/{session_id}"),
        }
    }
}

/// Server ids and tokens are lowercase hex; anything else in a path segment is not ours.
pub(crate) fn is_identifier(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A catalog adventure id: lowercase letters, digits and single hyphens (`town-to-tomb`).
fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// One `key=value` from a `&`-separated list, as written.
fn list_value(list: &str, key: &str) -> Option<String> {
    list.split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value.to_owned())
}

/// One `key=value` from a `&`-separated list, accepted only when the value is an identifier.
fn parameter(list: &str, key: &str) -> Option<String> {
    list_value(list, key).filter(|value| is_identifier(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_survives_a_round_trip_through_its_path() {
        let routes = [
            Route::Landing,
            Route::SignUp,
            Route::SignIn,
            Route::VerifyEmail { token: None },
            Route::ForgotPassword,
            Route::ResetPassword { token: None },
            Route::SignedOut,
            Route::Dashboard,
            Route::AddCredit,
            Route::CreditReturn {
                checkout: Some("0a1b".to_owned()),
            },
            Route::Funding,
            Route::Statements,
            Route::PlaySessions,
            Route::Assets,
            Route::Settings,
            Route::Campaign {
                campaign_id: "0c".to_owned(),
            },
            Route::Lobby {
                session_id: "5e".to_owned(),
            },
            Route::Join { token: None },
            Route::Play {
                session_id: "5e".to_owned(),
            },
            Route::launcher_new(None, None, None),
            Route::launcher_new(
                Some("town-to-tomb".to_owned()),
                Some("0a1b".to_owned()),
                Some("5e".to_owned()),
            ),
            Route::launcher_new(None, Some("0a1b".to_owned()), None),
            Route::Admin(AdminRoute::Summary),
            Route::Admin(AdminRoute::Accounts),
            Route::Admin(AdminRoute::Account {
                account_id: "00ff".to_owned(),
            }),
            Route::Admin(AdminRoute::Disputes),
            Route::Admin(AdminRoute::Reconciliation),
            Route::Admin(AdminRoute::Providers),
            Route::Admin(AdminRoute::Review),
            Route::Admin(AdminRoute::Audit),
            Route::Admin(AdminRoute::SuspensionRecords),
            Route::Admin(AdminRoute::Tables),
            Route::Admin(AdminRoute::Table {
                session_id: "00ff".to_owned(),
            }),
        ];
        for route in routes {
            let path = route.path();
            let (path_only, query) = path.split_once('?').unwrap_or((&path, ""));
            assert_eq!(Route::parse(path_only, query, ""), route, "{path}");
        }
    }

    #[test]
    fn a_launcher_link_keeps_only_a_catalog_slug_and_a_hex_key() {
        assert_eq!(
            Route::parse(
                "/app/launcher/new",
                "adventure=Town%20Tomb&operation=zz&replace=../x",
                ""
            ),
            Route::launcher_new(None, None, None)
        );
    }

    #[test]
    fn old_campaign_creation_links_open_the_dashboard() {
        assert_eq!(Route::parse("/app/campaigns/new", "", ""), Route::Dashboard);
    }

    #[test]
    fn a_fragment_token_wins_over_a_query_token_and_is_never_written_back() {
        let route = Route::parse("/app/verify-email", "token=aa", "token=bb");
        assert_eq!(
            route,
            Route::VerifyEmail {
                token: Some("bb".to_owned())
            }
        );
        assert!(route.carries_token());
        assert_eq!(route.path(), "/app/verify-email");
    }

    #[test]
    fn a_token_or_id_that_is_not_hex_is_ignored() {
        assert_eq!(
            Route::parse("/app/reset-password", "", "token=<script>"),
            Route::ResetPassword { token: None }
        );
        assert_eq!(
            Route::parse("/app/admin/accounts/../../x", "", ""),
            Route::NotFound
        );
    }

    #[test]
    fn paths_outside_the_app_or_unknown_inside_it_are_not_found() {
        assert_eq!(Route::parse("/account", "", ""), Route::NotFound);
        assert_eq!(Route::parse("/app/nowhere", "", ""), Route::NotFound);
        assert_eq!(Route::parse("/app", "", ""), Route::Landing);
        assert_eq!(Route::parse("/app/dashboard/", "", ""), Route::Dashboard);
    }

    #[test]
    fn the_old_security_address_opens_the_account_page() {
        let route = Route::parse("/app/security", "", "");
        assert_eq!(route, Route::Settings);
        assert_eq!(route.path(), "/app/settings");
    }
}
