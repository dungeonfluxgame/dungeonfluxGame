//! The words of the dashboard ("Your tables"), in the four languages
//! (`planning/i18n-account-app.md`): `[English, Spanish, German, French]` per line, English the
//! source.

use super::{Lang, Tr};

pub const CONTINUE_CAMPAIGN: Tr = Tr::new([
    "Continue your campaign",
    "Continúa tu campaña",
    "Setze deine Kampagne fort",
    "Reprenez votre campagne",
]);
pub const START_PLAYING: Tr = Tr::new([
    "Start playing",
    "Empieza a jugar",
    "Jetzt losspielen",
    "Commencez à jouer",
]);
pub const START_PLAYING_LEDE: Tr = Tr::new([
    "Pick an adventure below, press Play now, or join a friend's table with a room code.",
    "Elige una aventura abajo, pulsa Jugar ahora o únete a la mesa de un amigo con un código de \
        sala.",
    "Wähle unten ein Abenteuer, tippe auf Jetzt spielen oder tritt mit einem Raumcode dem Tisch \
        eines Freundes bei.",
    "Choisissez une aventure ci-dessous, appuyez sur Jouer maintenant ou rejoignez la table d'un \
        ami avec un code de salle.",
]);
pub const ADVENTURE_DISCLOSURE: Tr = Tr::new([
    "Each adventure opens a table. No credit is used until you approve the table's price.",
    "Cada aventura abre una mesa. No se usa crédito hasta que apruebes el precio de la mesa.",
    "Jedes Abenteuer öffnet einen Tisch. Es wird kein Guthaben verwendet, bis du den Tischpreis \
        bestätigst.",
    "Chaque aventure ouvre une table. Aucun crédit n'est utilisé avant que vous approuviez le \
        prix de la table.",
]);
pub const PLAY_NOW_EXPLAINED: Tr = Tr::new([
    "Play now opens a table. Its price, spending limit and pace are shown first, and credit is \
        used only after you approve them.",
    "Jugar ahora abre una mesa. Primero se muestran su precio, su límite de gasto y su ritmo, y \
        el crédito solo se usa después de que los apruebes.",
    "Jetzt spielen öffnet einen Tisch. Sein Preis, sein Ausgabenlimit und sein Tempo werden \
        zuerst angezeigt, und Guthaben wird erst verwendet, nachdem du sie bestätigt hast.",
    "Jouer maintenant ouvre une table. Son prix, sa limite de dépense et son rythme s'affichent \
        d'abord, et le crédit n'est utilisé qu'après votre approbation.",
]);
pub const NO_CAMPAIGNS_YET: Tr = Tr::new([
    "Your campaigns will appear here once you start or join a table.",
    "Tus campañas aparecerán aquí cuando empieces o te unas a una mesa.",
    "Deine Kampagnen erscheinen hier, sobald du an einem Tisch anfängst oder teilnimmst.",
    "Vos campagnes apparaîtront ici dès que vous commencerez ou rejoindrez une table.",
]);
pub const RESUME: Tr = Tr::new(["Resume", "Reanudar", "Fortsetzen", "Reprendre"]);
pub const PLAY: Tr = Tr::new(["Play", "Jugar", "Spielen", "Jouer"]);
pub const JOIN_WITH_ROOM_CODE: Tr = Tr::new([
    "Join with a room code",
    "Unirse con un código de sala",
    "Mit Raumcode beitreten",
    "Rejoindre avec un code de salle",
]);
pub const ENTER_LIVE_PLAY: Tr = Tr::new([
    "Join live game",
    "Entrar a la partida",
    "Live-Spiel beitreten",
    "Rejoindre la partie",
]);
pub const ENTERING_LIVE_PLAY: Tr = Tr::new([
    "Opening live game",
    "Abriendo la partida",
    "Live-Spiel wird geöffnet",
    "Ouverture de la partie",
]);
pub const OPEN_TV_SCREEN: Tr = Tr::new([
    "Open TV screen",
    "Abrir pantalla de TV",
    "TV-Bildschirm öffnen",
    "Ouvrir l'écran TV",
]);
pub const OPEN_TV_SCREEN_ARIA: Tr = Tr::new([
    "Open TV screen (opens in a new tab)",
    "Abrir pantalla de TV (se abre en una pestaña nueva)",
    "TV-Bildschirm öffnen (öffnet einen neuen Tab)",
    "Ouvrir l'écran TV (ouvre un nouvel onglet)",
]);
pub const START_LIVE_SESSION: Tr = Tr::new([
    "Start live session",
    "Iniciar sesión en vivo",
    "Live-Sitzung starten",
    "Démarrer une session",
]);
pub const STARTING_LIVE_SESSION: Tr = Tr::new([
    "Starting live session",
    "Iniciando sesión en vivo",
    "Live-Sitzung wird gestartet",
    "Démarrage de la session",
]);
pub const OPEN_PLAYER_HANDSET: Tr = Tr::new([
    "Open player handset",
    "Abrir control de jugador",
    "Spieler-Handset öffnen",
    "Ouvrir l'écran joueur",
]);
pub const OPEN_PLAYER_HANDSET_ARIA: Tr = Tr::new([
    "Open player handset (opens in a new tab)",
    "Abrir control de jugador (se abre en una pestaña nueva)",
    "Spieler-Handset öffnen (öffnet einen neuen Tab)",
    "Ouvrir l'écran joueur (ouvre un nouvel onglet)",
]);
pub const COPY_PLAYER_LINK: Tr = Tr::new([
    "Copy player link",
    "Copiar enlace de jugador",
    "Spieler-Link kopieren",
    "Copier le lien joueur",
]);
pub const NEW_LIVE_SESSION: Tr = Tr::new([
    "New session",
    "Nueva sesión",
    "Neue Sitzung",
    "Nouvelle session",
]);
pub const LIVE_SESSION_READY: Tr = Tr::new([
    "Your private session is ready. Share the player link with your table:",
    "Tu sesión privada está lista. Comparte el enlace de jugador con tu mesa:",
    "Deine private Sitzung ist bereit. Teile den Spieler-Link mit deinem Tisch:",
    "Votre session privée est prête. Partagez le lien joueur avec votre table :",
]);
pub const CHECKING_TABLE_PRICE: Tr = Tr::new([
    "Checking the table price.",
    "Comprobando el precio de la mesa.",
    "Der Tischpreis wird geprüft.",
    "Vérification du prix de la table.",
]);
pub const ADVENTURES: Tr = Tr::new(["Adventures", "Aventuras", "Abenteuer", "Aventures"]);
pub const CAMPAIGNS: Tr = Tr::new(["Campaigns", "Campañas", "Kampagnen", "Campagnes"]);
pub const YOUR_CREDIT: Tr = Tr::new(["Your credit", "Tu crédito", "Dein Guthaben", "Votre crédit"]);
pub const LOADING_CAMPAIGNS: Tr = Tr::new([
    "Loading your campaigns",
    "Cargando tus campañas",
    "Deine Kampagnen werden geladen",
    "Chargement de vos campagnes",
]);
pub const CHECKING_INVITATION: Tr = Tr::new([
    "Checking for an invitation",
    "Buscando una invitación",
    "Einladung wird geprüft",
    "Recherche d'une invitation",
]);
pub const CREDIT_AND_ACTIVITY: Tr = Tr::new([
    "Credit and activity",
    "Crédito y actividad",
    "Guthaben und Aktivität",
    "Crédit et activité",
]);
pub const VERIFY_TITLE: Tr = Tr::new([
    "Verify your email",
    "Verifica tu correo electrónico",
    "Bestätige deine E-Mail-Adresse",
    "Vérifiez votre e-mail",
]);
pub const VERIFY_LEDE: Tr = Tr::new([
    "Verify your email to get $10 of free play.",
    "Verifica tu correo electrónico para obtener $10 de juego gratis.",
    "Bestätige deine E-Mail-Adresse, um $10 kostenloses Spielguthaben zu erhalten.",
    "Vérifiez votre e-mail pour obtenir $10 de jeu gratuit.",
]);
pub const NEW_LINK_ON_WAY: Tr = Tr::new([
    "A new link is on its way. Older links no longer work.",
    "Hay un enlace nuevo en camino. Los enlaces anteriores ya no funcionan.",
    "Ein neuer Link ist unterwegs. Ältere Links funktionieren nicht mehr.",
    "Un nouveau lien est en route. Les anciens liens ne fonctionnent plus.",
]);
pub const SEND_NEW_LINK: Tr = Tr::new([
    "Send a new link",
    "Enviar un enlace nuevo",
    "Neuen Link senden",
    "Envoyer un nouveau lien",
]);
pub const SENDING_NEW_LINK: Tr = Tr::new([
    "Sending a new link",
    "Enviando un enlace nuevo",
    "Neuer Link wird gesendet",
    "Envoi d'un nouveau lien",
]);
pub const INVITATION_TITLE: Tr = Tr::new([
    "You have an invitation",
    "Tienes una invitación",
    "Du hast eine Einladung",
    "Vous avez une invitation",
]);
pub const JOINING_THIS_TABLE: Tr = Tr::new([
    "Joining the table",
    "Uniéndote a la mesa",
    "Du trittst dem Tisch bei",
    "Vous rejoignez la table",
]);
pub const PURCHASED_CREDIT: Tr = Tr::new([
    "Purchased credit",
    "Crédito comprado",
    "Gekauftes Guthaben",
    "Crédit acheté",
]);
pub const FREE_PLAY_CREDIT: Tr = Tr::new([
    "Free play credit",
    "Crédito de juego gratis",
    "Kostenloses Spielguthaben",
    "Crédit de jeu gratuit",
]);
pub const USED_THIS_MONTH: Tr = Tr::new([
    "Used this month",
    "Usado este mes",
    "In diesem Monat verwendet",
    "Utilisé ce mois-ci",
]);
pub const CAN_CREATE_NOTE: Tr = Tr::new([
    "Creating a campaign needs a verified email address. You can still join a table with an \
        invitation or a room code.",
    "Crear una campaña necesita una dirección de correo verificada. Aun así puedes unirte a una \
        mesa con una invitación o un código de sala.",
    "Zum Erstellen einer Kampagne brauchst du eine bestätigte E-Mail-Adresse. Du kannst aber \
        weiterhin mit einer Einladung oder einem Raumcode an einem Tisch teilnehmen.",
    "Créer une campagne nécessite une adresse e-mail vérifiée. Vous pouvez tout de même rejoindre \
        une table avec une invitation ou un code de salle.",
]);
pub const NOT_PLAYED_YET: Tr = Tr::new([
    "Not played yet.",
    "Aún no se ha jugado.",
    "Noch nicht gespielt.",
    "Pas encore joué.",
]);
pub const ARCHIVED: Tr = Tr::new(["Archived", "Archivada", "Archiviert", "Archivée"]);
pub const CAMPAIGN_DETAILS: Tr = Tr::new([
    "Campaign details",
    "Detalles de la campaña",
    "Kampagnendetails",
    "Détails de la campagne",
]);
pub const OPEN_LOBBY: Tr = Tr::new([
    "Open lobby",
    "Abrir sala de espera",
    "Lobby öffnen",
    "Ouvrir la salle d'attente",
]);
pub const APPROVAL_RUNNING: Tr = Tr::new([
    "Charged only while the game runs. This table is already running at this price and limit.",
    "Solo se cobra mientras la partida está en marcha. Esta mesa ya está en marcha con este \
        precio y límite.",
    "Es wird nur berechnet, während das Spiel läuft. Dieser Tisch läuft bereits zu diesem Preis \
        und mit diesem Limit.",
    "Facturé uniquement pendant le jeu. Cette table tourne déjà à ce prix et avec cette limite.",
]);
pub const APPROVAL_APPROVED: Tr = Tr::new([
    "Charged only while the game runs. You have approved this price and spending limit.",
    "Solo se cobra mientras la partida está en marcha. Ya aprobaste este precio y este límite de \
        gasto.",
    "Es wird nur berechnet, während das Spiel läuft. Du hast diesen Preis und dieses \
        Ausgabenlimit bereits bestätigt.",
    "Facturé uniquement pendant le jeu. Vous avez approuvé ce prix et cette limite de dépense.",
]);
pub const APPROVAL_PENDING: Tr = Tr::new([
    "Charged only while the game runs. You approve this price and spending limit in the lobby \
        before the game starts.",
    "Solo se cobra mientras la partida está en marcha. Apruebas este precio y este límite de \
        gasto en la sala de espera antes de que empiece la partida.",
    "Es wird nur berechnet, während das Spiel läuft. Du bestätigst diesen Preis und dieses \
        Ausgabenlimit in der Lobby, bevor das Spiel beginnt.",
    "Facturé uniquement pendant le jeu. Vous approuvez ce prix et cette limite de dépense dans le \
        salle d'attente avant le début de la partie.",
]);

/// "2 to 4 players", for an adventure that seats a range of players.
pub fn players_range(lang: Lang, min: u8, max: u8) -> String {
    match lang {
        Lang::En => format!("{min} to {max} players"),
        Lang::Es => format!("De {min} a {max} jugadores"),
        Lang::De => format!("{min} bis {max} Spieler"),
        Lang::Fr => format!("De {min} à {max} joueurs"),
    }
}

pub fn campaign_details_for(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Campaign details for {name}"),
        Lang::Es => format!("Detalles de la campaña de {name}"),
        Lang::De => format!("Kampagnendetails für {name}"),
        Lang::Fr => format!("Détails de la campagne {name}"),
    }
}

pub fn open_lobby_of(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Open the lobby of {name}"),
        Lang::Es => format!("Abrir la sala de espera de {name}"),
        Lang::De => format!("Lobby von {name} öffnen"),
        Lang::Fr => format!("Ouvrir la salle d'attente de {name}"),
    }
}

pub fn resume_aria(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Resume {name} (opens a new tab)"),
        Lang::Es => format!("Reanudar {name} (se abre en una pestaña nueva)"),
        Lang::De => format!("{name} fortsetzen (öffnet einen neuen Tab)"),
        Lang::Fr => format!("Reprendre {name} (ouvre un nouvel onglet)"),
    }
}

pub fn play_aria(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Play {name} (opens the game launcher in a new tab)"),
        Lang::Es => format!("Jugar {name} (abre el lanzador del juego en una pestaña nueva)"),
        Lang::De => format!("{name} spielen (öffnet den Spielstarter in einem neuen Tab)"),
        Lang::Fr => format!("Jouer {name} (ouvre le lanceur de jeu dans un nouvel onglet)"),
    }
}

/// "Spending limit: $25.00 for this session." (`session`) or "... per active hour."
pub fn spending_limit(lang: Lang, amount: &str, is_session: bool) -> String {
    match (lang, is_session) {
        (Lang::En, true) => format!("Spending limit: {amount} for this session."),
        (Lang::En, false) => format!("Spending limit: {amount} per active hour."),
        (Lang::Es, true) => format!("Límite de gasto: {amount} para esta sesión."),
        (Lang::Es, false) => format!("Límite de gasto: {amount} por hora activa."),
        (Lang::De, true) => format!("Ausgabenlimit: {amount} für diese Sitzung."),
        (Lang::De, false) => format!("Ausgabenlimit: {amount} pro aktiver Stunde."),
        (Lang::Fr, true) => format!("Limite de dépense : {amount} pour cette session."),
        (Lang::Fr, false) => format!("Limite de dépense : {amount} par heure active."),
    }
}

/// "Table price: up to $8.00 per active hour. <limit> <approval>"
pub fn table_price(lang: Lang, hourly: &str, limit: &str, approval: &str) -> String {
    match lang {
        Lang::En => format!("Table price: up to {hourly} per active hour. {limit} {approval}"),
        Lang::Es => {
            format!("Precio de la mesa: hasta {hourly} por hora activa. {limit} {approval}")
        }
        Lang::De => format!("Tischpreis: bis zu {hourly} pro aktiver Stunde. {limit} {approval}"),
        Lang::Fr => {
            format!("Prix de la table : jusqu'à {hourly} par heure active. {limit} {approval}")
        }
    }
}

pub fn verify_link_sent(lang: Lang, email: &str) -> String {
    match lang {
        Lang::En => format!(
            "We sent a link to {email}. Open it to finish. If nothing arrived, check your spam \
                folder or ask for a new link."
        ),
        Lang::Es => format!(
            "Enviamos un enlace a {email}. Ábrelo para terminar. Si no llegó nada, revisa tu \
                carpeta de spam o pide un enlace nuevo."
        ),
        Lang::De => format!(
            "Wir haben einen Link an {email} geschickt. Öffne ihn, um die Bestätigung \
                abzuschließen. Falls nichts angekommen ist, prüfe deinen Spam-Ordner oder fordere \
                einen neuen Link an."
        ),
        Lang::Fr => format!(
            "Nous avons envoyé un lien à {email}. Ouvrez-le pour terminer. Si rien n'est arrivé, \
                vérifiez vos indésirables ou demandez un nouveau lien."
        ),
    }
}

pub fn invitation_text(lang: Lang, campaign: &str, host: &str) -> String {
    match lang {
        Lang::En => format!("You were invited to {campaign} by {host}. Join?"),
        Lang::Es => format!("{host} te invitó a {campaign}. ¿Te unes?"),
        Lang::De => format!("{host} hat dich zu {campaign} eingeladen. Beitreten?"),
        Lang::Fr => format!("{host} vous a invité à {campaign}. Rejoindre ?"),
    }
}

pub fn planned_for(lang: Lang, when: &str) -> String {
    match lang {
        Lang::En => format!("Planned for {when}."),
        Lang::Es => format!("Programada para {when}."),
        Lang::De => format!("Geplant für {when}."),
        Lang::Fr => format!("Prévue pour {when}."),
    }
}

pub fn your_role(lang: Lang, role: &str) -> String {
    match lang {
        Lang::En => format!("Your role: {role}."),
        Lang::Es => format!("Tu rol: {role}."),
        Lang::De => format!("Deine Rolle: {role}."),
        Lang::Fr => format!("Votre rôle : {role}."),
    }
}

pub fn host_is(lang: Lang, host: &str) -> String {
    match lang {
        Lang::En => format!("Host: {host}."),
        Lang::Es => format!("Anfitrión: {host}."),
        Lang::De => format!("Gastgeber: {host}."),
        Lang::Fr => format!("Hôte : {host}."),
    }
}

pub fn last_played(lang: Lang, when: &str) -> String {
    match lang {
        Lang::En => format!("Last played {when}."),
        Lang::Es => format!("Última partida: {when}."),
        Lang::De => format!("Zuletzt gespielt: {when}."),
        Lang::Fr => format!("Dernière partie : {when}."),
    }
}

pub fn last_saved(lang: Lang, when: &str) -> String {
    match lang {
        Lang::En => format!("Last saved {when}."),
        Lang::Es => format!("Último guardado: {when}."),
        Lang::De => format!("Zuletzt gespeichert: {when}."),
        Lang::Fr => format!("Dernière sauvegarde : {when}."),
    }
}

/// "Set aside for tables: $1.00. Held for pending work: $0.00."
pub fn set_aside_and_held(lang: Lang, set_aside: &str, held: &str) -> String {
    match lang {
        Lang::En => format!("Set aside for tables: {set_aside}. Held for pending work: {held}."),
        Lang::Es => {
            format!("Reservado para mesas: {set_aside}. Reservado para trabajo pendiente: {held}.")
        }
        Lang::De => format!(
            "Für Tische reserviert: {set_aside}. Für ausstehende Arbeiten reserviert: {held}."
        ),
        Lang::Fr => format!(
            "Réservé pour les tables : {set_aside}. Réservé pour les travaux en attente : {held}."
        ),
    }
}

pub fn trial_arrives(lang: Lang, amount: &str) -> String {
    match lang {
        Lang::En => {
            format!("Your {amount} of free play credit arrives when you verify your email.")
        }
        Lang::Es => format!(
            "Tus {amount} de crédito de juego gratis llegan cuando verifiques tu correo \
                electrónico."
        ),
        Lang::De => format!(
            "Dein kostenloses Spielguthaben über {amount} kommt an, sobald du deine E-Mail-Adresse \
                bestätigst."
        ),
        Lang::Fr => format!(
            "Vos {amount} de crédit de jeu gratuit arrivent dès que vous vérifiez votre e-mail."
        ),
    }
}

pub fn trial_spent(lang: Lang, granted: &str) -> String {
    match lang {
        Lang::En => format!("You have used all {granted} of your free play credit."),
        Lang::Es => format!("Has usado todos los {granted} de tu crédito de juego gratis."),
        Lang::De => {
            format!("Du hast dein gesamtes kostenloses Spielguthaben von {granted} aufgebraucht.")
        }
        Lang::Fr => {
            format!("Vous avez utilisé la totalité de vos {granted} de crédit de jeu gratuit.")
        }
    }
}

pub const TRIAL_PENDING: Tr = Tr::new([
    "Your free play credit is being added.",
    "Tu crédito de juego gratis se está añadiendo.",
    "Dein kostenloses Spielguthaben wird gerade hinzugefügt.",
    "Votre crédit de jeu gratuit est en cours d'ajout.",
]);
pub const TRIAL_DELAYED: Tr = Tr::new([
    "Your free play credit could not be added yet. If it does not appear soon, contact support.",
    "Tu crédito de juego gratis aún no se pudo añadir. Si no aparece pronto, contacta con soporte.",
    "Dein kostenloses Spielguthaben konnte noch nicht hinzugefügt werden. Wenn es nicht bald \
        erscheint, wende dich an den Support.",
    "Votre crédit de jeu gratuit n'a pas encore pu être ajouté. S'il n'apparaît pas bientôt, \
        contactez le support.",
]);
pub const TRIAL_NOT_ELIGIBLE: Tr = Tr::new([
    "An email address this account has used already received free play credit, so none is added.",
    "Una dirección de correo que esta cuenta ya usó recibió antes crédito de juego gratis, así \
        que no se añade ninguno.",
    "Eine E-Mail-Adresse, die dieses Konto bereits verwendet hat, hat schon kostenloses \
        Spielguthaben erhalten, daher wird keines hinzugefügt.",
    "Une adresse e-mail déjà utilisée par ce compte a déjà reçu du crédit de jeu gratuit, donc \
        aucun n'est ajouté.",
]);
