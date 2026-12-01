//! The words of credit activity (statements), play history and assets, in the four languages
//! (`planning/i18n-account-app.md`): `[English, Spanish, German, French]` per line, English the
//! source.

use super::{Lang, Tr};
use crate::{
    state::RangeError,
    wire::{AssetHoldState, AssetKind, LineStatus, Quantity, StatementCategory},
};

pub const AVAILABLE_TO_SPEND: Tr = Tr::new([
    "Available to spend",
    "Disponible para gastar",
    "Verfügbar zum Ausgeben",
    "Disponible à dépenser",
]);
pub const LOADING_ACTIVITY: Tr = Tr::new([
    "Loading your activity",
    "Cargando tu actividad",
    "Deine Aktivität wird geladen",
    "Chargement de votre activité",
]);
pub const CREDIT_LEDE: Tr = Tr::new([
    "Every charge and credit on your account, newest first.",
    "Cada cargo y abono de tu cuenta, del más reciente al más antiguo.",
    "Alle Belastungen und Gutschriften auf deinem Konto, die neuesten zuerst.",
    "Chaque débit et crédit de votre compte, du plus récent au plus ancien.",
]);
pub const SHOW_STATEMENT_LINES: Tr = Tr::new([
    "Show statement lines",
    "Mostrar líneas del extracto",
    "Kontobewegungen anzeigen",
    "Afficher les lignes du relevé",
]);
pub const ALL: Tr = Tr::new(["All", "Todo", "Alle", "Tout"]);
pub const TOP_UPS: Tr = Tr::new(["Top-ups", "Recargas", "Aufladungen", "Recharges"]);
pub const SPENDING: Tr = Tr::new(["Spending", "Gastos", "Ausgaben", "Dépenses"]);
pub const FROM: Tr = Tr::new(["From", "Desde", "Von", "Du"]);
pub const TO: Tr = Tr::new(["To", "Hasta", "Bis", "Au"]);
pub const APPLY: Tr = Tr::new(["Apply", "Aplicar", "Anwenden", "Appliquer"]);
pub const CLEAR_FILTERS: Tr = Tr::new([
    "Clear filters",
    "Quitar filtros",
    "Filter zurücksetzen",
    "Effacer les filtres",
]);
pub const TOPPED_UP: Tr = Tr::new(["Topped up", "Recargado", "Aufgeladen", "Rechargé"]);
pub const FREE_PLAY_CREDIT_GRANTED: Tr = Tr::new([
    "Free play credit granted",
    "Crédito de juego gratis concedido",
    "Kostenloses Spielguthaben gewährt",
    "Crédit de jeu gratuit accordé",
]);
pub const SPENT: Tr = Tr::new(["Spent", "Gastado", "Ausgegeben", "Dépensé"]);
pub const REFUNDED: Tr = Tr::new(["Refunded", "Reembolsado", "Erstattet", "Remboursé"]);
pub const BY_MONTH: Tr = Tr::new(["By month", "Por mes", "Nach Monat", "Par mois"]);
pub const MONTH: Tr = Tr::new(["Month", "Mes", "Monat", "Mois"]);
pub const FREE_PLAY: Tr = Tr::new([
    "Free play",
    "Juego gratis",
    "Kostenloses Spiel",
    "Jeu gratuit",
]);
pub const SPENT_BY_CAMPAIGN: Tr = Tr::new([
    "Spent by campaign",
    "Gastado por campaña",
    "Ausgegeben nach Kampagne",
    "Dépensé par campagne",
]);
pub const PROVISIONAL_NOTE: Tr = Tr::new([
    "Lines marked Provisional can only go down: the final amount is never higher than shown.",
    "Las líneas marcadas como Provisional solo pueden bajar: el importe final nunca es mayor que \
        el mostrado.",
    "Zeilen mit dem Vermerk Vorläufig können nur sinken: Der endgültige Betrag ist nie höher als \
        angezeigt.",
    "Les lignes marquées Provisoire ne peuvent que baisser : le montant final n'est jamais \
        supérieur à celui affiché.",
]);
pub const CHARGES_AND_CREDITS: Tr = Tr::new([
    "Charges and credits",
    "Cargos y abonos",
    "Belastungen und Gutschriften",
    "Débits et crédits",
]);
pub const WHEN: Tr = Tr::new(["When", "Cuándo", "Wann", "Quand"]);
pub const WHAT: Tr = Tr::new(["What", "Qué", "Was", "Quoi"]);
pub const AMOUNT: Tr = Tr::new(["Amount", "Importe", "Betrag", "Montant"]);
pub const SHOW_OLDER: Tr = Tr::new([
    "Show older",
    "Mostrar anteriores",
    "Ältere anzeigen",
    "Voir les plus anciennes",
]);
pub const LOADING_OLDER_LINES: Tr = Tr::new([
    "Loading older lines",
    "Cargando líneas anteriores",
    "Ältere Zeilen werden geladen",
    "Chargement des lignes plus anciennes",
]);
pub const DOWNLOAD_ROWS_CSV: Tr = Tr::new([
    "Download these rows (CSV)",
    "Descargar estas filas (CSV)",
    "Diese Zeilen herunterladen (CSV)",
    "Télécharger ces lignes (CSV)",
]);
pub const CSV_LOADED_ROWS_ONLY: Tr = Tr::new([
    "The file holds only the rows loaded above; press Show older first to include earlier ones.",
    "El archivo solo incluye las filas cargadas arriba; pulsa primero Mostrar anteriores para \
        incluir las anteriores.",
    "Die Datei enthält nur die oben geladenen Zeilen; drücke zuerst Ältere anzeigen, um auch \
        frühere einzuschließen.",
    "Le fichier ne contient que les lignes chargées ci-dessus ; appuyez d'abord sur Voir les plus \
        anciennes pour inclure les précédentes.",
]);
pub const NO_STATEMENT_MATCHES: Tr = Tr::new([
    "Nothing matches these filters.",
    "Ningún movimiento coincide con estos filtros.",
    "Nichts entspricht diesen Filtern.",
    "Aucune ligne ne correspond à ces filtres.",
]);
pub const NO_CHARGES_YET: Tr = Tr::new([
    "No charges yet. Your first session will appear here.",
    "Aún no hay cargos. Tu primera sesión aparecerá aquí.",
    "Noch keine Belastungen. Deine erste Sitzung erscheint hier.",
    "Aucun débit pour l'instant. Votre première session apparaîtra ici.",
]);
pub const PROVISIONAL: Tr = Tr::new([
    "Provisional: can only go down",
    "Provisional: solo puede bajar",
    "Vorläufig: kann nur sinken",
    "Provisoire : ne peut que baisser",
]);
pub const FINAL: Tr = Tr::new(["Final", "Final", "Endgültig", "Définitif"]);
pub const PENDING: Tr = Tr::new(["Pending", "Pendiente", "Ausstehend", "En attente"]);
pub const CATEGORY_TABLE_TIME: Tr = Tr::new([
    "Active table time",
    "Tiempo de mesa activo",
    "Aktive Tischzeit",
    "Temps de table actif",
]);
pub const CATEGORY_NARRATION: Tr = Tr::new([
    "Spoken narration",
    "Narración hablada",
    "Gesprochene Erzählung",
    "Narration parlée",
]);
pub const CATEGORY_SCENE_IMAGE: Tr = Tr::new([
    "Scene picture",
    "Imagen de escena",
    "Szenenbild",
    "Image de scène",
]);
pub const CATEGORY_PORTRAIT: Tr = Tr::new([
    "Character portrait",
    "Retrato de personaje",
    "Charakterporträt",
    "Portrait de personnage",
]);
pub const CATEGORY_MUSIC: Tr = Tr::new(["Music", "Música", "Musik", "Musique"]);
pub const CATEGORY_PURCHASE: Tr = Tr::new([
    "Credit added",
    "Crédito añadido",
    "Guthaben aufgeladen",
    "Crédit ajouté",
]);
pub const CATEGORY_TRIAL_CREDIT: Tr = Tr::new([
    "Free play credit",
    "Crédito de juego gratis",
    "Kostenloses Spielguthaben",
    "Crédit de jeu gratuit",
]);
pub const CATEGORY_GOODWILL_CREDIT: Tr = Tr::new([
    "Credit from support",
    "Crédito de soporte",
    "Guthaben vom Support",
    "Crédit du support",
]);
pub const CATEGORY_TECHNICAL_CREDIT: Tr = Tr::new([
    "Technical problem, credited",
    "Problema técnico, abonado",
    "Technisches Problem, gutgeschrieben",
    "Problème technique, crédité",
]);
pub const CATEGORY_REFUND: Tr = Tr::new([
    "Refund to your card",
    "Reembolso a tu tarjeta",
    "Erstattung auf deine Karte",
    "Remboursement sur votre carte",
]);
pub const CAMPAIGN_PREFIX: Tr = Tr::new(["Campaign", "Campaña", "Kampagne", "Campagne"]);
pub const PLAY_HISTORY_LEDE: Tr = Tr::new([
    "Every table session you took part in, newest first.",
    "Cada sesión de mesa en la que participaste, de la más reciente a la más antigua.",
    "Jede Tischsitzung, an der du teilgenommen hast, die neueste zuerst.",
    "Chaque session de table à laquelle vous avez participé, de la plus récente à la plus \
        ancienne.",
]);
pub const LOADING_PLAY_HISTORY: Tr = Tr::new([
    "Loading your play history",
    "Cargando tu historial de partidas",
    "Dein Spielverlauf wird geladen",
    "Chargement de votre historique de parties",
]);
pub const NOT_PLAYED_YET: Tr = Tr::new([
    "You have not played a session yet.",
    "Todavía no has jugado ninguna sesión.",
    "Du hast noch keine Sitzung gespielt.",
    "Vous n'avez encore joué aucune session.",
]);
pub const SHARE_SESSION: Tr = Tr::new([
    "Share session",
    "Compartir sesión",
    "Sitzung teilen",
    "Partager la session",
]);
pub const LOADING_OLDER_SESSIONS: Tr = Tr::new([
    "Loading older sessions",
    "Cargando sesiones anteriores",
    "Ältere Sitzungen werden geladen",
    "Chargement des sessions plus anciennes",
]);
pub const LOADING_ASSETS: Tr = Tr::new([
    "Loading your assets",
    "Cargando tus recursos",
    "Deine Medien werden geladen",
    "Chargement de vos ressources",
]);
pub const ASSETS_LEDE: Tr = Tr::new([
    "Pictures, music and video made for your tables.",
    "Imágenes, música y vídeo creados para tus mesas.",
    "Bilder, Musik und Videos für deine Tische.",
    "Images, musique et vidéos créées pour vos tables.",
]);
pub const SHOW_KINDS_OF_MEDIA: Tr = Tr::new([
    "Show kinds of media",
    "Mostrar tipos de medios",
    "Medienarten anzeigen",
    "Afficher les types de médias",
]);
pub const ALL_KINDS: Tr = Tr::new([
    "All kinds",
    "Todos los tipos",
    "Alle Arten",
    "Tous les types",
]);
pub const PORTRAITS: Tr = Tr::new(["Portraits", "Retratos", "Porträts", "Portraits"]);
pub const SCENE_PICTURES: Tr = Tr::new([
    "Scene pictures",
    "Imágenes de escena",
    "Szenenbilder",
    "Images de scène",
]);
pub const MUSIC_FILTER: Tr = Tr::new(["Music", "Música", "Musik", "Musique"]);
pub const VIDEO_FILTER: Tr = Tr::new(["Video", "Vídeo", "Video", "Vidéo"]);
pub const LOADING_MORE_ASSETS: Tr = Tr::new([
    "Loading more assets",
    "Cargando más recursos",
    "Weitere Medien werden geladen",
    "Chargement d'autres ressources",
]);
pub const SHOW_MORE: Tr = Tr::new(["Show more", "Mostrar más", "Mehr anzeigen", "Afficher plus"]);
pub const NO_ASSETS_YET: Tr = Tr::new([
    "Nothing has been made yet. Pictures, music and video from your tables will appear here.",
    "Todavía no se ha creado nada. Las imágenes, la música y los vídeos de tus mesas aparecerán \
        aquí.",
    "Noch nichts erstellt. Bilder, Musik und Videos aus deinen Tischen erscheinen hier.",
    "Rien n'a encore été créé. Les images, la musique et les vidéos de vos tables apparaîtront \
        ici.",
]);
pub const SHOW_ALL_KINDS: Tr = Tr::new([
    "Show all kinds",
    "Mostrar todos los tipos",
    "Alle Arten anzeigen",
    "Afficher tous les types",
]);
pub const KIND_PORTRAIT: Tr = Tr::new(["Portrait", "Retrato", "Porträt", "Portrait"]);
pub const KIND_SCENE: Tr = Tr::new([
    "Scene picture",
    "Imagen de escena",
    "Szenenbild",
    "Image de scène",
]);
pub const KIND_MUSIC: Tr = Tr::new(["Music", "Música", "Musik", "Musique"]);
pub const KIND_VIDEO: Tr = Tr::new(["Video", "Vídeo", "Video", "Vidéo"]);
pub const PLURAL_PORTRAITS: Tr = Tr::new(["portraits", "retratos", "Porträts", "portraits"]);
pub const PLURAL_SCENE_PICTURES: Tr = Tr::new([
    "scene pictures",
    "imágenes de escena",
    "Szenenbilder",
    "images de scène",
]);
pub const PLURAL_MUSIC_TRACKS: Tr = Tr::new([
    "music tracks",
    "pistas de música",
    "Musikstücke",
    "pistes musicales",
]);
pub const PLURAL_VIDEOS: Tr = Tr::new(["videos", "vídeos", "Videos", "vidéos"]);
pub const HOLD_READY: Tr = Tr::new(["Ready", "Listo", "Bereit", "Prêt"]);
pub const HOLD_ON_HOLD: Tr = Tr::new(["On hold", "En revisión", "In Prüfung", "En vérification"]);
pub const HOLD_RETAINED: Tr = Tr::new([
    "Kept for retention",
    "Conservado para retención",
    "Zur Aufbewahrung gespeichert",
    "Conservé pour rétention",
]);
pub const NO_CAMPAIGN: Tr = Tr::new([
    "No campaign",
    "Sin campaña",
    "Keine Kampagne",
    "Aucune campagne",
]);
pub const VIEW: Tr = Tr::new(["View", "Ver", "Ansehen", "Voir"]);
pub const PLAY: Tr = Tr::new(["Play", "Reproducir", "Abspielen", "Lire"]);
pub const RANGE_FROM_NOT_A_DATE: Tr = Tr::new([
    "Choose a real date for From.",
    "Elige una fecha válida en Desde.",
    "Wähle ein gültiges Datum für „Von“.",
    "Choisissez une date valide pour « Du ».",
]);
pub const RANGE_TO_NOT_A_DATE: Tr = Tr::new([
    "Choose a real date for To.",
    "Elige una fecha válida en Hasta.",
    "Wähle ein gültiges Datum für „Bis“.",
    "Choisissez une date valide pour « Au ».",
]);
pub const RANGE_REVERSED: Tr = Tr::new([
    "The From date must not be after the To date.",
    "La fecha de Desde no puede ser posterior a la de Hasta.",
    "Das Datum „Von“ darf nicht nach dem Datum „Bis“ liegen.",
    "La date « Du » ne doit pas être postérieure à la date « Au ».",
]);

/// The category of a statement line, in the page's language.
pub fn category_name(lang: Lang, category: StatementCategory) -> &'static str {
    match category {
        StatementCategory::TableTime => CATEGORY_TABLE_TIME,
        StatementCategory::Narration => CATEGORY_NARRATION,
        StatementCategory::SceneImage => CATEGORY_SCENE_IMAGE,
        StatementCategory::Portrait => CATEGORY_PORTRAIT,
        StatementCategory::Music => CATEGORY_MUSIC,
        StatementCategory::Purchase => CATEGORY_PURCHASE,
        StatementCategory::TrialCredit => CATEGORY_TRIAL_CREDIT,
        StatementCategory::GoodwillCredit => CATEGORY_GOODWILL_CREDIT,
        StatementCategory::TechnicalCredit => CATEGORY_TECHNICAL_CREDIT,
        StatementCategory::Refund => CATEGORY_REFUND,
    }
    .get(lang)
}

/// The quantity a statement line bought (time, audio or pictures), or nothing.
pub fn quantity(lang: Lang, quantity: Quantity) -> Option<String> {
    match quantity {
        Quantity::None => None,
        Quantity::Seconds { seconds } => Some(crate::money::duration(seconds)),
        Quantity::AudioTenthsOfMinute { tenths } => Some(match lang {
            Lang::En => format!("{}.{} audio minutes", tenths / 10, tenths % 10),
            Lang::Es => format!("{},{} minutos de audio", tenths / 10, tenths % 10),
            Lang::De => format!("{},{} Audiominuten", tenths / 10, tenths % 10),
            Lang::Fr => format!("{},{} minutes audio", tenths / 10, tenths % 10),
        }),
        Quantity::Images { count } => Some(match (lang, count) {
            (Lang::En, 1) => "1 picture".to_owned(),
            (Lang::En, _) => format!("{count} pictures"),
            (Lang::Es, 1) => "1 imagen".to_owned(),
            (Lang::Es, _) => format!("{count} imágenes"),
            (Lang::De, 1) => "1 Bild".to_owned(),
            (Lang::De, _) => format!("{count} Bilder"),
            (Lang::Fr, 1) => "1 image".to_owned(),
            (Lang::Fr, _) => format!("{count} images"),
        }),
    }
}

/// The status pill of a statement line.
pub fn line_status(lang: Lang, status: LineStatus) -> &'static str {
    match status {
        LineStatus::Settled => FINAL,
        LineStatus::Provisional => PROVISIONAL,
        LineStatus::Pending => PENDING,
        LineStatus::Refunded => REFUNDED,
    }
    .get(lang)
}

/// `Campaign: The Keep` under a statement line.
pub fn campaign_line(lang: Lang, campaign: &str) -> String {
    match lang {
        Lang::En => format!("Campaign: {campaign}"),
        Lang::Es => format!("Campaña: {campaign}"),
        Lang::De => format!("Kampagne: {campaign}"),
        Lang::Fr => format!("Campagne : {campaign}"),
    }
}

/// The message for a date the filter cannot use.
pub fn range_error(lang: Lang, error: RangeError) -> &'static str {
    match error {
        RangeError::FromNotADate => RANGE_FROM_NOT_A_DATE,
        RangeError::ToNotADate => RANGE_TO_NOT_A_DATE,
        RangeError::Reversed => RANGE_REVERSED,
    }
    .get(lang)
}

/// When a session started and ended (or not), how long it ran, who played and what it cost.
pub fn session_meta(lang: Lang, when: &str, duration: &str, players: &str, spent: &str) -> String {
    match lang {
        Lang::En => format!("{when}. {duration} played. {players}. {spent} spent."),
        Lang::Es => format!("{when}. {duration} jugado. {players}. {spent} gastado."),
        Lang::De => format!("{when}. {duration} gespielt. {players}. {spent} ausgegeben."),
        Lang::Fr => format!("{when}. {duration} joué. {players}. {spent} dépensé."),
    }
}

/// A session that has not ended: its start, then that it is still going.
pub fn still_playing(lang: Lang, started: &str) -> String {
    match lang {
        Lang::En => format!("{started}, still playing"),
        Lang::Es => format!("{started}, aún en curso"),
        Lang::De => format!("{started}, läuft noch"),
        Lang::Fr => format!("{started}, en cours"),
    }
}

/// The accessible name of a session's share link.
pub fn share_session_name(lang: Lang, campaign: &str, started: &str) -> String {
    match lang {
        Lang::En => format!("Share session: {campaign}, {started}"),
        Lang::Es => format!("Compartir sesión: {campaign}, {started}"),
        Lang::De => format!("Sitzung teilen: {campaign}, {started}"),
        Lang::Fr => format!("Partager la session : {campaign}, {started}"),
    }
}

/// `3 assets in total.`
pub fn assets_in_total(lang: Lang, total: u64) -> String {
    match (lang, total) {
        (Lang::En, _) => format!("{total} assets in total."),
        (Lang::Es, 1) => "1 recurso en total.".to_owned(),
        (Lang::Es, _) => format!("{total} recursos en total."),
        (Lang::De, 1) => "1 Medium insgesamt.".to_owned(),
        (Lang::De, _) => format!("{total} Medien insgesamt."),
        (Lang::Fr, 1) => "1 ressource au total.".to_owned(),
        (Lang::Fr, _) => format!("{total} ressources au total."),
    }
}

/// `You have no portraits yet.` for a kind with nothing in it.
pub fn no_assets_of_kind(lang: Lang, kind: AssetKind) -> String {
    let plural = asset_kind_plural(lang, kind);
    match lang {
        Lang::En => format!("You have no {plural} yet."),
        Lang::Es => format!("Todavía no tienes {plural}."),
        Lang::De => format!("Du hast noch keine {plural}."),
        Lang::Fr => format!("Vous n'avez pas encore de {plural}."),
    }
}

/// The name of an asset's kind, singular.
pub fn asset_kind_name(lang: Lang, kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Portrait => KIND_PORTRAIT,
        AssetKind::Scene => KIND_SCENE,
        AssetKind::Music => KIND_MUSIC,
        AssetKind::Video => KIND_VIDEO,
    }
    .get(lang)
}

/// The name of an asset's kind, plural (for the empty kind filter).
pub fn asset_kind_plural(lang: Lang, kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Portrait => PLURAL_PORTRAITS,
        AssetKind::Scene => PLURAL_SCENE_PICTURES,
        AssetKind::Music => PLURAL_MUSIC_TRACKS,
        AssetKind::Video => PLURAL_VIDEOS,
    }
    .get(lang)
}

/// The hold pill of an asset that is not ready.
pub fn asset_hold_name(lang: Lang, state: AssetHoldState) -> &'static str {
    match state {
        AssetHoldState::Ready => HOLD_READY,
        AssetHoldState::Held => HOLD_ON_HOLD,
        AssetHoldState::Retained => HOLD_RETAINED,
    }
    .get(lang)
}

/// `Campaign. Made 24 Oct 2026, 21:05. 1.2 MB.` under an asset.
pub fn asset_meta(lang: Lang, campaign: &str, made: &str, size: &str) -> String {
    match lang {
        Lang::En => format!("{campaign}. Made {made}. {size}."),
        Lang::Es => format!("{campaign}. Creado el {made}. {size}."),
        Lang::De => format!("{campaign}. Erstellt am {made}. {size}."),
        Lang::Fr => format!("{campaign}. Créé le {made}. {size}."),
    }
}

/// The accessible name of an asset's View or Play link.
pub fn asset_action_name(lang: Lang, verb: &str, kind: &str, campaign: &str, made: &str) -> String {
    match lang {
        Lang::En => format!("{verb} {kind} from {campaign}, made {made}"),
        Lang::Es => format!("{verb} {kind} de {campaign}, creado el {made}"),
        Lang::De => format!("{verb}: {kind} aus {campaign}, erstellt am {made}"),
        Lang::Fr => format!("{verb} {kind} de {campaign}, créé le {made}"),
    }
}
