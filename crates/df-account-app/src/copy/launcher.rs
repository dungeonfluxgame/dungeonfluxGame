//! The words of the game launcher and the play page, in the four languages
//! (`planning/i18n-account-app.md`): `[English, Spanish, German, French]` per line, English the
//! source.

use std::fmt::Display;

use super::{Lang, Tr};
use crate::wire_campaign::{PlacementFailureKey, StartReasonKey, StartStage};

pub const BACK_TO_GAMES: Tr = Tr::new([
    "Back to your games",
    "Volver a tus partidas",
    "Zurück zu deinen Spielen",
    "Retour à vos parties",
]);
pub const DISMISS: Tr = Tr::new(["Dismiss", "Descartar", "Ausblenden", "Ignorer"]);
pub const RECONNECTING: Tr = Tr::new([
    "Reconnecting...",
    "Reconectando...",
    "Verbindung wird wiederhergestellt...",
    "Reconnexion...",
]);
pub const SET_UP_FUNDING: Tr = Tr::new([
    "Set up funding",
    "Configurar la financiación",
    "Finanzierung einrichten",
    "Configurer le financement",
]);
pub const SET_UP_FUNDING_FIRST: Tr = Tr::new([
    "Set up funding first",
    "Configura primero la financiación",
    "Richte zuerst die Finanzierung ein",
    "Configurez d'abord le financement",
]);
pub const GETTING_YOUR_TABLE_READY: Tr = Tr::new([
    "Getting your table ready",
    "Preparando tu mesa",
    "Dein Tisch wird vorbereitet",
    "Préparation de votre table",
]);
pub const YOUR_GAME_IS_SAVED: Tr = Tr::new([
    "Your game is saved.",
    "Tu partida está guardada.",
    "Dein Spiel ist gespeichert.",
    "Votre partie est enregistrée.",
]);
pub const THE_HOST_CAN_RESTART: Tr = Tr::new([
    "The host can restart it.",
    "El anfitrión puede reiniciarla.",
    "Der Gastgeber kann ihn neu starten.",
    "L'hôte peut la redémarrer.",
]);
pub const LINKS_MAY_BE_OLD: Tr = Tr::new([
    "These links may be out of date. Reconnecting...",
    "Es posible que estos enlaces no estén al día. Reconectando...",
    "Diese Links sind vielleicht veraltet. Verbindung wird wiederhergestellt...",
    "Ces liens sont peut-être périmés. Reconnexion...",
]);
pub const OPEN_ON_YOUR_TV: Tr = Tr::new([
    "Open on your TV",
    "Abrir en tu televisor",
    "Auf deinem Fernseher öffnen",
    "Ouvrir sur votre télévision",
]);

// The game launcher tab (`launcher_new`).
pub const CONFIRM_EMAIL_FIRST: Tr = Tr::new([
    "Confirm your email address first: the link is in the email we sent you.",
    "Confirma primero tu correo: el enlace está en el correo que te enviamos.",
    "Bestätige zuerst deine E-Mail-Adresse: Den Link findest du in der E-Mail, die wir dir \
        geschickt haben.",
    "Confirmez d'abord votre adresse e-mail : le lien se trouve dans le message que nous vous \
        avons envoyé.",
]);
pub const SETTING_UP_YOUR_TABLE: Tr = Tr::new([
    "Setting up your table",
    "Preparando tu mesa",
    "Dein Tisch wird eingerichtet",
    "Préparation de votre table",
]);
pub const RESUME_OPEN_TABLE: Tr = Tr::new([
    "Resume your open table",
    "Retomar tu mesa abierta",
    "Deinen offenen Tisch fortsetzen",
    "Reprendre votre table ouverte",
]);
pub const THIS_ADVENTURE: Tr = Tr::new([
    "this adventure",
    "esta aventura",
    "dieses Abenteuer",
    "cette aventure",
]);
pub const START_YOUR_TABLE: Tr = Tr::new([
    "Start your table",
    "Abre tu mesa",
    "Starte deinen Tisch",
    "Lancez votre table",
]);
pub const START_YOUR_TABLE_TEXT: Tr = Tr::new([
    "Start opens your table here, where you set up the game before anyone joins.",
    "Empezar abre tu mesa aquí, donde preparas la partida antes de que se una nadie.",
    "Mit Starten öffnet sich dein Tisch hier, wo du das Spiel einrichtest, bevor jemand beitritt.",
    "Lancer ouvre votre table ici, où vous préparez la partie avant que quiconque ne rejoigne.",
]);
pub const START: Tr = Tr::new(["Start", "Empezar", "Starten", "Lancer"]);
pub const FINISH_CLOSING_TABLE: Tr = Tr::new([
    "Finish closing your open table",
    "Termina de cerrar tu mesa abierta",
    "Schließe deinen offenen Tisch ab",
    "Terminez la fermeture de votre table ouverte",
]);
pub const FINISH_CLOSING_TABLE_TEXT: Tr = Tr::new([
    "We could not confirm whether your open table was closed. Repeat the same step to finish it; \
        nothing happens twice.",
    "No pudimos confirmar si tu mesa abierta se cerró. Repite el mismo paso para terminarlo; nada \
        se hace dos veces.",
    "Wir konnten nicht bestätigen, ob dein offener Tisch geschlossen wurde. Wiederhole denselben \
        Schritt, um ihn abzuschließen; nichts geschieht doppelt.",
    "Nous n'avons pas pu confirmer si votre table ouverte a été fermée. Refaites la même étape \
        pour la terminer ; rien ne se fait deux fois.",
]);

/// "Close the open table and start {adventure}".
pub fn close_open_table_and_start(lang: Lang, adventure: &str) -> String {
    match lang {
        Lang::En => format!("Close the open table and start {adventure}"),
        Lang::Es => format!("Cerrar la mesa abierta y empezar {adventure}"),
        Lang::De => format!("Den offenen Tisch schließen und {adventure} starten"),
        Lang::Fr => format!("Fermer la table ouverte et lancer {adventure}"),
    }
}

/// "Repeat: close the open table and start {adventure}".
pub fn repeat_close_and_start(lang: Lang, adventure: &str) -> String {
    match lang {
        Lang::En => format!("Repeat: close the open table and start {adventure}"),
        Lang::Es => format!("Repetir: cerrar la mesa abierta y empezar {adventure}"),
        Lang::De => format!("Wiederholen: den offenen Tisch schließen und {adventure} starten"),
        Lang::Fr => format!("Recommencer : fermer la table ouverte et lancer {adventure}"),
    }
}

// The settings before the game (`settings_panel`).
pub const BEFORE_YOU_START: Tr = Tr::new([
    "Before you start",
    "Antes de empezar",
    "Vor dem Start",
    "Avant de commencer",
]);
pub const GAME_SETTINGS: Tr = Tr::new([
    "Game settings",
    "Ajustes de la partida",
    "Spieleinstellungen",
    "Réglages de la partie",
]);
pub const GETTING_GAME_SETTINGS: Tr = Tr::new([
    "Getting the game settings",
    "Cargando los ajustes de la partida",
    "Die Spieleinstellungen werden geladen",
    "Chargement des réglages de la partie",
]);
pub const SETTINGS_KEPT_WITH_CAMPAIGN: Tr = Tr::new([
    "Story, picture quality, video, session zero, and lines and veils are kept with your \
        campaign; tables do not use them yet.",
    "La historia, la calidad de imagen, el vídeo, la sesión cero y las líneas y velos se guardan \
        con tu campaña; las mesas todavía no los usan.",
    "Geschichte, Bildqualität, Video, Session Zero sowie Grenzen und Schleier werden mit deiner \
        Kampagne gespeichert; Tische nutzen sie noch nicht.",
    "L'histoire, la qualité d'image, la vidéo, la séance zéro, ainsi que les lignes et les voiles \
        sont conservés avec votre campagne ; les tables ne les utilisent pas encore.",
]);
pub const SAVED_FOR_CAMPAIGN: Tr = Tr::new([
    "Saved for this campaign.",
    "Guardado para esta campaña.",
    "Für diese Kampagne gespeichert.",
    "Enregistré pour cette campagne.",
]);
pub const SOUND_AND_PICTURES: Tr = Tr::new([
    "Sound and pictures",
    "Sonido e imágenes",
    "Ton und Bilder",
    "Son et images",
]);
pub const SAVE_SOUND_AND_PICTURES: Tr = Tr::new([
    "Save sound and pictures",
    "Guardar sonido e imágenes",
    "Ton und Bilder speichern",
    "Enregistrer son et images",
]);
pub const SAVING: Tr = Tr::new(["Saving", "Guardando", "Wird gespeichert", "Enregistrement"]);
pub const SET_BEFORE_THE_GAME: Tr = Tr::new([
    "Set before the game",
    "Se configura antes de la partida",
    "Vor der Partie festgelegt",
    "Réglé avant la partie",
]);
pub const SAVING_SETTINGS: Tr = Tr::new([
    "Saving settings",
    "Guardando ajustes",
    "Einstellungen werden gespeichert",
    "Enregistrement des réglages",
]);
pub const CAN_CHANGE_WHILE_RUNNING: Tr = Tr::new([
    "These can change while the game runs.",
    "Esto puede cambiar mientras la partida está en curso.",
    "Das kann sich ändern, während das Spiel läuft.",
    "Ces réglages peuvent changer pendant la partie.",
]);
pub const STORY_AND_SOUND: Tr = Tr::new([
    "Story and sound",
    "Historia y sonido",
    "Geschichte und Ton",
    "Histoire et son",
]);
pub const CONTENT_RATING: Tr = Tr::new([
    "Content rating",
    "Clasificación de contenido",
    "Altersfreigabe",
    "Classification du contenu",
]);
pub const TEEN: Tr = Tr::new(["Teen", "Adolescente", "Jugendlich", "Adolescent"]);
pub const TEEN_DETAIL: Tr = Tr::new([
    "No gore or strong language, and flirting stays light.",
    "Sin gore ni lenguaje fuerte, y el coqueteo se mantiene suave.",
    "Kein Gore und keine derben Ausdrücke, Flirten bleibt dezent.",
    "Ni gore ni langage fort, et le flirt reste léger.",
]);
pub const MATURE: Tr = Tr::new(["Mature", "Adulto", "Erwachsen", "Adulte"]);
pub const MATURE_DETAIL: Tr = Tr::new([
    "For adults: gore, strong language and frank flirting can appear.",
    "Para adultos: pueden aparecer gore, lenguaje fuerte y coqueteo explícito.",
    "Für Erwachsene: Gore, derbe Sprache und offenes Flirten können vorkommen.",
    "Pour adultes : gore, langage fort et flirt franc peuvent apparaître.",
]);
pub const STORYTELLER: Tr = Tr::new([
    "Storyteller: an AI narrator tells the story in its own words",
    "Narrador: una IA cuenta la historia con sus propias palabras",
    "Erzähler: eine KI erzählt die Geschichte mit eigenen Worten",
    "Conteur : une IA narratrice raconte l'histoire avec ses propres mots",
]);
pub const STORY_MEMORY: Tr = Tr::new([
    "Story memory: the storyteller remembers earlier scenes and characters",
    "Memoria de la historia: el narrador recuerda escenas y personajes anteriores",
    "Geschichtengedächtnis: der Erzähler erinnert sich an frühere Szenen und Figuren",
    "Mémoire du récit : le conteur se souvient des scènes et personnages précédents",
]);
pub const NARRATION_VOICES: Tr = Tr::new([
    "Narration voices: the story and characters are spoken aloud on the TV",
    "Voces de narración: la historia y los personajes se leen en voz alta en el televisor",
    "Erzählstimmen: Geschichte und Figuren werden auf dem Fernseher laut vorgelesen",
    "Voix du récit : l'histoire et les personnages sont lus à voix haute sur la télévision",
]);
pub const MUSIC: Tr = Tr::new([
    "Music made for each place, on the TV",
    "Música compuesta para cada lugar, en el televisor",
    "Musik für jeden Ort, auf dem Fernseher",
    "Musique composée pour chaque lieu, sur la télévision",
]);
pub const TALK_TO_CHARACTERS: Tr = Tr::new([
    "Talk to characters: players hold to speak on their phones",
    "Hablar con personajes: los jugadores mantienen pulsado para hablar en sus teléfonos",
    "Mit Figuren sprechen: Spieler halten gedrückt, um auf ihrem Handy zu sprechen",
    "Parler aux personnages : les joueurs maintiennent l'appui pour parler sur leur téléphone",
]);
pub const NUMBERED_CHOICES: Tr = Tr::new([
    "Numbered choices on the TV",
    "Opciones numeradas en el televisor",
    "Nummerierte Auswahl auf dem Fernseher",
    "Choix numérotés sur la télévision",
]);
pub const PICTURES_AND_VIDEO: Tr = Tr::new([
    "Pictures and video",
    "Imágenes y vídeo",
    "Bilder und Video",
    "Images et vidéo",
]);
pub const SCENE_PICTURES: Tr = Tr::new([
    "Scene pictures: new pictures of people and places as the story goes",
    "Imágenes de escena: imágenes nuevas de personas y lugares a medida que avanza la historia",
    "Szenenbilder: neue Bilder von Menschen und Orten, während die Geschichte fortschreitet",
    "Images de scène : de nouvelles images de personnes et de lieux au fil du récit",
]);
pub const PICTURE_QUALITY: Tr = Tr::new([
    "Picture quality",
    "Calidad de imagen",
    "Bildqualität",
    "Qualité d'image",
]);
pub const LOW: Tr = Tr::new(["Low", "Baja", "Niedrig", "Basse"]);
pub const LOW_DETAIL: Tr = Tr::new([
    "Fastest and cheapest.",
    "La más rápida y económica.",
    "Am schnellsten und günstigsten.",
    "La plus rapide et la moins chère.",
]);
pub const MEDIUM: Tr = Tr::new(["Medium", "Media", "Mittel", "Moyenne"]);
pub const MEDIUM_DETAIL: Tr = Tr::new([
    "The usual balance.",
    "El equilibrio habitual.",
    "Das übliche Gleichgewicht.",
    "L'équilibre habituel.",
]);
pub const HIGH: Tr = Tr::new(["High", "Alta", "Hoch", "Haute"]);
pub const HIGH_DETAIL: Tr = Tr::new([
    "Sharper pictures that take longer and cost more.",
    "Imágenes más nítidas que tardan más y cuestan más.",
    "Schärfere Bilder, die länger dauern und mehr kosten.",
    "Images plus nettes, qui prennent plus de temps et coûtent plus cher.",
]);
pub const SCENE_VIDEO: Tr = Tr::new([
    "Scene video: short clips for story moments and the last hit of a fight (costs much more than \
        pictures)",
    "Vídeo de escena: clips cortos para momentos clave y el golpe final de una pelea (cuesta \
        mucho más que las imágenes)",
    "Szenenvideo: kurze Clips für Story-Momente und den letzten Treffer eines Kampfes (kostet \
        deutlich mehr als Bilder)",
    "Vidéo de scène : courts clips pour les moments clés et le dernier coup d'un combat (coûte \
        beaucoup plus que les images)",
]);
pub const SESSION_ZERO: Tr =
    Tr::new(["Session zero", "Sesión cero", "Session Zero", "Séance zéro"]);
pub const TONE: Tr = Tr::new(["Tone", "Tono", "Ton", "Ton"]);
pub const HEROIC: Tr = Tr::new(["Heroic", "Heroico", "Heroisch", "Héroïque"]);
pub const HEROIC_DETAIL: Tr = Tr::new([
    "Bold heroes, clear stakes, victories worth cheering.",
    "Héroes valientes, apuestas claras y victorias que merecen aplausos.",
    "Mutige Helden, klare Einsätze, Siege, die man feiern will.",
    "Héros audacieux, enjeux clairs, victoires dignes d'être célébrées.",
]);
pub const GRIM: Tr = Tr::new(["Grim", "Sombrío", "Düster", "Sombre"]);
pub const GRIM_DETAIL: Tr = Tr::new([
    "Hard choices, real danger and a darker world.",
    "Decisiones difíciles, peligro real y un mundo más oscuro.",
    "Harte Entscheidungen, echte Gefahr und eine dunklere Welt.",
    "Choix difficiles, danger réel et monde plus sombre.",
]);
pub const WHIMSICAL: Tr = Tr::new(["Whimsical", "Fantasioso", "Skurril", "Fantasque"]);
pub const WHIMSICAL_DETAIL: Tr = Tr::new([
    "Light, strange and playful.",
    "Ligero, extraño y juguetón.",
    "Leicht, seltsam und verspielt.",
    "Léger, étrange et espiègle.",
]);
pub const HUMOUR: Tr = Tr::new(["Humour", "Humor", "Humor", "Humour"]);
pub const HUMOUR_NONE: Tr = Tr::new(["None", "Ninguno", "Keiner", "Aucun"]);
pub const HUMOUR_NONE_DETAIL: Tr = Tr::new([
    "The story plays it straight.",
    "La historia se toma en serio.",
    "Die Geschichte bleibt ernst.",
    "L'histoire reste sérieuse.",
]);
pub const HUMOUR_A_LITTLE: Tr = Tr::new(["A little", "Un poco", "Ein wenig", "Un peu"]);
pub const HUMOUR_A_LITTLE_DETAIL: Tr = Tr::new([
    "A wry line now and then.",
    "Una frase irónica de vez en cuando.",
    "Ab und zu ein trockener Spruch.",
    "Une réplique piquante de temps en temps.",
]);
pub const HUMOUR_SOME: Tr = Tr::new(["Some", "Algo", "Etwas", "Un peu plus"]);
pub const HUMOUR_SOME_DETAIL: Tr = Tr::new([
    "Jokes in the flavour, never in the outcomes.",
    "Bromas en el ambiente, nunca en los resultados.",
    "Witze im Ton, nie im Ausgang.",
    "Des blagues dans l'ambiance, jamais dans les issues.",
]);
pub const HUMOUR_LOTS: Tr = Tr::new(["Lots", "Mucho", "Viel", "Beaucoup"]);
pub const HUMOUR_LOTS_DETAIL: Tr = Tr::new([
    "Plenty of comedy around the story.",
    "Mucha comedia alrededor de la historia.",
    "Viel Komik rund um die Geschichte.",
    "Beaucoup de comédie autour du récit.",
]);
pub const VIOLENCE: Tr = Tr::new(["Violence", "Violencia", "Gewalt", "Violence"]);
pub const IMPLIED: Tr = Tr::new(["Implied", "Implícita", "Angedeutet", "Suggérée"]);
pub const IMPLIED_DETAIL: Tr = Tr::new([
    "Told around, not shown.",
    "Se cuenta, no se muestra.",
    "Wird erzählt, nicht gezeigt.",
    "Racontée, pas montrée.",
]);
pub const PLAIN: Tr = Tr::new(["Plain", "Directa", "Direkt", "Directe"]);
pub const PLAIN_DETAIL: Tr = Tr::new([
    "Described plainly.",
    "Descrita sin rodeos.",
    "Klar beschrieben.",
    "Décrite sans détour.",
]);
pub const NOVICE_HELP: Tr = Tr::new([
    "Novice help: fewer choices and a guided prompt on a new player's first turns",
    "Ayuda para novatos: menos opciones y una guía en los primeros turnos de cada jugador nuevo",
    "Hilfe für Neulinge: weniger Auswahl und eine geführte Hilfe in den ersten Zügen neuer \
        Spieler",
    "Aide pour débutants : moins de choix et une aide guidée pendant les premiers tours d'un \
        nouveau joueur",
]);
pub const LINES_AND_VEILS: Tr = Tr::new([
    "Lines and veils",
    "Líneas y velos",
    "Grenzen und Schleier",
    "Lignes et voiles",
]);
pub const LINES: Tr = Tr::new(["Lines", "Líneas", "Grenzen", "Lignes"]);
pub const LINES_HINT: Tr = Tr::new([
    "Content the story never includes. One per row.",
    "Contenido que la historia nunca incluye. Uno por fila.",
    "Inhalte, die die Geschichte nie enthält. Einer pro Zeile.",
    "Contenus que le récit n'inclut jamais. Un par ligne.",
]);
pub const VEILS: Tr = Tr::new(["Veils", "Velos", "Schleier", "Voiles"]);
pub const VEILS_HINT: Tr = Tr::new([
    "Content that can happen, but off-screen. One per row.",
    "Contenido que puede ocurrir, pero fuera de pantalla. Uno por fila.",
    "Inhalte, die passieren können, aber außerhalb des Bildes. Einer pro Zeile.",
    "Contenus qui peuvent arriver, mais hors champ. Un par ligne.",
]);
pub const SPENDING: Tr = Tr::new(["Spending", "Gastos", "Ausgaben", "Dépenses"]);
pub const TABLE_PACE: Tr = Tr::new([
    "Table pace",
    "Ritmo de la mesa",
    "Tempo des Tisches",
    "Rythme de la table",
]);
pub const SPENDING_LIMIT: Tr = Tr::new([
    "Spending limit",
    "Límite de gasto",
    "Ausgabenlimit",
    "Limite de dépense",
]);
pub const NOT_SET: Tr = Tr::new(["Not set", "No definido", "Nicht festgelegt", "Non défini"]);
pub const WHO_PAYS: Tr = Tr::new(["Who pays", "Quién paga", "Wer zahlt", "Qui paie"]);
pub const SPONSOR_THIS_TABLE: Tr = Tr::new([
    "You sponsor this table",
    "Tú pagas esta mesa",
    "Du bezahlst diesen Tisch",
    "Vous payez cette table",
]);
pub const SHARED_POT: Tr = Tr::new([
    "Shared session compute authorization",
    "Autorización compartida de cómputo",
    "Gemeinsame Sitzungs-Rechenautorisierung",
    "Autorisation partagée de calcul",
]);
pub const CHANGE_PACE_AND_LIMIT: Tr = Tr::new([
    "Change pace and limit",
    "Cambiar ritmo y límite",
    "Tempo und Limit ändern",
    "Modifier le rythme et la limite",
]);
pub const CHANGE_WHO_PAYS: Tr = Tr::new([
    "Change who pays",
    "Cambiar quién paga",
    "Ändern, wer zahlt",
    "Modifier qui paie",
]);
pub const ON: Tr = Tr::new(["On", "Activado", "An", "Activé"]);
pub const OFF: Tr = Tr::new(["Off", "Desactivado", "Aus", "Désactivé"]);
pub const NOT_CHOSEN: Tr = Tr::new(["Not chosen", "Sin elegir", "Nicht gewählt", "Non choisi"]);
pub const FACT_STORYTELLER: Tr = Tr::new(["Storyteller", "Narrador", "Erzähler", "Conteur"]);
pub const FACT_NARRATION_VOICES: Tr = Tr::new([
    "Narration voices",
    "Voces de narración",
    "Erzählstimmen",
    "Voix du récit",
]);
pub const FACT_MUSIC: Tr = Tr::new(["Music", "Música", "Musik", "Musique"]);
pub const FACT_SCENE_PICTURES: Tr = Tr::new([
    "Scene pictures",
    "Imágenes de escena",
    "Szenenbilder",
    "Images de scène",
]);
pub const FACT_SCENE_VIDEO: Tr = Tr::new([
    "Scene video",
    "Vídeo de escena",
    "Szenenvideo",
    "Vidéo de scène",
]);
pub const FACT_NOVICE_HELP: Tr = Tr::new([
    "Novice help",
    "Ayuda para novatos",
    "Hilfe für Neulinge",
    "Aide pour débutants",
]);

/// "{position} in line": the place in the queue for a free table.
pub fn in_line(lang: Lang, position: impl Display) -> String {
    match lang {
        Lang::En => format!("You are number {position} in line. This page updates by itself."),
        Lang::Es => format!("Eres el número {position} en la cola. Esta página se actualiza sola."),
        Lang::De => {
            format!("Du bist Nummer {position} in der Reihe. Diese Seite aktualisiert sich selbst.")
        }
        Lang::Fr => {
            format!("Vous êtes n° {position} dans la file. Cette page se met à jour toute seule.")
        }
    }
}

/// "Room code {code}": the code the players type on their phones.
pub fn room_code(lang: Lang, code: impl Display) -> String {
    match lang {
        Lang::En => format!("Room code {code}"),
        Lang::Es => format!("Código de sala {code}"),
        Lang::De => format!("Raumcode {code}"),
        Lang::Fr => format!("Code de salle {code}"),
    }
}

/// "{pace}: {description}" for the table pace fact.
pub fn table_pace(lang: Lang, pace: &str, description: &str) -> String {
    match lang {
        Lang::En | Lang::Es | Lang::De => format!("{pace}: {description}"),
        Lang::Fr => format!("{pace} : {description}"),
    }
}

/// "{price} per active hour" for the spending limit.
pub fn per_active_hour(lang: Lang, price: &str) -> String {
    match lang {
        Lang::En => format!("{price} per active hour"),
        Lang::Es => format!("{price} por hora activa"),
        Lang::De => format!("{price} pro aktiver Stunde"),
        Lang::Fr => format!("{price} par heure active"),
    }
}

const STAGE_PLACING: Tr = Tr::new([
    "Finding a place",
    "Buscando un lugar",
    "Ein Platz wird gesucht",
    "Recherche d'un emplacement",
]);
const STAGE_BOOTING: Tr = Tr::new([
    "Starting the game",
    "Iniciando la partida",
    "Das Spiel wird gestartet",
    "Lancement de la partie",
]);
const STAGE_OPENING_LOBBY: Tr = Tr::new([
    "Opening the lobby",
    "Abriendo la sala de espera",
    "Die Lobby wird geöffnet",
    "Ouverture de la salle d'attente",
]);
const STAGE_PUBLISHING_ROUTE: Tr = Tr::new([
    "Connecting the screen",
    "Conectando la pantalla",
    "Der Bildschirm wird verbunden",
    "Connexion de l'écran",
]);

/// The step a starting table is in.
pub const fn start_stage(lang: Lang, stage: StartStage) -> &'static str {
    match stage {
        StartStage::Placing => STAGE_PLACING.get(lang),
        StartStage::Booting => STAGE_BOOTING.get(lang),
        StartStage::OpeningLobby => STAGE_OPENING_LOBBY.get(lang),
        StartStage::PublishingRoute => STAGE_PUBLISHING_ROUTE.get(lang),
    }
}

const REASON_NO_ADVENTURE: Tr = Tr::new([
    "No adventure is chosen.",
    "No se ha elegido ninguna aventura.",
    "Es ist kein Abenteuer gewählt.",
    "Aucune aventure n'est choisie.",
]);
const REASON_PACK_INVALID: Tr = Tr::new([
    "The adventure could not be read.",
    "No se pudo leer la aventura.",
    "Das Abenteuer konnte nicht gelesen werden.",
    "L'aventure n'a pas pu être lue.",
]);
const REASON_HERO_NOT_READY: Tr = Tr::new([
    "A hero is not ready.",
    "Un héroe no está listo.",
    "Ein Held ist noch nicht bereit.",
    "Un héros n'est pas prêt.",
]);
const REASON_OPENING_NOT_READY: Tr = Tr::new([
    "The opening scene is not ready.",
    "La escena inicial no está lista.",
    "Die Eröffnungsszene ist noch nicht bereit.",
    "La scène d'ouverture n'est pas prête.",
]);
const REASON_PROVIDER_UNAVAILABLE: Tr = Tr::new([
    "The story service is busy.",
    "El servicio de historias está ocupado.",
    "Der Geschichtendienst ist gerade ausgelastet.",
    "Le service de récit est occupé.",
]);
const REASON_STORE_UNAVAILABLE: Tr = Tr::new([
    "The saved game is not available.",
    "La partida guardada no está disponible.",
    "Der gespeicherte Spielstand ist nicht verfügbar.",
    "La partie sauvegardée n'est pas disponible.",
]);
const REASON_PREPARED_STALE: Tr = Tr::new([
    "Something changed; the host can try again.",
    "Algo cambió; el anfitrión puede volver a intentarlo.",
    "Etwas hat sich geändert; der Gastgeber kann es erneut versuchen.",
    "Quelque chose a changé ; l'hôte peut réessayer.",
]);
const REASON_AUTHORITY_CHANGED: Tr = Tr::new([
    "The host changed; the new host can start.",
    "Cambió el anfitrión; el nuevo anfitrión puede empezar.",
    "Der Gastgeber wurde gewechselt; der neue Gastgeber kann starten.",
    "L'hôte a changé ; le nouvel hôte peut lancer la partie.",
]);
const REASON_NOT_FUNDED: Tr = Tr::new([
    "There is not enough credit.",
    "No hay crédito suficiente.",
    "Das Guthaben reicht nicht aus.",
    "Il n'y a pas assez de crédit.",
]);
const REASON_FUNDING_BUSY: Tr = Tr::new([
    "Credit is being updated; try again in a moment.",
    "El crédito se está actualizando; inténtalo de nuevo en un momento.",
    "Das Guthaben wird aktualisiert; versuche es gleich noch einmal.",
    "Le crédit est en cours de mise à jour ; réessayez dans un instant.",
]);
const REASON_TABLE_CLOSING: Tr = Tr::new([
    "The table is closing.",
    "La mesa se está cerrando.",
    "Der Tisch wird geschlossen.",
    "La table se ferme.",
]);
const REASON_PARTY_CHANGED: Tr = Tr::new([
    "The party changed; the host can try again.",
    "El grupo cambió; el anfitrión puede volver a intentarlo.",
    "Die Gruppe hat sich geändert; der Gastgeber kann es erneut versuchen.",
    "Le groupe a changé ; l'hôte peut réessayer.",
]);

/// Why the story could not start yet.
pub const fn start_reason(lang: Lang, reason: StartReasonKey) -> &'static str {
    match reason {
        StartReasonKey::NoAdventure => REASON_NO_ADVENTURE.get(lang),
        StartReasonKey::PackInvalid => REASON_PACK_INVALID.get(lang),
        StartReasonKey::HeroNotReady => REASON_HERO_NOT_READY.get(lang),
        StartReasonKey::OpeningNotReady => REASON_OPENING_NOT_READY.get(lang),
        StartReasonKey::ProviderUnavailable => REASON_PROVIDER_UNAVAILABLE.get(lang),
        StartReasonKey::StoreUnavailable => REASON_STORE_UNAVAILABLE.get(lang),
        StartReasonKey::PreparedStale => REASON_PREPARED_STALE.get(lang),
        StartReasonKey::AuthorityChanged => REASON_AUTHORITY_CHANGED.get(lang),
        StartReasonKey::NotFunded => REASON_NOT_FUNDED.get(lang),
        StartReasonKey::FundingBusy => REASON_FUNDING_BUSY.get(lang),
        StartReasonKey::TableClosing => REASON_TABLE_CLOSING.get(lang),
        StartReasonKey::PartyChanged => REASON_PARTY_CHANGED.get(lang),
    }
}

const FAILURE_CAPACITY: Tr = Tr::new([
    "Every table is busy right now.",
    "Todas las mesas están ocupadas ahora mismo.",
    "Alle Tische sind gerade belegt.",
    "Toutes les tables sont occupées pour le moment.",
]);
const FAILURE_NOT_FUNDED: Tr = Tr::new([
    "There is not enough credit to open a table.",
    "No hay crédito suficiente para abrir una mesa.",
    "Das Guthaben reicht nicht, um einen Tisch zu öffnen.",
    "Il n'y a pas assez de crédit pour ouvrir une table.",
]);
const FAILURE_PROVIDER_KEY_MISSING: Tr = Tr::new([
    "The game service is not ready. Please try again in a little while.",
    "El servicio de juego no está listo. Inténtalo de nuevo dentro de un rato.",
    "Der Spieldienst ist noch nicht bereit. Bitte versuche es in einer Weile erneut.",
    "Le service de jeu n'est pas prêt. Réessayez dans un moment.",
]);
const FAILURE_RELEASE_PROBLEM: Tr = Tr::new([
    "This adventure cannot start right now.",
    "Esta aventura no puede empezar ahora mismo.",
    "Dieses Abenteuer kann gerade nicht starten.",
    "Cette aventure ne peut pas démarrer pour le moment.",
]);
const FAILURE_STORE: Tr = Tr::new([
    "The saved game could not be opened safely.",
    "La partida guardada no se pudo abrir de forma segura.",
    "Der gespeicherte Spielstand konnte nicht sicher geöffnet werden.",
    "La partie sauvegardée n'a pas pu être ouverte en toute sécurité.",
]);
const FAILURE_UNAVAILABLE: Tr = Tr::new([
    "Something went wrong starting the table.",
    "Algo salió mal al iniciar la mesa.",
    "Beim Starten des Tisches ist etwas schiefgegangen.",
    "Un problème est survenu au démarrage de la table.",
]);

/// Why a table did not open.
pub const fn table_failure(lang: Lang, cause: PlacementFailureKey) -> &'static str {
    match cause {
        PlacementFailureKey::Capacity => FAILURE_CAPACITY.get(lang),
        PlacementFailureKey::NotFunded => FAILURE_NOT_FUNDED.get(lang),
        PlacementFailureKey::ProviderKeyMissing => FAILURE_PROVIDER_KEY_MISSING.get(lang),
        PlacementFailureKey::ReleaseProblem => FAILURE_RELEASE_PROBLEM.get(lang),
        PlacementFailureKey::StoreFault | PlacementFailureKey::StoreUnavailable => {
            FAILURE_STORE.get(lang)
        }
        PlacementFailureKey::Unavailable => FAILURE_UNAVAILABLE.get(lang),
    }
}

// The play page (`play`).
pub const GAME_NO_LONGER_OPEN: Tr = Tr::new([
    "This game is no longer open",
    "Esta partida ya no está abierta",
    "Diese Partie ist nicht mehr offen",
    "Cette partie n'est plus ouverte",
]);
pub const SESSION_MAY_HAVE_ENDED: Tr = Tr::new([
    "This session may have ended or the link may be out of date.",
    "Es posible que la sesión haya terminado o que el enlace esté desactualizado.",
    "Diese Sitzung ist vielleicht beendet oder der Link veraltet.",
    "Cette session a peut-être pris fin ou le lien n'est plus à jour.",
]);
pub const OTHER_ACCOUNT_ACTION: Tr = Tr::new([
    "This action was started by another account on this device.",
    "Esta acción la inició otra cuenta en este dispositivo.",
    "Diese Aktion wurde von einem anderen Konto auf diesem Gerät gestartet.",
    "Cette action a été lancée par un autre compte sur cet appareil.",
]);
pub const COULD_NOT_START_TABLE: Tr = Tr::new([
    "We couldn't start your table",
    "No pudimos empezar tu mesa",
    "Wir konnten deinen Tisch nicht starten",
    "Nous n'avons pas pu lancer votre table",
]);
pub const TRY_AGAIN_TO_CHECK: Tr = Tr::new([
    "Try again to check whether your table is ready.",
    "Inténtalo de nuevo para comprobar si tu mesa está lista.",
    "Versuche es erneut, um zu prüfen, ob dein Tisch bereit ist.",
    "Réessayez pour vérifier si votre table est prête.",
]);
pub const COULD_NOT_CONFIRM: Tr = Tr::new([
    "We couldn't confirm that.",
    "No pudimos confirmarlo.",
    "Wir konnten das nicht bestätigen.",
    "Nous n'avons pas pu le confirmer.",
]);
pub const REPLAY_SIGN_IN: Tr = Tr::new([
    "Sign in again, then check again.",
    "Vuelve a iniciar sesión y comprueba de nuevo.",
    "Melde dich erneut an und prüfe dann noch einmal.",
    "Reconnectez-vous, puis vérifiez à nouveau.",
]);
pub const REPLAY_ASK_HOST: Tr = Tr::new([
    "Ask the host to check the table.",
    "Pide al anfitrión que revise la mesa.",
    "Bitte den Gastgeber, den Tisch zu prüfen.",
    "Demandez à l'hôte de vérifier la table.",
]);
pub const REPLAY_WAIT: Tr = Tr::new([
    "Wait a moment, then check again.",
    "Espera un momento y vuelve a comprobar.",
    "Warte kurz und prüfe dann erneut.",
    "Patientez un instant, puis vérifiez à nouveau.",
]);
pub const WAITING_FOR_FREE_TABLE: Tr = Tr::new([
    "Waiting for a free table",
    "Esperando una mesa libre",
    "Warten auf einen freien Tisch",
    "En attente d'une table libre",
]);
pub const TAKING_LONGER: Tr = Tr::new([
    "Taking longer than usual",
    "Tarda más de lo habitual",
    "Dauert länger als sonst",
    "Plus long que d'habitude",
]);
pub const TABLE_IS_READY: Tr = Tr::new([
    "Your table is ready",
    "Tu mesa está lista",
    "Dein Tisch ist bereit",
    "Votre table est prête",
]);
pub const TABLE_NOT_ANSWERING: Tr = Tr::new([
    "Your table is not answering",
    "Tu mesa no responde",
    "Dein Tisch antwortet nicht",
    "Votre table ne répond pas",
]);
pub const GIVE_IT_A_MOMENT: Tr = Tr::new([
    "Give it a moment, or restart it.",
    "Dale un momento o reiníciala.",
    "Gib ihm einen Moment oder starte ihn neu.",
    "Patientez un instant ou redémarrez-la.",
]);
pub const TABLE_DID_NOT_START: Tr = Tr::new([
    "Your table did not start",
    "Tu mesa no se inició",
    "Dein Tisch wurde nicht gestartet",
    "Votre table n'a pas démarré",
]);
pub const TABLE_ASLEEP: Tr = Tr::new([
    "Your table is asleep",
    "Tu mesa está dormida",
    "Dein Tisch schläft",
    "Votre table est en veille",
]);
pub const ASLEEP_TEXT: Tr = Tr::new([
    "All phones have been away for a while, so the table was put away.",
    "Todos los teléfonos llevan un rato sin actividad, así que la mesa se guardó.",
    "Alle Handys waren eine Weile inaktiv, daher wurde der Tisch weggeräumt.",
    "Tous les téléphones sont restés inactifs un moment, alors la table a été rangée.",
]);
pub const ASK_HOST_TO_WAKE: Tr = Tr::new([
    "Ask the host to wake it.",
    "Pide al anfitrión que la despierte.",
    "Bitte den Gastgeber, ihn aufzuwecken.",
    "Demandez à l'hôte de la réveiller.",
]);
pub const WAKE_THE_TABLE: Tr = Tr::new([
    "Wake the table",
    "Despertar la mesa",
    "Tisch aufwecken",
    "Réveiller la table",
]);
pub const RESTART_THE_TABLE: Tr = Tr::new([
    "Restart the table",
    "Reiniciar la mesa",
    "Tisch neu starten",
    "Redémarrer la table",
]);
pub const OPEN_THE_TABLE: Tr = Tr::new([
    "Open the table",
    "Abrir la mesa",
    "Tisch öffnen",
    "Ouvrir la table",
]);
pub const TABLE_NOT_OPEN_YET: Tr = Tr::new([
    "This table is not open yet",
    "Esta mesa aún no está abierta",
    "Dieser Tisch ist noch nicht geöffnet",
    "Cette table n'est pas encore ouverte",
]);
pub const HOST_OPENS_TABLE: Tr = Tr::new([
    "The host opens the table. This page updates by itself.",
    "El anfitrión abre la mesa. Esta página se actualiza sola.",
    "Der Gastgeber öffnet den Tisch. Diese Seite aktualisiert sich selbst.",
    "L'hôte ouvre la table. Cette page se met à jour toute seule.",
]);
pub const CHANGE_IN_PROGRESS: Tr = Tr::new([
    "A change is in progress. This page updates by itself.",
    "Hay un cambio en curso. Esta página se actualiza sola.",
    "Eine Änderung läuft. Diese Seite aktualisiert sich selbst.",
    "Une modification est en cours. Cette page se met à jour toute seule.",
]);
pub const TABLES_NOT_OPEN_YET: Tr = Tr::new([
    "Tables are not open for play yet.",
    "Las mesas aún no están abiertas para jugar.",
    "Tische sind noch nicht zum Spielen geöffnet.",
    "Les tables ne sont pas encore ouvertes au jeu.",
]);
pub const FIND_IT_UNDER_GAMES: Tr = Tr::new([
    "Find it under your games.",
    "Búscala en tus partidas.",
    "Du findest sie unter deinen Spielen.",
    "Retrouvez-la dans vos parties.",
]);
pub const GAME_HAS_ENDED: Tr = Tr::new([
    "This game has ended",
    "Esta partida ha terminado",
    "Diese Partie ist beendet",
    "Cette partie est terminée",
]);
pub const GAME_PUT_AWAY: Tr = Tr::new([
    "This game was put away after a long time",
    "Esta partida se guardó tras mucho tiempo",
    "Diese Partie wurde nach langer Zeit weggeräumt",
    "Cette partie a été rangée après un long moment",
]);
pub const TABLE_STOPPED: Tr = Tr::new([
    "Your table stopped unexpectedly",
    "Tu mesa se detuvo inesperadamente",
    "Dein Tisch wurde unerwartet beendet",
    "Votre table s'est arrêtée de façon inattendue",
]);
pub const TABLE_REPLACED: Tr = Tr::new([
    "This table was replaced by a newer one",
    "Esta mesa fue reemplazada por una más reciente",
    "Dieser Tisch wurde durch einen neueren ersetzt",
    "Cette table a été remplacée par une plus récente",
]);
pub const JOIN_FROM_PHONES: Tr = Tr::new([
    "Players join from their phones",
    "Los jugadores se unen desde sus teléfonos",
    "Spieler treten mit ihren Handys bei",
    "Les joueurs rejoignent depuis leur téléphone",
]);
pub const PHONE_JOIN_QR_ALT: Tr = Tr::new([
    "QR code for the phone join link",
    "Código QR para el enlace de unirse desde el teléfono",
    "QR-Code für den Beitrittslink fürs Handy",
    "Code QR du lien pour rejoindre depuis le téléphone",
]);
pub const START_NOT_YET: Tr = Tr::new([
    "The game could not start yet:",
    "La partida todavía no puede empezar:",
    "Das Spiel kann noch nicht starten:",
    "La partie ne peut pas encore commencer :",
]);
pub const HOST_GETTING_STORY_READY: Tr = Tr::new([
    "The host is getting the story ready",
    "El anfitrión está preparando la historia",
    "Der Gastgeber bereitet die Geschichte vor",
    "L'hôte prépare l'histoire",
]);
pub const STORY_STARTING: Tr = Tr::new([
    "The story is starting",
    "La historia está empezando",
    "Die Geschichte beginnt",
    "L'histoire commence",
]);
pub const GAME_RUNNING: Tr = Tr::new([
    "The game is running",
    "La partida está en marcha",
    "Das Spiel läuft",
    "La partie est en cours",
]);
pub const SIMULATED_START: Tr = Tr::new([
    "Simulated start: this preview table does not run a game.",
    "Inicio simulado: esta mesa de vista previa no ejecuta una partida.",
    "Simulierter Start: Dieser Vorschau-Tisch führt kein Spiel aus.",
    "Démarrage simulé : cette table d'aperçu ne fait pas tourner de partie.",
]);
