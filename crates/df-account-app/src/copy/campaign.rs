//! The words of the campaign overview and the session lobby, in the four languages
//! (`planning/i18n-account-app.md`): `[English, Spanish, German, French]` per line, English the
//! source.

use std::fmt::Display;

use super::{Lang, Tr};
use crate::wire_campaign::{CampaignRole, InvitationKind, StartBlocker};

pub const SESSION: Tr = Tr::new(["Session", "Sesión", "Sitzung", "Session"]);
pub const OPENING_SESSION: Tr = Tr::new([
    "Opening the session",
    "Abriendo la sesión",
    "Sitzung wird geöffnet",
    "Ouverture de la session",
]);
pub const OPENING_CAMPAIGN: Tr = Tr::new([
    "Opening your campaign",
    "Abriendo tu campaña",
    "Deine Kampagne wird geöffnet",
    "Ouverture de votre campagne",
]);
pub const WHO_HAS_JOINED: Tr = Tr::new([
    "Who has joined",
    "Quién se ha unido",
    "Wer beigetreten ist",
    "Qui a rejoint",
]);
pub const THE_TABLE: Tr = Tr::new(["The table", "La mesa", "Der Tisch", "La table"]);
pub const GO_TO_TABLE: Tr = Tr::new([
    "Go to the table",
    "Ir a la mesa",
    "Zum Tisch gehen",
    "Aller à la table",
]);
pub const COST: Tr = Tr::new(["Cost", "Coste", "Kosten", "Coût"]);
pub const USE_YOUR_CREDIT: Tr = Tr::new([
    "Use your credit",
    "Usa tu crédito",
    "Dein Guthaben nutzen",
    "Utiliser votre crédit",
]);

pub const NOT_SAVED_YET: Tr = Tr::new([
    "Not saved yet",
    "Aún no guardado",
    "Noch nicht gespeichert",
    "Pas encore enregistré",
]);
pub const YOUR_ROLE: Tr = Tr::new(["Your role", "Tu rol", "Deine Rolle", "Votre rôle"]);
pub const LAST_SAVED: Tr = Tr::new([
    "Last saved",
    "Último guardado",
    "Zuletzt gespeichert",
    "Dernier enregistrement",
]);
pub const STORED_MEDIA: Tr = Tr::new([
    "Stored media",
    "Medios guardados",
    "Gespeicherte Medien",
    "Médias stockés",
]);
pub const NOT_AVAILABLE_NOW: Tr = Tr::new([
    "Not available right now",
    "No disponible ahora",
    "Im Moment nicht verfügbar",
    "Non disponible pour le moment",
]);
pub const YOU: Tr = Tr::new(["You", "Tú", "Du", "Vous"]);
pub const MEMBERS: Tr = Tr::new(["Members", "Miembros", "Mitglieder", "Membres"]);

pub const ROLE_HOST: Tr = Tr::new(["Host", "Anfitrión", "Gastgeber", "Hôte"]);
pub const ROLE_CO_HOST: Tr = Tr::new(["Co-host", "Coanfitrión", "Co-Gastgeber", "Co-hôte"]);
pub const ROLE_PLAYER: Tr = Tr::new(["Player", "Jugador", "Spieler", "Joueur"]);
pub const ROLE_CONTRIBUTOR: Tr =
    Tr::new(["Contributor", "Colaborador", "Unterstützer", "Contributeur"]);

pub const BLOCKER_NO_SEATED: Tr = Tr::new([
    "Nobody has taken a seat yet.",
    "Todavía nadie ha ocupado un asiento.",
    "Noch hat niemand einen Platz gewählt.",
    "Personne n'a encore pris de place.",
]);
pub const BLOCKER_FUNDING: Tr = Tr::new([
    "The table's funding is not ready yet.",
    "La financiación de la mesa aún no está lista.",
    "Die Finanzierung des Tisches ist noch nicht bereit.",
    "Le financement de la table n'est pas encore prêt.",
]);
pub const BLOCKER_NOT_IN_LOBBY: Tr = Tr::new([
    "This session is no longer in the lobby.",
    "Esta sesión ya no está en la sala de espera.",
    "Diese Sitzung ist nicht mehr in der Lobby.",
    "Cette session n'est plus dans la salle d'attente.",
]);
pub const BLOCKER_ARCHIVED: Tr = Tr::new([
    "This campaign is archived.",
    "Esta campaña está archivada.",
    "Diese Kampagne ist archiviert.",
    "Cette campagne est archivée.",
]);

pub const NO_CHARGE_UNTIL_HOST_STARTS: Tr = Tr::new([
    "No charge until the host starts, except setup jobs you approved.",
    "No se cobra nada hasta que el anfitrión inicie la partida, salvo los trabajos de preparación \
        que aprobaste.",
    "Nichts wird berechnet, bis der Gastgeber startet, außer den Einrichtungsaufgaben, die du \
        bestätigt hast.",
    "Aucun frais avant que l'hôte lance la session, sauf les tâches de préparation que vous \
        avez approuvées.",
]);
pub const WAITING_FOR_SPONSOR: Tr = Tr::new([
    "Waiting for the sponsor's funding approval.",
    "Esperando la aprobación de financiación del patrocinador.",
    "Warten auf die Finanzierungsfreigabe des Sponsors.",
    "En attente de l'approbation du financement par le parrain.",
]);
pub const NO_CHARGE_UNTIL_START: Tr = Tr::new([
    "No charge until you start the session.",
    "No se cobra nada hasta que inicies la partida.",
    "Es wird nichts berechnet, bis du die Sitzung startest.",
    "Aucun frais avant que vous lanciez la session.",
]);
pub const ADD_CREDIT_FIRST_HOUR: Tr = Tr::new([
    "Add credit to cover the first hour before starting.",
    "Añade crédito para cubrir la primera hora antes de empezar.",
    "Füge Guthaben hinzu, um die erste Stunde vor dem Start abzudecken.",
    "Ajoutez du crédit pour couvrir la première heure avant de commencer.",
]);
pub const APPROVE_CREDIT_BEFORE_START: Tr = Tr::new([
    "Approve use of your credit before starting.",
    "Aprueba el uso de tu crédito antes de empezar.",
    "Bestätige die Nutzung deines Guthabens vor dem Start.",
    "Approuvez l'utilisation de votre crédit avant de commencer.",
]);
pub const CONFIRM_CREDIT_USE: Tr = Tr::new([
    "Confirm credit use",
    "Confirmar uso del crédito",
    "Guthabennutzung bestätigen",
    "Confirmer l'utilisation du crédit",
]);

pub const CAMPAIGN_SETTINGS: Tr = Tr::new([
    "Campaign settings",
    "Ajustes de la campaña",
    "Kampagneneinstellungen",
    "Paramètres de la campagne",
]);
pub const CO_HOSTS_CAN: Tr = Tr::new([
    "What co-hosts can do",
    "Lo que pueden hacer los coanfitriones",
    "Was Co-Gastgeber tun können",
    "Ce que peuvent faire les co-hôtes",
]);
pub const CO_HOSTS_INVITE: Tr = Tr::new([
    "Co-hosts can invite people",
    "Los coanfitriones pueden invitar a personas",
    "Co-Gastgeber können Personen einladen",
    "Les co-hôtes peuvent inviter des personnes",
]);
pub const CO_HOSTS_START: Tr = Tr::new([
    "Co-hosts can start sessions",
    "Los coanfitriones pueden iniciar partidas",
    "Co-Gastgeber können Sitzungen starten",
    "Les co-hôtes peuvent lancer des sessions",
]);
pub const CO_HOSTS_EXPORT: Tr = Tr::new([
    "Co-hosts can export the campaign",
    "Los coanfitriones pueden exportar la campaña",
    "Co-Gastgeber können die Kampagne exportieren",
    "Les co-hôtes peuvent exporter la campagne",
]);
pub const WHO_PAYS: Tr = Tr::new([
    "Who pays for the table",
    "Quién paga la mesa",
    "Wer zahlt für den Tisch",
    "Qui paie la table",
]);
pub const SPONSOR_TITLE: Tr = Tr::new([
    "I will sponsor this table",
    "Yo pagaré esta mesa",
    "Ich bezahle diesen Tisch",
    "Je paierai cette table",
]);
pub const SPONSOR_DETAIL: Tr = Tr::new([
    "Your credit pays for play, and players join without paying.",
    "Tu crédito paga las partidas y los jugadores se unen sin pagar.",
    "Dein Guthaben bezahlt das Spiel, und Spieler treten ohne Zahlung bei.",
    "Votre crédit paie les parties, et les joueurs rejoignent sans payer.",
]);
pub const SHARED_POT_TITLE: Tr = Tr::new([
    "Shared session compute authorization",
    "Autorización compartida de cómputo",
    "Gemeinsame Sitzungs-Rechenautorisierung",
    "Autorisation partagée de calcul",
]);
pub const SHARED_POT_DETAIL: Tr = Tr::new([
    "Players and contributors authorize their own credit toward a shared session compute \
        authorization for the table.",
    "Jugadores y colaboradores autorizan su propio crédito en una autorización compartida de \
        cómputo para la mesa.",
    "Spieler und Unterstützer autorisieren ihr eigenes Guthaben für eine gemeinsame \
        Sitzungs-Rechenautorisierung am Tisch.",
    "Les joueurs et les contributeurs autorisent leur propre crédit dans une autorisation \
        partagée de calcul pour la table.",
]);
pub const HOW_PEOPLE_JOIN: Tr = Tr::new([
    "How people join",
    "Cómo se unen las personas",
    "Wie Personen beitreten",
    "Comment on rejoint",
]);
pub const LINK_ONLY_TITLE: Tr = Tr::new([
    "Invitation link only",
    "Solo enlace de invitación",
    "Nur Einladungslink",
    "Lien d'invitation uniquement",
]);
pub const LINK_AND_CODE_TITLE: Tr = Tr::new([
    "Invitation link and room code",
    "Enlace de invitación y código de sala",
    "Einladungslink und Raumcode",
    "Lien d'invitation et code de salle",
]);
pub const LINK_ONLY_DETAIL: Tr = Tr::new([
    "Only people you send an invitation link to can join.",
    "Solo pueden unirse las personas a las que envíes un enlace de invitación.",
    "Nur Personen, denen du einen Einladungslink schickst, können beitreten.",
    "Seules les personnes à qui vous envoyez un lien d'invitation peuvent rejoindre.",
]);
pub const LINK_AND_CODE_DETAIL: Tr = Tr::new([
    "People can also ask to join by room code. You approve each request.",
    "Las personas también pueden pedir unirse con el código de sala. Tú apruebas cada solicitud.",
    "Personen können auch per Raumcode um Beitritt bitten. Du bestätigst jede Anfrage.",
    "Les personnes peuvent aussi demander à rejoindre avec le code de salle. Vous approuvez \
        chaque demande.",
]);
pub const SAVING: Tr = Tr::new([
    "Saving...",
    "Guardando...",
    "Wird gespeichert...",
    "Enregistrement...",
]);

pub const PLAY: Tr = Tr::new(["Play", "Partida", "Spiel", "Partie"]);
pub const SESSION_OPEN: Tr = Tr::new([
    "A session is open for this campaign.",
    "Hay una sesión abierta para esta campaña.",
    "Für diese Kampagne ist eine Sitzung geöffnet.",
    "Une session est ouverte pour cette campagne.",
]);
pub const SEE_WHO_JOINED: Tr = Tr::new([
    "See who has joined",
    "Ver quién se ha unido",
    "Sehen, wer beigetreten ist",
    "Voir qui a rejoint",
]);
pub const OPEN_THE_GAME: Tr = Tr::new([
    "Open the game",
    "Abrir la partida",
    "Spiel öffnen",
    "Ouvrir la partie",
]);
pub const OPEN_LOBBY_WHEN_READY: Tr = Tr::new([
    "Open the lobby when the table is ready to gather.",
    "Abre la sala de espera cuando la mesa esté lista para reunirse.",
    "Öffne die Lobby, wenn sich der Tisch versammeln kann.",
    "Ouvrez la salle d'attente quand la table est prête à se réunir.",
]);
pub const OPEN_THE_LOBBY: Tr = Tr::new([
    "Open the lobby",
    "Abrir la sala de espera",
    "Lobby öffnen",
    "Ouvrir la salle d'attente",
]);
pub const LOBBY_NOT_OPEN: Tr = Tr::new([
    "The lobby is not open yet. The host opens it when the table is ready.",
    "La sala de espera aún no está abierta. El anfitrión la abre cuando la mesa esté lista.",
    "Die Lobby ist noch nicht geöffnet. Der Gastgeber öffnet sie, wenn der Tisch bereit ist.",
    "La salle d'attente n'est pas encore ouverte. L'hôte l'ouvre quand la table est prête.",
]);

pub const INVITE_PEOPLE: Tr = Tr::new([
    "Invite people",
    "Invitar a personas",
    "Personen einladen",
    "Inviter des personnes",
]);
pub const PLAYER_TAKES_SEAT: Tr = Tr::new([
    "A player takes a seat. A contributor joins without a seat, sees the shared session compute \
        authorization totals and can add credit.",
    "Un jugador ocupa un asiento. Un colaborador se une sin asiento, ve los totales de la \
        autorización compartida de cómputo y puede añadir crédito.",
    "Ein Spieler nimmt einen Platz ein. Ein Unterstützer tritt ohne Platz bei, sieht die Summen \
        der gemeinsamen Sitzungs-Rechenautorisierung und kann Guthaben hinzufügen.",
    "Un joueur prend une place. Un contributeur rejoint sans place, voit les totaux de \
        l'autorisation partagée de calcul et peut ajouter du crédit.",
]);
pub const CREATE_PLAYER_INVITATION: Tr = Tr::new([
    "Create player invitation",
    "Crear invitación de jugador",
    "Spielereinladung erstellen",
    "Créer une invitation de joueur",
]);
pub const CREATE_CONTRIBUTOR_INVITATION: Tr = Tr::new([
    "Create contributor invitation",
    "Crear invitación de colaborador",
    "Unterstützereinladung erstellen",
    "Créer une invitation de contributeur",
]);
pub const LINK_CREATED_ONCE: Tr = Tr::new([
    "Invitation link created. This link is shown once; copy it now.",
    "Enlace de invitación creado. Este enlace se muestra una sola vez; cópialo ahora.",
    "Einladungslink erstellt. Dieser Link wird nur einmal angezeigt; kopiere ihn jetzt.",
    "Lien d'invitation créé. Ce lien n'est affiché qu'une fois ; copiez-le maintenant.",
]);
pub const COPY_LINK: Tr = Tr::new([
    "Copy link",
    "Copiar enlace",
    "Link kopieren",
    "Copier le lien",
]);
pub const INVITATIONS_SENT: Tr = Tr::new([
    "Invitations you have sent",
    "Invitaciones que has enviado",
    "Von dir gesendete Einladungen",
    "Invitations que vous avez envoyées",
]);
pub const NO_INVITATIONS_YET: Tr = Tr::new([
    "No invitations yet.",
    "Aún no hay invitaciones.",
    "Noch keine Einladungen.",
    "Aucune invitation pour l'instant.",
]);
pub const PLAYER_INVITATION: Tr = Tr::new([
    "Player invitation",
    "Invitación de jugador",
    "Spielereinladung",
    "Invitation de joueur",
]);
pub const CONTRIBUTOR_INVITATION: Tr = Tr::new([
    "Contributor invitation",
    "Invitación de colaborador",
    "Unterstützereinladung",
    "Invitation de contributeur",
]);
pub const REVOKE: Tr = Tr::new(["Revoke", "Revocar", "Widerrufen", "Révoquer"]);

pub const ROOM_CODES_OFF: Tr = Tr::new([
    "Room codes are off for this campaign. People can only join with an invitation link.",
    "Los códigos de sala están desactivados en esta campaña. Las personas solo pueden unirse con \
        un enlace de invitación.",
    "Raumcodes sind für diese Kampagne ausgeschaltet. Personen können nur mit einem \
        Einladungslink beitreten.",
    "Les codes de salle sont désactivés pour cette campagne. Les personnes ne peuvent rejoindre \
        qu'avec un lien d'invitation.",
]);
pub const CODE_ASKS_TO_JOIN: Tr = Tr::new([
    "People who enter this code ask to join; you approve each one.",
    "Las personas que introducen este código piden unirse; tú apruebas cada una.",
    "Personen, die diesen Code eingeben, bitten um Beitritt; du bestätigst jede Anfrage.",
    "Les personnes qui saisissent ce code demandent à rejoindre ; vous approuvez chacune.",
]);
pub const ROTATE_CODE: Tr = Tr::new([
    "Rotate code",
    "Cambiar código",
    "Code erneuern",
    "Changer le code",
]);
pub const ROTATING_STOPS_OLD: Tr = Tr::new([
    "Rotating makes a new code and stops the old one working.",
    "Cambiar el código crea uno nuevo y el anterior deja de funcionar.",
    "Erneuern erzeugt einen neuen Code, und der alte funktioniert nicht mehr.",
    "Changer le code en crée un nouveau et l'ancien ne fonctionne plus.",
]);

pub const PEOPLE_ASKING: Tr = Tr::new([
    "People asking to join",
    "Personas que piden unirse",
    "Personen, die beitreten möchten",
    "Personnes qui demandent à rejoindre",
]);
pub const NOBODY_WAITING: Tr = Tr::new([
    "Nobody is waiting to join.",
    "Nadie espera para unirse.",
    "Niemand wartet auf den Beitritt.",
    "Personne n'attend pour rejoindre.",
]);
pub const APPROVE_AS_PLAYER: Tr = Tr::new([
    "Approve as player",
    "Aprobar como jugador",
    "Als Spieler freigeben",
    "Approuver comme joueur",
]);
pub const APPROVE_AS_CONTRIBUTOR: Tr = Tr::new([
    "Approve as contributor",
    "Aprobar como colaborador",
    "Als Unterstützer freigeben",
    "Approuver comme contributeur",
]);
pub const DENY: Tr = Tr::new(["Deny", "Rechazar", "Ablehnen", "Refuser"]);

pub const LEAVE_THIS_CAMPAIGN: Tr = Tr::new([
    "Leave this campaign",
    "Salir de esta campaña",
    "Diese Kampagne verlassen",
    "Quitter cette campagne",
]);
pub const LEAVE_CAMPAIGN: Tr = Tr::new([
    "Leave campaign",
    "Salir de la campaña",
    "Kampagne verlassen",
    "Quitter la campagne",
]);
pub const YES_LEAVE: Tr = Tr::new(["Yes, leave", "Sí, salir", "Ja, verlassen", "Oui, quitter"]);
pub const STAY: Tr = Tr::new(["Stay", "Quedarme", "Bleiben", "Rester"]);

/// The role's name in `lang`.
pub fn role_name(lang: Lang, role: CampaignRole) -> &'static str {
    match role {
        CampaignRole::Host => ROLE_HOST.get(lang),
        CampaignRole::CoHost => ROLE_CO_HOST.get(lang),
        CampaignRole::Player => ROLE_PLAYER.get(lang),
        CampaignRole::Contributor => ROLE_CONTRIBUTOR.get(lang),
    }
}

/// The start blocker's sentence in `lang`.
pub fn start_blocker(lang: Lang, blocker: StartBlocker) -> &'static str {
    match blocker {
        StartBlocker::NoSeatedMembers => BLOCKER_NO_SEATED.get(lang),
        StartBlocker::FundingNotReady => BLOCKER_FUNDING.get(lang),
        StartBlocker::SessionNotInLobby => BLOCKER_NOT_IN_LOBBY.get(lang),
        StartBlocker::CampaignArchived => BLOCKER_ARCHIVED.get(lang),
    }
}

/// The name of an invitation kind in `lang`.
pub fn invitation_name(lang: Lang, kind: InvitationKind) -> &'static str {
    match kind {
        InvitationKind::Player => PLAYER_INVITATION.get(lang),
        InvitationKind::Contributor => CONTRIBUTOR_INVITATION.get(lang),
    }
}

/// "Table price: ... per table-hour, at most. Available credit: ...".
pub fn table_price(lang: Lang, price: &str, available: &str) -> String {
    match lang {
        Lang::En => {
            format!("Table price: {price} per table-hour, at most. Available credit: {available}.")
        }
        Lang::Es => format!(
            "Precio de la mesa: {price} por hora de mesa como máximo. Crédito disponible: \
                {available}."
        ),
        Lang::De => format!(
            "Tischpreis: höchstens {price} pro Tischstunde. Verfügbares Guthaben: {available}."
        ),
        Lang::Fr => format!(
            "Prix de la table : {price} par heure de table au maximum. Crédit disponible : \
                {available}."
        ),
    }
}

/// "Credit use approved, up to ... for this session."
pub fn credit_approved_up_to(lang: Lang, cap: &str) -> String {
    match lang {
        Lang::En => format!("Credit use approved, up to {cap} for this session."),
        Lang::Es => format!("Uso del crédito aprobado, hasta {cap} para esta sesión."),
        Lang::De => format!("Guthabennutzung bestätigt, bis zu {cap} für diese Sitzung."),
        Lang::Fr => format!("Utilisation du crédit approuvée, jusqu'à {cap} pour cette session."),
    }
}

/// The consent checkbox: "Use my credit for this session, up to ...".
pub fn use_credit_up_to(lang: Lang, cap: &str) -> String {
    match lang {
        Lang::En => format!("Use my credit for this session, up to {cap}"),
        Lang::Es => format!("Usar mi crédito para esta sesión, hasta {cap}"),
        Lang::De => format!("Mein Guthaben für diese Sitzung nutzen, bis zu {cap}"),
        Lang::Fr => format!("Utiliser mon crédit pour cette session, jusqu'à {cap}"),
    }
}

/// "Used 1 of 4 times. Expires ...".
pub fn invitation_use(
    lang: Lang,
    uses: impl Display,
    maximum: impl Display,
    expires: &str,
) -> String {
    match lang {
        Lang::En => format!("Used {uses} of {maximum} times. Expires {expires}."),
        Lang::Es => format!("Usada {uses} de {maximum} veces. Caduca el {expires}."),
        Lang::De => format!("{uses} von {maximum} Malen genutzt. Läuft ab am {expires}."),
        Lang::Fr => format!("Utilisée {uses} fois sur {maximum}. Expire le {expires}."),
    }
}

/// The revoke button's accessible name: "Revoke: ..., expires ...". `name` keeps its own capitals.
pub fn revoke_named(lang: Lang, name: &str, expires: &str) -> String {
    match lang {
        Lang::En => format!("Revoke: {name}, expires {expires}"),
        Lang::Es => format!("Revocar: {name}, caduca el {expires}"),
        Lang::De => format!("Widerrufen: {name}, läuft am {expires} ab"),
        Lang::Fr => format!("Révoquer : {name}, expire le {expires}"),
    }
}

/// "Asked ..." with the time of the request.
pub fn asked_at(lang: Lang, when: &str) -> String {
    match lang {
        Lang::En => format!("Asked {when}"),
        Lang::Es => format!("Solicitado {when}"),
        Lang::De => format!("Angefragt {when}"),
        Lang::Fr => format!("Demandé {when}"),
    }
}

/// The approve-as-player button's accessible name: "Approve as player: ...".
pub fn approve_as_player_named(lang: Lang, who: &str) -> String {
    match lang {
        Lang::En => format!("Approve as player: {who}"),
        Lang::Es => format!("Aprobar como jugador: {who}"),
        Lang::De => format!("Als Spieler freigeben: {who}"),
        Lang::Fr => format!("Approuver comme joueur : {who}"),
    }
}

/// The approve-as-contributor button's accessible name: "Approve as contributor: ...".
pub fn approve_as_contributor_named(lang: Lang, who: &str) -> String {
    match lang {
        Lang::En => format!("Approve as contributor: {who}"),
        Lang::Es => format!("Aprobar como colaborador: {who}"),
        Lang::De => format!("Als Unterstützer freigeben: {who}"),
        Lang::Fr => format!("Approuver comme contributeur : {who}"),
    }
}

/// The deny button's accessible name: "Deny: ...".
pub fn deny_named(lang: Lang, who: &str) -> String {
    match lang {
        Lang::En => format!("Deny: {who}"),
        Lang::Es => format!("Rechazar: {who}"),
        Lang::De => format!("Ablehnen: {who}"),
        Lang::Fr => format!("Refuser : {who}"),
    }
}

/// The question before leaving: "Leave ...? You can be invited again.".
pub fn leave_question(lang: Lang, campaign_name: &str) -> String {
    match lang {
        Lang::En => format!("Leave {campaign_name}? You can be invited again."),
        Lang::Es => format!("¿Salir de {campaign_name}? Podrás volver a ser invitado."),
        Lang::De => format!("{campaign_name} verlassen? Du kannst erneut eingeladen werden."),
        Lang::Fr => format!("Quitter {campaign_name} ? Vous pourrez être à nouveau invité."),
    }
}

/// The media fact: "... MB kept, ... MB being made". Decimal commas in German and French.
pub fn storage_known(lang: Lang, kept_mb: f64, reserved_mb: f64) -> String {
    let (kept, reserved) = match lang {
        Lang::En | Lang::Es => (format!("{kept_mb:.1}"), format!("{reserved_mb:.1}")),
        Lang::De | Lang::Fr => (
            format!("{kept_mb:.1}").replace('.', ","),
            format!("{reserved_mb:.1}").replace('.', ","),
        ),
    };
    match lang {
        Lang::En => format!("{kept} MB kept, {reserved} MB being made"),
        Lang::Es => format!("{kept} MB guardados, {reserved} MB en preparación"),
        Lang::De => format!("{kept} MB gespeichert, {reserved} MB werden erstellt"),
        Lang::Fr => format!("{kept} Mo conservés, {reserved} Mo en cours de création"),
    }
}
