//! The words of account settings in the four languages (`planning/i18n-account-app.md`):
//! `[English, Spanish, German, French]` per line, English the source.

use super::{Lang, Tr};
use crate::wire::{ClosureBlocker, DeviceKind};

pub const LOADING_SETTINGS: Tr = Tr::new([
    "Loading your settings",
    "Cargando tu configuración",
    "Deine Einstellungen werden geladen",
    "Chargement de vos paramètres",
]);
pub const LOADING_NUMBERS: Tr = Tr::new([
    "Loading your numbers",
    "Cargando tus números",
    "Deine Zahlen werden geladen",
    "Chargement de vos chiffres",
]);

pub const TOKENS_TITLE: Tr = Tr::new([
    "Developer tokens",
    "Tokens de desarrollador",
    "Entwickler-Tokens",
    "Jetons développeur",
]);
pub const TOKENS_INTRO: Tr = Tr::new([
    "Tokens let your own tools and integrations act for your account.",
    "Los tokens permiten que tus propias herramientas e integraciones actúen en tu cuenta.",
    "Tokens erlauben deinen eigenen Werkzeugen und Integrationen, in deinem Konto zu handeln.",
    "Les jetons permettent à vos propres outils et intégrations d'agir pour votre compte.",
]);
pub const MANAGE_TOKENS: Tr = Tr::new([
    "Manage developer tokens",
    "Gestionar tokens de desarrollador",
    "Entwickler-Tokens verwalten",
    "Gérer les jetons développeur",
]);

pub const SIGN_IN_TITLE: Tr = Tr::new([
    "Sign-in methods",
    "Métodos de inicio de sesión",
    "Anmeldemethoden",
    "Méthodes de connexion",
]);
pub const PASSWORD_METHOD: Tr = Tr::new(["Password", "Contraseña", "Passwort", "Mot de passe"]);
pub const SIGN_IN_WITH: Tr = Tr::new([
    "You sign in with",
    "Inicias sesión con",
    "Du meldest dich an mit",
    "Vous vous connectez avec",
]);
pub const GOOGLE_LINKED: Tr = Tr::new([
    "Google is linked to your account.",
    "Google está vinculado a tu cuenta.",
    "Google ist mit deinem Konto verknüpft.",
    "Google est lié à votre compte.",
]);
pub const GOOGLE_REAUTHENTICATE: Tr = Tr::new([
    "Confirm with Google before exporting data or closing your account. Close within five \
        minutes; leave the password field empty.",
    "Confirma con Google antes de exportar tus datos o cerrar tu cuenta. Cierra la cuenta en un \
        plazo de cinco minutos; deja el campo de contraseña vacío.",
    "Bestätige dich vor dem Export deiner Daten oder dem Schließen deines Kontos bei Google. \
        Schließe das Konto innerhalb von fünf Minuten ab; lass das Passwortfeld leer.",
    "Confirmez avec Google avant d'exporter vos données ou de fermer votre compte. Fermez le \
        compte dans les cinq minutes ; laissez le champ du mot de passe vide.",
]);
pub const UNLINK_GOOGLE: Tr = Tr::new([
    "Unlink Google",
    "Desvincular Google",
    "Google-Verknüpfung aufheben",
    "Dissocier Google",
]);
pub const GOOGLE_ONLY_METHOD: Tr = Tr::new([
    "Google is your only sign-in method, so it cannot be removed.",
    "Google es tu único método de inicio de sesión, así que no se puede quitar.",
    "Google ist deine einzige Anmeldemethode, daher kann sie nicht entfernt werden.",
    "Google est votre seule méthode de connexion : il ne peut pas être retiré.",
]);
pub const LINK_GOOGLE: Tr = Tr::new([
    "Link Google",
    "Vincular Google",
    "Google verknüpfen",
    "Lier Google",
]);
pub const LINK_GOOGLE_EXPLAINED: Tr = Tr::new([
    "Enter your current password, then confirm your Google account to link it.",
    "Introduce tu contraseña actual y luego confirma tu cuenta de Google para vincularla.",
    "Gib dein aktuelles Passwort ein und bestätige dann dein Google-Konto, um es zu verknüpfen.",
    "Saisissez votre mot de passe actuel, puis confirmez votre compte Google pour le lier.",
]);

pub const EMAIL_TITLE: Tr = Tr::new([
    "Change email address",
    "Cambiar la dirección de correo",
    "E-Mail-Adresse ändern",
    "Modifier l'adresse e-mail",
]);
pub const EMAIL_INTRO: Tr = Tr::new([
    "We send a confirmation to the new address. Your address changes only after you confirm it \
        there.",
    "Enviamos una confirmación a la nueva dirección. Tu dirección cambia solo después de \
        confirmarla allí.",
    "Wir senden eine Bestätigung an die neue Adresse. Deine Adresse ändert sich erst, nachdem du \
        sie dort bestätigt hast.",
    "Nous envoyons une confirmation à la nouvelle adresse. Votre adresse ne change qu'après \
        l'avoir confirmée.",
]);
pub const EMAIL_SENT: Tr = Tr::new([
    "Check the new address and confirm the change there.",
    "Revisa la nueva dirección y confirma el cambio allí.",
    "Prüfe die neue Adresse und bestätige die Änderung dort.",
    "Consultez la nouvelle adresse et confirmez-y le changement.",
]);
pub const NEW_EMAIL: Tr = Tr::new([
    "New email address",
    "Nueva dirección de correo",
    "Neue E-Mail-Adresse",
    "Nouvelle adresse e-mail",
]);
pub const YOUR_PASSWORD: Tr = Tr::new([
    "Your password",
    "Tu contraseña",
    "Dein Passwort",
    "Votre mot de passe",
]);
pub const EMAIL_PASSWORD_HINT: Tr = Tr::new([
    "We ask for it again so nobody else can change your address.",
    "Te la pedimos de nuevo para que nadie más pueda cambiar tu dirección.",
    "Wir fragen noch einmal danach, damit niemand anderes deine Adresse ändern kann.",
    "Nous le demandons à nouveau pour que personne d'autre ne puisse modifier votre adresse.",
]);
pub const SEND_CONFIRMATION: Tr = Tr::new([
    "Send confirmation",
    "Enviar confirmación",
    "Bestätigung senden",
    "Envoyer la confirmation",
]);
pub const SENDING_CONFIRMATION: Tr = Tr::new([
    "Sending confirmation",
    "Enviando confirmación",
    "Bestätigung wird gesendet",
    "Envoi de la confirmation",
]);

pub const PASSWORD_TITLE: Tr = Tr::new([
    "Change password",
    "Cambiar contraseña",
    "Passwort ändern",
    "Modifier le mot de passe",
]);
pub const PASSWORD_INTRO: Tr = Tr::new([
    "Changing your password signs out your other devices.",
    "Cambiar tu contraseña cierra la sesión en tus otros dispositivos.",
    "Wenn du dein Passwort änderst, wirst du auf deinen anderen Geräten abgemeldet.",
    "Changer votre mot de passe déconnecte vos autres appareils.",
]);
pub const PASSWORD_CHANGED: Tr = Tr::new([
    "Password changed. Other devices are signed out.",
    "Contraseña cambiada. Se cerró la sesión en los otros dispositivos.",
    "Passwort geändert. Auf anderen Geräten wurdest du abgemeldet.",
    "Mot de passe modifié. Les autres appareils sont déconnectés.",
]);
pub const CURRENT_PASSWORD: Tr = Tr::new([
    "Current password",
    "Contraseña actual",
    "Aktuelles Passwort",
    "Mot de passe actuel",
]);
pub const NEW_PASSWORD: Tr = Tr::new([
    "New password",
    "Nueva contraseña",
    "Neues Passwort",
    "Nouveau mot de passe",
]);
pub const NEW_PASSWORD_HINT: Tr = Tr::new([
    "At least 12 characters. A short sentence you will remember works well.",
    "Al menos 12 caracteres. Una frase corta que recuerdes funciona bien.",
    "Mindestens 12 Zeichen. Ein kurzer Satz, den du dir merkst, eignet sich gut.",
    "Au moins 12 caractères. Une courte phrase que vous retiendrez convient bien.",
]);
pub const NEW_PASSWORD_AGAIN: Tr = Tr::new([
    "New password again",
    "Repite la nueva contraseña",
    "Neues Passwort wiederholen",
    "Répétez le nouveau mot de passe",
]);
pub const CHANGING_PASSWORD: Tr = Tr::new([
    "Changing password",
    "Cambiando contraseña",
    "Passwort wird geändert",
    "Modification du mot de passe",
]);

pub const EMAIL_CHOICES_TITLE: Tr = Tr::new([
    "Email choices",
    "Preferencias de correo",
    "E-Mail-Einstellungen",
    "Choix des e-mails",
]);
pub const EMAIL_CHOICES_INTRO: Tr = Tr::new([
    "Receipts, security and other transactional mail always arrives; you cannot turn it off.",
    "Los recibos, la seguridad y otros correos transaccionales siempre llegan; no puedes \
        desactivarlos.",
    "Quittungen, Sicherheitsmitteilungen und andere transaktionale E-Mails kommen immer an; du \
        kannst sie nicht abschalten.",
    "Les reçus, les messages de sécurité et les autres e-mails transactionnels arrivent toujours \
        ; vous ne pouvez pas les désactiver.",
]);
pub const EMAIL_CHOICES_SAVED: Tr = Tr::new([
    "Email choices saved.",
    "Preferencias de correo guardadas.",
    "E-Mail-Einstellungen gespeichert.",
    "Choix des e-mails enregistrés.",
]);
pub const PRODUCT_NEWS: Tr = Tr::new([
    "Product news",
    "Novedades del producto",
    "Produktneuigkeiten",
    "Actualités sur le produit",
]);
pub const SESSION_REMINDERS: Tr = Tr::new([
    "Session reminders",
    "Recordatorios de sesión",
    "Erinnerungen an Sitzungen",
    "Rappels de session",
]);
pub const SAVE_EMAIL_CHOICES: Tr = Tr::new([
    "Save email choices",
    "Guardar preferencias de correo",
    "E-Mail-Einstellungen speichern",
    "Enregistrer les choix des e-mails",
]);
pub const SAVING_EMAIL_CHOICES: Tr = Tr::new([
    "Saving email choices",
    "Guardando preferencias de correo",
    "E-Mail-Einstellungen werden gespeichert",
    "Enregistrement des choix des e-mails",
]);

pub const EXPORT_TITLE: Tr = Tr::new([
    "Download my data",
    "Descargar mis datos",
    "Meine Daten herunterladen",
    "Télécharger mes données",
]);
pub const EXPORT_INTRO: Tr = Tr::new([
    "We prepare a copy of your account data for you to download.",
    "Preparamos una copia de los datos de tu cuenta para que la descargues.",
    "Wir bereiten eine Kopie deiner Kontodaten zum Herunterladen vor.",
    "Nous préparons une copie des données de votre compte à télécharger.",
]);
pub const EXPORT_CHECK_FAILED: Tr = Tr::new([
    "We couldn't check the status of your download. Press Check again.",
    "No pudimos comprobar el estado de tu descarga. Pulsa Volver a comprobar.",
    "Wir konnten den Status deines Downloads nicht prüfen. Drücke auf Erneut prüfen.",
    "Nous n'avons pas pu vérifier l'état de votre téléchargement. Appuyez sur Vérifier à nouveau.",
]);
pub const EXPORT_PREPARING: Tr = Tr::new([
    "We're preparing your download. This page checks by itself; you can stay here or come back.",
    "Estamos preparando tu descarga. Esta página comprueba el estado sola; puedes quedarte aquí o \
        volver más tarde.",
    "Wir bereiten deinen Download vor. Diese Seite prüft selbst; du kannst hier bleiben oder \
        später zurückkommen.",
    "Nous préparons votre téléchargement. Cette page vérifie seule l'état ; vous pouvez rester \
        ici ou revenir.",
]);
pub const EXPORT_PREPARING_STOPPED: Tr = Tr::new([
    "We're preparing your download. This page has stopped checking; press Check again.",
    "Estamos preparando tu descarga. Esta página ya no comprueba el estado; pulsa Volver a \
        comprobar.",
    "Wir bereiten deinen Download vor. Diese Seite prüft nicht mehr; drücke auf Erneut prüfen.",
    "Nous préparons votre téléchargement. Cette page ne vérifie plus l'état ; appuyez sur \
        Vérifier à nouveau.",
]);
pub const EXPORT_NOT_REQUESTED: Tr = Tr::new([
    "No download requested yet.",
    "Aún no has pedido ninguna descarga.",
    "Noch kein Download angefordert.",
    "Aucun téléchargement demandé pour l'instant.",
]);
pub const EXPORT_READY: Tr = Tr::new([
    "Your download is ready.",
    "Tu descarga está lista.",
    "Dein Download ist bereit.",
    "Votre téléchargement est prêt.",
]);
pub const EXPORT_DOWNLOAD_TRIGGERED: Tr = Tr::new([
    "Your download should start now. If it didn't, try again.",
    "Tu descarga debería empezar ahora. Si no empieza, inténtalo de nuevo.",
    "Dein Download sollte jetzt starten. Falls nicht, versuche es erneut.",
    "Votre téléchargement devrait commencer maintenant. Sinon, réessayez.",
]);
pub const EXPORT_DOWNLOAD_REFUSED: Tr = Tr::new([
    "Your browser would not start the download. Check its download settings and try again.",
    "Tu navegador no ha iniciado la descarga. Revisa sus ajustes de descargas e inténtalo de \
        nuevo.",
    "Dein Browser hat den Download nicht gestartet. Prüfe seine Download-Einstellungen und \
        versuche es erneut.",
    "Votre navigateur n'a pas lancé le téléchargement. Vérifiez ses paramètres de téléchargement \
        et réessayez.",
]);
pub const REQUEST_DOWNLOAD: Tr = Tr::new([
    "Request download",
    "Solicitar descarga",
    "Download anfordern",
    "Demander le téléchargement",
]);
pub const REQUESTING_DOWNLOAD: Tr = Tr::new([
    "Requesting download",
    "Solicitando descarga",
    "Download wird angefordert",
    "Demande de téléchargement",
]);
pub const PREPARING_FILE: Tr = Tr::new([
    "Preparing your file",
    "Preparando tu archivo",
    "Deine Datei wird vorbereitet",
    "Préparation de votre fichier",
]);
pub const GOOGLE_FIRST: Tr = Tr::new([
    "Confirm with Google first (the Sign-in methods panel has the button), then come back here.",
    "Confirma primero con Google (el panel de métodos de inicio de sesión tiene el botón) y \
        vuelve aquí.",
    "Bestätige dich zuerst bei Google (der Bereich Anmeldemethoden hat die Schaltfläche) und komm \
        dann hierher zurück.",
    "Confirmez d'abord avec Google (le bouton se trouve dans la section Méthodes de connexion), \
        puis revenez ici.",
]);

pub const PROFILE_TITLE: Tr = Tr::new(["Profile", "Perfil", "Profil", "Profil"]);
pub const PROFILE_INTRO: Tr = Tr::new([
    "Who you are to the people at your tables.",
    "Quién eres para las personas de tus mesas.",
    "Wer du für die Leute an deinen Tischen bist.",
    "Qui vous êtes pour les personnes à vos tables.",
]);
pub const NAME_SAVED: Tr = Tr::new([
    "Display name saved.",
    "Nombre visible guardado.",
    "Anzeigename gespeichert.",
    "Nom affiché enregistré.",
]);
pub const DISPLAY_NAME: Tr = Tr::new([
    "Display name",
    "Nombre visible",
    "Anzeigename",
    "Nom affiché",
]);
pub const DISPLAY_NAME_HINT: Tr = Tr::new([
    "The people at your tables see this name.",
    "Las personas de tus mesas ven este nombre.",
    "Die Leute an deinen Tischen sehen diesen Namen.",
    "Les personnes à vos tables voient ce nom.",
]);
pub const SAVE_DISPLAY_NAME: Tr = Tr::new([
    "Save display name",
    "Guardar nombre visible",
    "Anzeigenamen speichern",
    "Enregistrer le nom affiché",
]);
pub const SAVING_DISPLAY_NAME: Tr = Tr::new([
    "Saving display name",
    "Guardando nombre visible",
    "Anzeigename wird gespeichert",
    "Enregistrement du nom affiché",
]);

pub const EMAIL_ADDRESS: Tr = Tr::new([
    "Email address",
    "Dirección de correo",
    "E-Mail-Adresse",
    "Adresse e-mail",
]);
pub const ACCOUNT_CREATED: Tr = Tr::new([
    "Account created",
    "Cuenta creada",
    "Konto erstellt",
    "Compte créé",
]);
pub const EMAIL_VERIFIED: Tr = Tr::new([
    "Email verified",
    "Correo verificado",
    "E-Mail bestätigt",
    "E-mail vérifié",
]);
pub const YES: Tr = Tr::new(["Yes", "Sí", "Ja", "Oui"]);
pub const NOT_YET: Tr = Tr::new(["Not yet", "Todavía no", "Noch nicht", "Pas encore"]);
pub const TERMS_ACCEPTED: Tr = Tr::new([
    "Terms accepted",
    "Condiciones aceptadas",
    "Nutzungsbedingungen akzeptiert",
    "Conditions acceptées",
]);
pub const ADULT_CONFIRMED: Tr = Tr::new([
    "18 or older confirmed",
    "Mayoría de edad (18+) confirmada",
    "Mindestalter 18 bestätigt",
    "18 ans ou plus confirmé",
]);
pub const ACCOUNT_STATE: Tr = Tr::new([
    "Account state",
    "Estado de la cuenta",
    "Kontostatus",
    "État du compte",
]);
pub const CLOSING: Tr = Tr::new([
    "Closing",
    "Cerrándose",
    "Wird geschlossen",
    "En cours de fermeture",
]);

pub const DEVICES_TITLE: Tr = Tr::new([
    "Signed-in devices",
    "Dispositivos con sesión iniciada",
    "Angemeldete Geräte",
    "Appareils connectés",
]);
pub const NO_DEVICES: Tr = Tr::new([
    "No devices are listed.",
    "No hay dispositivos en la lista.",
    "Keine Geräte aufgelistet.",
    "Aucun appareil n'est listé.",
]);
pub const THIS_DEVICE: Tr = Tr::new([
    "This device",
    "Este dispositivo",
    "Dieses Gerät",
    "Cet appareil",
]);
pub const SIGN_OUT_THIS_DEVICE: Tr = Tr::new([
    "Sign out this device",
    "Cerrar sesión en este dispositivo",
    "Auf diesem Gerät abmelden",
    "Se déconnecter de cet appareil",
]);
pub const SIGN_OUT_OTHER_DEVICES: Tr = Tr::new([
    "Sign out other devices",
    "Cerrar sesión en otros dispositivos",
    "Auf anderen Geräten abmelden",
    "Se déconnecter des autres appareils",
]);
pub const SIGNING_OUT_OTHER_DEVICES: Tr = Tr::new([
    "Signing out other devices",
    "Cerrando sesión en otros dispositivos",
    "Andere Geräte werden abgemeldet",
    "Déconnexion des autres appareils",
]);
pub const SIGN_OUT_EVERYWHERE: Tr = Tr::new([
    "Sign out everywhere",
    "Cerrar sesión en todas partes",
    "Überall abmelden",
    "Se déconnecter partout",
]);
pub const NO_OTHER_DEVICES: Tr = Tr::new([
    "No other devices were signed in.",
    "No había otros dispositivos con sesión iniciada.",
    "Du warst auf keinem anderen Gerät angemeldet.",
    "Aucun autre appareil n'était connecté.",
]);

const PHONE: Tr = Tr::new(["Phone", "Teléfono", "Telefon", "Téléphone"]);
const TABLET: Tr = Tr::new(["Tablet", "Tableta", "Tablet", "Tablette"]);
const DESKTOP_BROWSER: Tr = Tr::new([
    "Computer or TV browser",
    "Navegador de ordenador o TV",
    "Browser am Computer oder Fernseher",
    "Navigateur d'ordinateur ou de TV",
]);
const UNRECOGNISED_DEVICE: Tr = Tr::new([
    "Unrecognised device",
    "Dispositivo no reconocido",
    "Unbekanntes Gerät",
    "Appareil non reconnu",
]);

/// A signed-in device's kind, in words.
pub fn device_name(lang: Lang, device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::Phone => PHONE.get(lang),
        DeviceKind::Tablet => TABLET.get(lang),
        DeviceKind::Desktop => DESKTOP_BROWSER.get(lang),
        DeviceKind::Unknown => UNRECOGNISED_DEVICE.get(lang),
    }
}

/// When a device signed in and was last seen; both times are already formatted for the language.
pub fn signed_in_last_seen(lang: Lang, signed_in: &str, last_seen: &str) -> String {
    match lang {
        Lang::En => format!("Signed in {signed_in}. Last seen {last_seen}."),
        Lang::Es => format!("Sesión iniciada: {signed_in}. Última actividad: {last_seen}."),
        Lang::De => format!("Angemeldet: {signed_in}. Zuletzt aktiv: {last_seen}."),
        Lang::Fr => format!("Connecté : {signed_in}. Dernière activité : {last_seen}."),
    }
}

/// The result of signing out other devices, by how many were signed out.
pub fn signed_out_others(lang: Lang, count: u64) -> String {
    match (lang, count) {
        (_, 0) => NO_OTHER_DEVICES.get(lang).to_owned(),
        (Lang::En, 1) => "Signed out 1 other device.".to_owned(),
        (Lang::En, count) => format!("Signed out {count} other devices."),
        (Lang::Es, 1) => "Se cerró la sesión en 1 otro dispositivo.".to_owned(),
        (Lang::Es, count) => format!("Se cerró la sesión en {count} otros dispositivos."),
        (Lang::De, 1) => "Auf 1 anderem Gerät abgemeldet.".to_owned(),
        (Lang::De, count) => format!("Auf {count} anderen Geräten abgemeldet."),
        (Lang::Fr, 1) => "Déconnexion d'un autre appareil.".to_owned(),
        (Lang::Fr, count) => format!("Déconnexion de {count} autres appareils."),
    }
}

pub const CLOSE_TITLE: Tr = Tr::new([
    "Close your account",
    "Cerrar tu cuenta",
    "Konto schließen",
    "Fermer votre compte",
]);
pub const CLOSE_EXPLAINED: Tr = Tr::new([
    "Before you decide, this is what closing does:",
    "Antes de decidir, esto es lo que hace cerrar la cuenta:",
    "Bevor du dich entscheidest, hier ist, was das Schließen bewirkt:",
    "Avant de décider, voici ce que fait la fermeture :",
]);
pub const CLOSE_SIGNS_OUT: Tr = Tr::new([
    "It signs you out on every device.",
    "Cierra tu sesión en todos los dispositivos.",
    "Du wirst auf allen Geräten abgemeldet.",
    "Vous êtes déconnecté sur tous les appareils.",
]);
pub const CLOSE_DELETION: Tr = Tr::new([
    "Your personal data is deleted after a grace period. If you sign in before the deletion date, \
        your account reopens.",
    "Tus datos personales se borran tras un periodo de gracia. Si inicias sesión antes de la \
        fecha de borrado, tu cuenta se reabre.",
    "Deine persönlichen Daten werden nach einer Frist gelöscht. Wenn du dich vor dem Löschdatum \
        anmeldest, wird dein Konto wieder geöffnet.",
    "Vos données personnelles sont supprimées après un délai de grâce. Si vous vous connectez \
        avant la date de suppression, votre compte se rouvre.",
]);
pub const CLOSE_FORFEITS_CREDIT: Tr = Tr::new([
    "Any free play credit is forfeited.",
    "Se pierde cualquier crédito de juego gratis.",
    "Jedes kostenlose Spielguthaben verfällt.",
    "Tout crédit de jeu gratuit est perdu.",
]);
pub const CLOSE_PURCHASED_CREDIT: Tr = Tr::new([
    "Purchased credit must be refunded or used before you can close.",
    "El crédito comprado debe reembolsarse o usarse antes de cerrar la cuenta.",
    "Gekauftes Guthaben muss erstattet oder verbraucht werden, bevor du schließen kannst.",
    "Le crédit acheté doit être remboursé ou utilisé avant de fermer le compte.",
]);
pub const CLOSE_BLOCKED: Tr = Tr::new([
    "Before you can close your account:",
    "Antes de poder cerrar tu cuenta:",
    "Bevor du dein Konto schließen kannst:",
    "Avant de pouvoir fermer votre compte :",
]);
pub const CLOSE_UNDERSTOOD: Tr = Tr::new([
    "I understand that closing signs me out everywhere and starts the deletion of my personal data",
    "Entiendo que cerrar la cuenta cierra mi sesión en todas partes e inicia el borrado de mis \
        datos personales",
    "Ich verstehe, dass das Schließen mich überall abmeldet und die Löschung meiner persönlichen \
        Daten einleitet",
    "Je comprends que fermer le compte me déconnecte partout et lance la suppression de mes \
        données personnelles",
]);
pub const CLOSE_PASSWORD_HINT: Tr = Tr::new([
    "We ask for it again so nobody else can close your account.",
    "Te la pedimos de nuevo para que nadie más pueda cerrar tu cuenta.",
    "Wir fragen noch einmal danach, damit niemand anderes dein Konto schließen kann.",
    "Nous le demandons à nouveau pour que personne d'autre ne puisse fermer votre compte.",
]);
pub const CLOSE_CONFIRM_WITH_GOOGLE: Tr = Tr::new([
    "Confirm with Google first (the Sign-in methods panel has the button), then close within five \
        minutes.",
    "Confirma primero con Google (el panel de métodos de inicio de sesión tiene el botón) y luego \
        cierra la cuenta en un plazo de cinco minutos.",
    "Bestätige dich zuerst bei Google (der Bereich Anmeldemethoden hat die \
        Schaltfläche) und schließe \
        dann innerhalb von fünf Minuten.",
    "Confirmez d'abord avec Google (le bouton se trouve dans la section Méthodes de connexion), \
        puis fermez dans les cinq minutes.",
]);
pub const CLOSE_BUTTON: Tr = Tr::new([
    "Close my account",
    "Cerrar mi cuenta",
    "Mein Konto schließen",
    "Fermer mon compte",
]);
pub const CLOSING_BUTTON: Tr = Tr::new([
    "Closing your account",
    "Cerrando tu cuenta",
    "Dein Konto wird geschlossen",
    "Fermeture de votre compte",
]);

/// One reason an account cannot close yet, with its amounts already formatted for the language.
pub fn closure_blocker(lang: Lang, blocker: &ClosureBlocker) -> String {
    match blocker {
        ClosureBlocker::HostsActiveCampaign { campaign_name } => match lang {
            Lang::En => format!(
                "You host an active campaign: {campaign_name}. Hand it over or finish it first."
            ),
            Lang::Es => format!(
                "Eres el anfitrión de una campaña activa: {campaign_name}. Transfiérela o \
                    termínala primero."
            ),
            Lang::De => format!(
                "Du bist Gastgeber einer aktiven Kampagne: {campaign_name}. Übergib sie oder \
                    beende sie zuerst."
            ),
            Lang::Fr => format!(
                "Vous êtes l'hôte d'une campagne active : {campaign_name}. Transmettez-la ou \
                    terminez-la d'abord."
            ),
        },
        ClosureBlocker::PurchasedBalance {
            amount_micro_dollars,
        } => {
            let amount = crate::money::balance(*amount_micro_dollars);
            match lang {
                Lang::En => format!(
                    "You still have {amount} of purchased credit. Use it, or ask for a refund, \
                        first."
                ),
                Lang::Es => format!(
                    "Aún tienes {amount} de crédito comprado. Úsalo o pide un reembolso antes."
                ),
                Lang::De => format!(
                    "Du hast noch {amount} gekauftes Guthaben. Verbrauche es oder beantrage \
                        zuerst eine Erstattung."
                ),
                Lang::Fr => format!(
                    "Il vous reste {amount} de crédit acheté. Utilisez-le, ou demandez d'abord un \
                        remboursement."
                ),
            }
        }
        ClosureBlocker::PendingHolds {
            amount_micro_dollars,
        } => {
            let amount = crate::money::balance(*amount_micro_dollars);
            match lang {
                Lang::En => {
                    format!("{amount} is held for pending work. Wait for it to settle first.")
                }
                Lang::Es => format!(
                    "{amount} está reservado para trabajo pendiente. Espera a que se \
                        libere primero."
                ),
                Lang::De => format!(
                    "{amount} sind für ausstehende Arbeit reserviert. Warte zuerst, bis sie \
                        freigegeben sind."
                ),
                Lang::Fr => format!(
                    "{amount} est réservé pour un travail en attente. Attendez qu'il soit libéré \
                        d'abord."
                ),
            }
        }
        ClosureBlocker::OpenDispute => match lang {
            Lang::En => "A payment dispute is open. It must be resolved first.".to_owned(),
            Lang::Es => "Hay una disputa de pago abierta. Primero debe resolverse.".to_owned(),
            Lang::De => {
                "Eine Zahlungsstreitigkeit ist offen und muss zuerst geklärt werden.".to_owned()
            }
            Lang::Fr => "Un litige de paiement est ouvert. Il doit d'abord être résolu.".to_owned(),
        },
    }
}

pub const STATS_TITLE: Tr = Tr::new([
    "Your play in numbers",
    "Tus números de juego",
    "Deine Spielzahlen",
    "Vos chiffres de jeu",
]);
pub const HOURS_THIS_MONTH: Tr = Tr::new([
    "Hours played this month",
    "Horas jugadas este mes",
    "Gespielte Stunden in diesem Monat",
    "Heures jouées ce mois-ci",
]);
pub const ACTIVE_CAMPAIGNS: Tr = Tr::new([
    "Active campaigns",
    "Campañas activas",
    "Aktive Kampagnen",
    "Campagnes actives",
]);
pub const ARCHIVED_CAMPAIGNS: Tr = Tr::new([
    "Archived campaigns",
    "Campañas archivadas",
    "Archivierte Kampagnen",
    "Campagnes archivées",
]);
pub const CHARACTERS: Tr = Tr::new(["Characters", "Personajes", "Charaktere", "Personnages"]);
pub const PLAYERS_HOSTED: Tr = Tr::new([
    "Players hosted",
    "Jugadores en tus mesas",
    "Spieler an deinen Tischen",
    "Joueurs accueillis",
]);
pub const ASSETS_GENERATED: Tr = Tr::new([
    "Assets generated",
    "Recursos generados",
    "Erzeugte Medien",
    "Ressources générées",
]);
pub const AVERAGE_SPEND: Tr = Tr::new([
    "Average spend per table-hour",
    "Gasto medio por hora de mesa",
    "Durchschnittliche Ausgaben pro Tischstunde",
    "Dépense moyenne par heure de table",
]);
pub const HOURS_PLAYED: Tr = Tr::new([
    "Hours played",
    "Horas jugadas",
    "Gespielte Stunden",
    "Heures jouées",
]);
pub const PLAY_SESSIONS: Tr = Tr::new([
    "Play sessions",
    "Sesiones de juego",
    "Spielsitzungen",
    "Sessions de jeu",
]);
pub const SPENT_IN_TOTAL: Tr = Tr::new([
    "Spent in total",
    "Gastado en total",
    "Insgesamt ausgegeben",
    "Total dépensé",
]);
pub const MORE_NUMBERS: Tr = Tr::new([
    "More numbers",
    "Más números",
    "Weitere Zahlen",
    "Plus de chiffres",
]);
