//! The words of joining a table and TV pairing, in the four languages
//! (`planning/i18n-account-app.md`): `[English, Spanish, German, French]` per line, English the
//! source.

use super::{Lang, Tr};

pub const CHECKING_INVITATION: Tr = Tr::new([
    "Checking your invitation",
    "Revisando tu invitación",
    "Deine Einladung wird geprüft",
    "Vérification de votre invitation",
]);
pub const TABLE_LABEL: Tr = Tr::new(["Table", "Mesa", "Tisch", "Table"]);
pub const HOST_LABEL: Tr = Tr::new(["Host", "Anfitrión", "Gastgeber", "Hôte"]);
pub const PLANNED_FOR: Tr = Tr::new([
    "Planned for",
    "Programada para",
    "Geplant für",
    "Prévue pour",
]);
pub const REMEMBER_INVITATION: Tr = Tr::new([
    "We remember this invitation while you sign in.",
    "Recordamos esta invitación mientras inicias sesión.",
    "Wir merken uns diese Einladung, während du dich anmeldest.",
    "Nous gardons cette invitation en mémoire pendant votre connexion.",
]);
pub const SIGN_IN_TO_JOIN: Tr = Tr::new([
    "Sign in to join",
    "Inicia sesión para unirte",
    "Anmelden und beitreten",
    "Connectez-vous pour rejoindre",
]);
pub const CREATE_ACCOUNT_TO_JOIN: Tr = Tr::new([
    "Create a free account to join",
    "Crea una cuenta gratuita para unirte",
    "Erstelle ein kostenloses Konto, um beizutreten",
    "Créez un compte gratuit pour rejoindre",
]);
pub const SIGN_IN_FOR_CODE_TITLE: Tr = Tr::new([
    "Sign in to use a room code",
    "Inicia sesión para usar un código de sala",
    "Melde dich an, um einen Raumcode zu verwenden",
    "Connectez-vous pour utiliser un code de salle",
]);
pub const SIGN_IN_FOR_CODE_BODY: Tr = Tr::new([
    "A room code asks the host to let you in, so the host needs to know who you are. Signing in \
        or creating an account is free.",
    "Un código de sala pide al anfitrión que te deje entrar, así que necesita saber quién eres. \
        Iniciar sesión o crear una cuenta es gratis.",
    "Ein Raumcode bittet den Gastgeber, dich einzulassen, daher muss er wissen, wer du bist. \
        Anmelden oder ein Konto erstellen ist kostenlos.",
    "Un code de salle demande à l'hôte de vous laisser entrer : l'hôte doit donc savoir qui vous \
        êtes. Se connecter ou créer un compte est gratuit.",
]);
pub const SIGN_IN: Tr = Tr::new(["Sign in", "Iniciar sesión", "Anmelden", "Se connecter"]);
pub const CREATE_FREE_ACCOUNT: Tr = Tr::new([
    "Create a free account",
    "Crear una cuenta gratuita",
    "Kostenloses Konto erstellen",
    "Créer un compte gratuit",
]);
pub const LOOK_UP_ROOM_CODE: Tr = Tr::new([
    "Look up a room code",
    "Buscar un código de sala",
    "Raumcode suchen",
    "Rechercher un code de salle",
]);
pub const ROOM_CODE_HINT: Tr = Tr::new([
    "Ask the host for the code. The host approves each person.",
    "Pide el código al anfitrión. El anfitrión aprueba a cada persona.",
    "Frag den Gastgeber nach dem Code. Der Gastgeber genehmigt jede Person.",
    "Demandez le code à l'hôte. L'hôte approuve chaque personne.",
]);
pub const LOOK_UP_CODE: Tr = Tr::new([
    "Look up code",
    "Buscar código",
    "Code suchen",
    "Rechercher le code",
]);
pub const LOOKING_UP: Tr = Tr::new([
    "Looking up...",
    "Buscando...",
    "Wird gesucht...",
    "Recherche...",
]);
pub const HOST_APPROVES_EACH_PERSON: Tr = Tr::new([
    "The host approves each person before they join.",
    "El anfitrión aprueba a cada persona antes de que se una.",
    "Der Gastgeber genehmigt jede Person, bevor sie beitritt.",
    "L'hôte approuve chaque personne avant qu'elle rejoigne la table.",
]);
pub const ASK_TO_JOIN: Tr = Tr::new([
    "Ask to join",
    "Pedir unirse",
    "Beitritt anfragen",
    "Demander à rejoindre",
]);
pub const USE_ANOTHER_CODE: Tr = Tr::new([
    "Use another code",
    "Usar otro código",
    "Anderen Code verwenden",
    "Utiliser un autre code",
]);
pub const SCAN_QR_CODE: Tr = Tr::new([
    "Scan QR code",
    "Escanear código QR",
    "QR-Code scannen",
    "Scanner le code QR",
]);
pub const CANCEL_QR_SCAN: Tr = Tr::new(["Cancel", "Cancelar", "Abbrechen", "Annuler"]);
pub const QR_SCAN_HINT: Tr = Tr::new([
    "Point your camera at the QR code on the table's screen.",
    "Apunta tu cámara al código QR en la pantalla de la mesa.",
    "Richte deine Kamera auf den QR-Code auf dem Bildschirm des Tisches.",
    "Pointez votre caméra vers le code QR affiché sur l'écran de la table.",
]);
pub const QR_NO_DETECTOR: Tr = Tr::new([
    "In-browser QR scanning isn't supported in this browser. Point your phone's camera app at \
     the table's QR code, or type the room code above.",
    "El escaneo de QR en el navegador no es compatible aquí. Usa la cámara de tu teléfono o \
     escribe el código de sala arriba.",
    "Das Scannen von QR-Codes im Browser wird hier nicht unterstützt. Nutze deine Kamera-App \
     oder gib den Raumcode oben ein.",
    "La lecture QR dans le navigateur n'est pas prise en charge ici. Utilisez l'appareil photo \
     de votre téléphone ou saisissez le code ci-dessus.",
]);
pub const QR_NO_CAMERA: Tr = Tr::new([
    "Camera access wasn't allowed or no camera was found. Point your phone's camera app at the \
     table's QR code, or type the room code above.",
    "No se permitió el acceso a la cámara o no se encontró ninguna. Usa la cámara de tu teléfono \
     o escribe el código de sala arriba.",
    "Der Kamerazugriff wurde verweigert oder es wurde keine Kamera gefunden. Nutze deine \
     Kamera-App oder gib den Raumcode oben ein.",
    "L'accès à la caméra a été refusé ou aucune caméra n'a été trouvée. Utilisez l'appareil \
     photo de votre téléphone ou saisissez le code ci-dessus.",
]);
pub const QR_CROSS_ORIGIN: Tr = Tr::new([
    "That QR code belongs to another site and was ignored. Scan the QR code on the table's screen.",
    "Ese código QR pertenece a otro sitio y fue ignorado. Escanea el código QR de la mesa.",
    "Dieser QR-Code gehört zu einer anderen Website und wurde ignoriert. Scanne den QR-Code \
     des Tisches.",
    "Ce code QR appartient à un autre site et a été ignoré. Scannez le code QR de la table.",
]);
pub const QR_UNRECOGNIZED: Tr = Tr::new([
    "That QR code is not a DungeonFlux join code. Aim at the QR code on the table's screen.",
    "Ese código QR no es un código de DungeonFlux. Apunta al código QR de la mesa.",
    "Dieser QR-Code ist kein DungeonFlux-Beitrittscode. Richte die Kamera auf den QR-Code des \
     Tisches.",
    "Ce code QR n'est pas un code de table DungeonFlux. Visez le code QR affiché sur la table.",
]);

/// "Request sent to the host of {campaign}. You will see the table on your dashboard once they
/// approve."
pub fn request_sent(lang: Lang, campaign_name: &str) -> String {
    match lang {
        Lang::En => format!(
            "Request sent to the host of {campaign_name}. You will see the table on your \
                dashboard once they approve."
        ),
        Lang::Es => format!(
            "Solicitud enviada al anfitrión de {campaign_name}. Verás la mesa en tu panel cuando \
                la apruebe."
        ),
        Lang::De => format!(
            "Anfrage an den Gastgeber von {campaign_name} gesendet. Du siehst den Tisch in deiner \
                Übersicht, sobald er sie genehmigt."
        ),
        Lang::Fr => format!(
            "Demande envoyée à l'hôte de {campaign_name}. Vous verrez la table sur votre tableau \
                de bord dès son approbation."
        ),
    }
}

/// "You are invited to {campaign}"
pub fn invited_to(lang: Lang, campaign_name: &str) -> String {
    match lang {
        Lang::En => format!("You are invited to {campaign_name}"),
        Lang::Es => format!("Te han invitado a {campaign_name}"),
        Lang::De => format!("Du bist zu {campaign_name} eingeladen"),
        Lang::Fr => format!("Vous êtes invité à {campaign_name}"),
    }
}

/// "You are signed in as {name}."
pub fn signed_in_as(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("You are signed in as {name}."),
        Lang::Es => format!("Has iniciado sesión como {name}."),
        Lang::De => format!("Du bist angemeldet als {name}."),
        Lang::Fr => format!("Vous êtes connecté en tant que {name}."),
    }
}
