//! The page frame in the four languages (`planning/i18n-account-app.md`): the top bar, the
//! account navigation, the one-time notices, the Credit section tabs, the language picker and the
//! pages every screen can fall back to. `[English, Spanish, German, French]` per line.

use super::{Lang, Tr};

pub const SIGN_OUT: Tr = Tr::new(["Sign out", "Cerrar sesión", "Abmelden", "Se déconnecter"]);
pub const MENU: Tr = Tr::new(["Menu", "Menú", "Menü", "Menu"]);
pub const CLOSE: Tr = Tr::new(["Close", "Cerrar", "Schließen", "Fermer"]);
/// The account navigation's accessible name.
pub const ACCOUNT_NAV: Tr = Tr::new(["Account", "Cuenta", "Konto", "Compte"]);
pub const YOUR_TABLES: Tr = Tr::new(["Your tables", "Tus mesas", "Deine Tische", "Vos tables"]);
pub const PLAY_HISTORY: Tr = Tr::new([
    "Play history",
    "Historial de partidas",
    "Spielverlauf",
    "Historique des parties",
]);
pub const CREDIT: Tr = Tr::new(["Credit", "Crédito", "Guthaben", "Crédit"]);
pub const ASSETS: Tr = Tr::new(["Assets", "Recursos", "Medien", "Ressources"]);
pub const ACCOUNT: Tr = Tr::new(["Account", "Cuenta", "Konto", "Compte"]);
pub const OPERATOR_CONSOLE: Tr = Tr::new([
    "Operator console",
    "Consola de operador",
    "Betreiberkonsole",
    "Console opérateur",
]);
pub const ACTIVITY: Tr = Tr::new(["Activity", "Actividad", "Aktivität", "Activité"]);
pub const ADD_CREDIT: Tr = Tr::new([
    "Add credit",
    "Añadir crédito",
    "Guthaben aufladen",
    "Ajouter du crédit",
]);
pub const SPENDING_LIMITS: Tr = Tr::new([
    "Spending limits",
    "Límites de gasto",
    "Ausgabenlimits",
    "Limites de dépense",
]);
/// The language picker's accessible name.
pub const LANGUAGE: Tr = Tr::new(["Language", "Idioma", "Sprache", "Langue"]);

pub const OPENING_ACCOUNT: Tr = Tr::new([
    "Opening your account",
    "Abriendo tu cuenta",
    "Dein Konto wird geöffnet",
    "Ouverture de votre compte",
]);
pub const COULD_NOT_REACH: Tr = Tr::new([
    "We could not reach DungeonFlux",
    "No pudimos conectar con DungeonFlux",
    "Wir konnten DungeonFlux nicht erreichen",
    "Impossible de joindre DungeonFlux",
]);
pub const NOT_OPERATOR_TITLE: Tr = Tr::new([
    "This page is for DungeonFlux operators",
    "Esta página es para operadores de DungeonFlux",
    "Diese Seite ist für DungeonFlux-Betreiber",
    "Cette page est réservée aux opérateurs DungeonFlux",
]);
pub const NOT_OPERATOR_TEXT: Tr = Tr::new([
    "Your account does not have operator access. Your own tables and credit are on your dashboard.",
    "Tu cuenta no tiene acceso de operador. Tus mesas y tu crédito están en tu panel.",
    "Dein Konto hat keinen Betreiberzugang. Deine Tische und dein Guthaben findest du in deiner \
        Übersicht.",
    "Votre compte n'a pas d'accès opérateur. Vos tables et votre crédit sont sur votre tableau de \
        bord.",
]);
pub const GO_DASHBOARD: Tr = Tr::new([
    "Go to your dashboard",
    "Ir a tu panel",
    "Zu deiner Übersicht",
    "Aller à votre tableau de bord",
]);
pub const NOT_FOUND_TITLE: Tr = Tr::new([
    "We could not find that page",
    "No encontramos esa página",
    "Diese Seite wurde nicht gefunden",
    "Page introuvable",
]);
pub const NOT_FOUND_TEXT: Tr = Tr::new([
    "The link may be old or mistyped.",
    "Puede que el enlace sea antiguo o esté mal escrito.",
    "Der Link ist vielleicht veraltet oder falsch geschrieben.",
    "Le lien est peut-être ancien ou mal saisi.",
]);
pub const GO_START: Tr = Tr::new([
    "Go to the start",
    "Ir al inicio",
    "Zur Startseite",
    "Retour à l'accueil",
]);

pub const NOTICE_SIGN_IN: Tr = Tr::new([
    "Sign in to continue to that page.",
    "Inicia sesión para continuar a esa página.",
    "Melde dich an, um zu dieser Seite zu gelangen.",
    "Connectez-vous pour accéder à cette page.",
]);
pub const NOTICE_SESSION_ENDED: Tr = Tr::new([
    "Your session ended, so you were signed out. Sign in again to carry on.",
    "Tu sesión terminó y se cerró. Vuelve a iniciar sesión para continuar.",
    "Deine Sitzung ist abgelaufen, du wurdest abgemeldet. Melde dich erneut an, um weiterzumachen.",
    "Votre session a pris fin et vous avez été déconnecté. Reconnectez-vous pour continuer.",
]);
pub const NOTICE_EMAIL_VERIFIED: Tr = Tr::new([
    "Email verified. Your $10 of free play is ready.",
    "Correo verificado. Tus $10 de juego gratis están listos.",
    "E-Mail bestätigt. Dein kostenloses Spielguthaben von $10 ist bereit.",
    "E-mail vérifié. Vos $10 de jeu gratuit sont prêts.",
]);
pub const NOTICE_SIGN_OUT_FAILED: Tr = Tr::new([
    "We could not confirm that you were signed out. Check your connection and press Sign out \
        again.",
    "No pudimos confirmar que se cerró tu sesión. Revisa tu conexión y pulsa Cerrar sesión de \
        nuevo.",
    "Wir konnten die Abmeldung nicht bestätigen. Prüfe deine Verbindung und tippe erneut auf \
        Abmelden.",
    "Nous n'avons pas pu confirmer votre déconnexion. Vérifiez votre connexion et appuyez à \
        nouveau sur Se déconnecter.",
]);
pub const NOTICE_PASSWORD_CHANGED: Tr = Tr::new([
    "Your password is changed and every device was signed out. Sign in with the new password.",
    "Tu contraseña cambió y se cerró la sesión en todos los dispositivos. Inicia sesión con la \
        nueva contraseña.",
    "Dein Passwort wurde geändert und alle Geräte wurden abgemeldet. Melde dich mit dem neuen \
        Passwort an.",
    "Votre mot de passe a été modifié et tous les appareils ont été déconnectés. Connectez-vous \
        avec le nouveau mot de passe.",
]);

/// "Your account is closed. Signing in before {date} reopens it; ..."
pub fn notice_account_closed(lang: Lang, date: &str) -> String {
    match lang {
        Lang::En => format!(
            "Your account is closed. Signing in before {date} reopens it; after that your \
                personal data is deleted."
        ),
        Lang::Es => format!(
            "Tu cuenta está cerrada. Si inicias sesión antes del {date}, se reabre; después se \
                eliminan tus datos personales."
        ),
        Lang::De => format!(
            "Dein Konto ist geschlossen. Wenn du dich vor dem {date} anmeldest, wird es wieder \
                geöffnet; danach werden deine persönlichen Daten gelöscht."
        ),
        Lang::Fr => format!(
            "Votre compte est fermé. Vous connecter avant le {date} le rouvre ; ensuite, vos \
                données personnelles sont supprimées."
        ),
    }
}

/// "From {date}" in a period.
pub fn from_date(lang: Lang, date: &str) -> String {
    match lang {
        Lang::En => format!("From {date}"),
        Lang::Es => format!("Desde el {date}"),
        Lang::De => format!("Ab dem {date}"),
        Lang::Fr => format!("À partir du {date}"),
    }
}

/// "Until {date}" in a period.
pub fn until_date(lang: Lang, date: &str) -> String {
    match lang {
        Lang::En => format!("Until {date}"),
        Lang::Es => format!("Hasta el {date}"),
        Lang::De => format!("Bis zum {date}"),
        Lang::Fr => format!("Jusqu'au {date}"),
    }
}

// ---- Page titles (the heading and the browser tab of each screen).

pub const PAYMENT_STATUS: Tr = Tr::new([
    "Payment status",
    "Estado del pago",
    "Zahlungsstatus",
    "État du paiement",
]);
pub const CAMPAIGN: Tr = Tr::new(["Campaign", "Campaña", "Kampagne", "Campagne"]);
pub const LOBBY: Tr = Tr::new(["Lobby", "Sala de espera", "Lobby", "Salle d'attente"]);
pub const GAME_LAUNCHER: Tr = Tr::new([
    "Game launcher",
    "Lanzador de partidas",
    "Spielstarter",
    "Lanceur de partie",
]);
pub const JOIN_TABLE: Tr = Tr::new([
    "Join a table",
    "Unirse a una mesa",
    "Einem Tisch beitreten",
    "Rejoindre une table",
]);
pub const LOADING: Tr = Tr::new(["Loading", "Cargando", "Wird geladen", "Chargement"]);
pub const CANNOT_REACH: Tr = Tr::new([
    "Cannot reach DungeonFlux",
    "No se puede conectar con DungeonFlux",
    "DungeonFlux nicht erreichbar",
    "DungeonFlux injoignable",
]);
pub const NOT_AVAILABLE: Tr = Tr::new([
    "Not available",
    "No disponible",
    "Nicht verfügbar",
    "Non disponible",
]);
pub const PAGE_NOT_FOUND: Tr = Tr::new([
    "Page not found",
    "Página no encontrada",
    "Seite nicht gefunden",
    "Page introuvable",
]);

// ---- Google sign-in, on the sign-in pages and in account settings.

pub const CONTINUE_WITH_GOOGLE: Tr = Tr::new([
    "Continue with Google",
    "Continuar con Google",
    "Weiter mit Google",
    "Continuer avec Google",
]);
pub const YOUR_CURRENT_PASSWORD: Tr = Tr::new([
    "Your current password",
    "Tu contraseña actual",
    "Dein aktuelles Passwort",
    "Votre mot de passe actuel",
]);

// ---- Lines more than one area shows: one copy each, used by every module that needs it.

pub const PLAY_NOW: Tr = Tr::new([
    "Play now",
    "Jugar ahora",
    "Jetzt spielen",
    "Jouer maintenant",
]);
pub const PLAY_NOW_ARIA: Tr = Tr::new([
    "Play now (opens the game launcher in a new tab)",
    "Jugar ahora (abre el lanzador del juego en una pestaña nueva)",
    "Jetzt spielen (öffnet den Spielstarter in einem neuen Tab)",
    "Jouer maintenant (ouvre le lanceur de jeu dans un nouvel onglet)",
]);
pub const JOIN_THIS_TABLE: Tr = Tr::new([
    "Join this table",
    "Unirse a esta mesa",
    "Diesem Tisch beitreten",
    "Rejoindre cette table",
]);
pub const LOADING_CREDIT: Tr = Tr::new([
    "Loading your credit",
    "Cargando tu crédito",
    "Dein Guthaben wird geladen",
    "Chargement de votre crédit",
]);
pub const UPDATES_BY_ITSELF: Tr = Tr::new([
    "This page updates by itself.",
    "Esta página se actualiza sola.",
    "Diese Seite aktualisiert sich selbst.",
    "Cette page se met à jour toute seule.",
]);
pub const TRY_AGAIN: Tr = Tr::new([
    "Try again",
    "Intentar de nuevo",
    "Erneut versuchen",
    "Réessayer",
]);
pub const CANCEL: Tr = Tr::new(["Cancel", "Cancelar", "Abbrechen", "Annuler"]);
pub const CHECK_AGAIN: Tr = Tr::new([
    "Check again",
    "Volver a comprobar",
    "Erneut prüfen",
    "Vérifier à nouveau",
]);
pub const ROOM_CODE: Tr = Tr::new(["Room code", "Código de sala", "Raumcode", "Code de salle"]);
pub const SAVE_SETTINGS: Tr = Tr::new([
    "Save settings",
    "Guardar ajustes",
    "Einstellungen speichern",
    "Enregistrer les paramètres",
]);

/// "1 player" or "3 players", in the language's words.
pub fn players(lang: Lang, count: u32) -> String {
    match lang {
        Lang::En if count == 1 => "1 player".to_owned(),
        Lang::En => format!("{count} players"),
        Lang::Es if count == 1 => "1 jugador".to_owned(),
        Lang::Es => format!("{count} jugadores"),
        Lang::De if count == 1 => "1 Spieler".to_owned(),
        Lang::De => format!("{count} Spieler"),
        Lang::Fr if count == 1 => "1 joueur".to_owned(),
        Lang::Fr => format!("{count} joueurs"),
    }
}
