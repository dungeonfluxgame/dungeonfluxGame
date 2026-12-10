//! The words of the sign-in, sign-up, verification, reset and signed-out screens in the public
//! site's languages. Every entry is `[English, Spanish, German, French]`, in `Lang` order; English
//! is the source and the fallback. Error and refusal messages, the landing page and the Google
//! button stay English (see `copy.rs`): only what a person reads on these screens is translated.

use super::Lang;

/// A line of copy on the auth screens. A closed set, so a missing translation is a compile error,
/// never a runtime word lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthText {
    /// "Create your account"
    SignUpTitle,
    /// "Verify your email afterwards and we add $10 of free play."
    SignUpLede,
    /// "Email address"
    EmailLabel,
    /// "We send a link here to verify it."
    EmailHintSignUp,
    /// "Password"
    PasswordLabel,
    /// "At least 12 characters. A short sentence you will remember works well."
    PasswordHint,
    /// "I confirm I am 18 or older and a United States resident"
    AdultCheck,
    /// "I accept the terms of service and the privacy notice"
    TermsCheck,
    /// "Create account"
    CreateAccount,
    /// "Creating your account"
    CreatingAccount,
    /// "Already have an account?"
    HaveAccount,
    /// "Sign in"
    SignIn,
    /// "Read the"
    ReadThe,
    /// "terms of service"
    TermsLink,
    /// "and the"
    AndThe,
    /// "privacy notice"
    PrivacyLink,
    /// "(drafts until counsel approves them)."
    TermsDrafts,
    /// "Signing in"
    SigningIn,
    /// "Forgot your password?"
    ForgotLink,
    /// "New here?"
    NewHere,
    /// "Create a free account"
    CreateFreeAccount,
    /// "Your email is verified"
    VerifiedTitle,
    /// "Your free play credit is on your dashboard."
    VerifiedCredit,
    /// "Go to your dashboard"
    GoDashboard,
    /// "Check your email"
    CheckEmail,
    /// "Open the link in the email we sent you to verify your address and get your $10 of free
    /// play. The link works for 24 hours."
    SentUnknown,
    /// "A new link is on its way. Older links no longer work."
    NewLinkOnWay,
    /// "Nothing arrived? Check your spam folder, or"
    NothingArrived,
    /// "Sending a new link"
    SendingNewLink,
    /// "send a new link"
    SendNewLink,
    /// "sign in"
    SignInWord,
    /// "and ask for a new link."
    AskNewLinkTail,
    /// "Your $10 of free play is ready."
    VerifyReady,
    /// "This address is already verified"
    AlreadyVerifiedTitle,
    /// "There is nothing more to do."
    NothingMore,
    /// "This link has expired or was already used"
    LinkExpiredTitle,
    /// "Verification links work once, for 24 hours. Sign in to ask for a new one."
    LinkExpiredLede,
    /// "Verify your email"
    VerifyTitle,
    /// "Set a password so only the person who owns this email controls the account."
    VerifyLede,
    /// "New password"
    NewPassword,
    /// "New password again"
    NewPasswordAgain,
    /// "Verify my email"
    VerifyMyEmail,
    /// "Verifying"
    Verifying,
    /// "If an account uses that address, we have sent it a link to choose a new password. The
    /// link works once, for 15 minutes."
    ForgotSentLede,
    /// "Back to sign in"
    BackToSignIn,
    /// "Reset your password"
    ResetTitle,
    /// "Enter the address you signed up with and we will email you a link."
    ResetLede,
    /// "Email me a reset link"
    EmailMeLink,
    /// "Sending"
    Sending,
    /// "This reset link has expired or was already used"
    ResetExpiredTitle,
    /// "Reset links work once, for 15 minutes. Ask for a new one."
    ResetExpiredLede,
    /// "Ask for a new link"
    AskNewLink,
    /// "Choose a new password"
    ChoosePasswordTitle,
    /// "Every device signed in to your account will be signed out."
    ChoosePasswordLede,
    /// "Save new password"
    SaveNewPassword,
    /// "Saving"
    Saving,
    /// "You are signed out"
    SignedOutTitle,
    /// "This device no longer has access to your account."
    SignedOutLede,
    /// "Sign in again"
    SignInAgain,
    /// "Back to DungeonFlux"
    BackToSite,
    /// "Skip to content"
    SkipToContent,
    /// "DungeonFlux home"
    HomeLabel,
}

const fn words(text: AuthText) -> [&'static str; 4] {
    match text {
        AuthText::SignUpTitle => [
            "Create your account",
            "Crea tu cuenta",
            "Konto erstellen",
            "Créez votre compte",
        ],
        AuthText::SignUpLede => [
            "Verify your email afterwards and we add $10 of free play.",
            "Verifica tu correo después y añadimos 10 USD de crédito para jugar.",
            "Bestätige danach deine E-Mail-Adresse, und wir schreiben dir $10 Spielguthaben gut.",
            "Vérifiez ensuite votre e-mail et nous ajoutons $10 de jeu gratuit.",
        ],
        AuthText::EmailLabel => [
            "Email address",
            "Correo electrónico",
            "E-Mail-Adresse",
            "Adresse e-mail",
        ],
        AuthText::EmailHintSignUp => [
            concat!(
                "We send a link here to verify it. ",
                "Opening the link asks you to confirm your password to finish setup."
            ),
            concat!(
                "Enviamos un enlace aquí para verificarlo. ",
                "Al abrirlo te pedirá confirmar tu contraseña para terminar."
            ),
            concat!(
                "Wir senden dir dorthin einen Bestätigungslink. ",
                "Beim Öffnen bestätigst du dein Passwort zum Abschluss."
            ),
            concat!(
                "Nous y envoyons un lien de vérification. ",
                "Son ouverture vous demandera de confirmer votre mot de passe."
            ),
        ],
        AuthText::PasswordLabel => ["Password", "Contraseña", "Passwort", "Mot de passe"],
        AuthText::PasswordHint => [
            "At least 12 characters. A short sentence you will remember works well.",
            "Al menos 12 caracteres. Una frase corta que recuerdes funciona bien.",
            "Mindestens 12 Zeichen. Ein kurzer Satz, den du dir merken kannst, eignet sich gut.",
            "Au moins 12 caractères. Une courte phrase dont vous vous souviendrez convient bien.",
        ],
        AuthText::AdultCheck => [
            "I confirm I am 18 or older and a United States resident",
            "Confirmo que tengo 18 años o más y que resido en Estados Unidos",
            concat!(
                "Ich bestätige, dass ich mindestens 18 Jahre alt bin ",
                "und meinen Wohnsitz in den Vereinigten Staaten habe"
            ),
            "Je confirme avoir 18 ans ou plus et résider aux États-Unis",
        ],
        AuthText::TermsCheck => [
            "I accept the terms of service and the privacy notice",
            "Acepto las condiciones del servicio y el aviso de privacidad",
            "Ich akzeptiere die Nutzungsbedingungen und die Datenschutzhinweise",
            "J'accepte les conditions d'utilisation et l'avis de confidentialité",
        ],
        AuthText::CreateAccount => [
            "Create account",
            "Crear cuenta",
            "Konto erstellen",
            "Créer le compte",
        ],
        AuthText::CreatingAccount => [
            "Creating your account",
            "Creando tu cuenta",
            "Konto wird erstellt",
            "Création du compte",
        ],
        AuthText::HaveAccount => [
            "Already have an account? ",
            "¿Ya tienes cuenta? ",
            "Schon ein Konto? ",
            "Vous avez déjà un compte ? ",
        ],
        AuthText::SignIn => ["Sign in", "Iniciar sesión", "Anmelden", "Se connecter"],
        AuthText::ReadThe => ["Read the ", "Lee las ", "Lies die ", "Lisez les "],
        AuthText::TermsLink => [
            "terms of service",
            "condiciones del servicio",
            "Nutzungsbedingungen",
            "conditions d'utilisation",
        ],
        AuthText::AndThe => [" and the ", " y el ", " und die ", " et l'"],
        AuthText::PrivacyLink => [
            "privacy notice",
            "aviso de privacidad",
            "Datenschutzhinweise",
            "avis de confidentialité",
        ],
        AuthText::TermsDrafts => [
            " (drafts until counsel approves them).",
            " (borradores hasta que los apruebe el asesor jurídico).",
            " (Entwürfe, bis die Rechtsberatung sie freigibt).",
            " (versions provisoires jusqu'à validation juridique).",
        ],
        AuthText::SigningIn => [
            "Signing in",
            "Iniciando sesión",
            "Anmeldung läuft",
            "Connexion en cours",
        ],
        AuthText::ForgotLink => [
            "Forgot your password?",
            "¿Olvidaste tu contraseña?",
            "Passwort vergessen?",
            "Mot de passe oublié ?",
        ],
        AuthText::NewHere => [
            "New here? ",
            "¿Primera vez aquí? ",
            "Neu hier? ",
            "Nouveau ici ? ",
        ],
        AuthText::CreateFreeAccount => [
            "Create a free account",
            "Crea una cuenta gratis",
            "Kostenloses Konto erstellen",
            "Créez un compte gratuit",
        ],
        AuthText::VerifiedTitle => [
            "Your email is verified",
            "Tu correo está verificado",
            "Deine E-Mail-Adresse ist bestätigt",
            "Votre e-mail est vérifié",
        ],
        AuthText::VerifiedCredit => [
            "Your free play credit is on your dashboard.",
            "Tu crédito de juego gratis está en tu panel.",
            "Dein Spielguthaben findest du in deiner Übersicht.",
            "Votre crédit de jeu gratuit est sur votre tableau de bord.",
        ],
        AuthText::GoDashboard => [
            "Go to your dashboard",
            "Ir a tu panel",
            "Zur Übersicht",
            "Aller au tableau de bord",
        ],
        AuthText::CheckEmail => [
            "Check your email",
            "Revisa tu correo",
            "Prüfe dein Postfach",
            "Vérifiez vos e-mails",
        ],
        AuthText::SentUnknown => [
            concat!(
                "Open the link in the email we sent you to verify your address ",
                "and get your $10 of free play. The link works for 24 hours."
            ),
            concat!(
                "Abre el enlace del correo que te enviamos para verificar tu dirección ",
                "y recibir tus 10 USD de crédito para jugar. El enlace funciona durante 24 horas."
            ),
            concat!(
                "Öffne den Link in der E-Mail, die wir dir geschickt haben, um deine Adresse ",
                "zu bestätigen und $10 Spielguthaben zu erhalten. Der Link gilt 24 Stunden."
            ),
            concat!(
                "Ouvrez le lien de l'e-mail que nous vous avons envoyé pour vérifier votre ",
                "adresse et recevoir vos $10 de jeu gratuit. Le lien est valable 24 heures."
            ),
        ],
        AuthText::NewLinkOnWay => [
            "A new link is on its way. Older links no longer work.",
            "Un enlace nuevo está en camino. Los enlaces anteriores ya no funcionan.",
            "Ein neuer Link ist unterwegs. Ältere Links funktionieren nicht mehr.",
            "Un nouveau lien est en route. Les anciens liens ne fonctionnent plus.",
        ],
        AuthText::NothingArrived => [
            "Nothing arrived? Check your spam folder, or ",
            "¿No llegó nada? Revisa la carpeta de spam, o ",
            "Nichts angekommen? Prüfe deinen Spam-Ordner oder ",
            "Rien reçu ? Vérifiez vos courriers indésirables, ou ",
        ],
        AuthText::SendingNewLink => [
            "Sending a new link",
            "Enviando un enlace nuevo",
            "Neuer Link wird gesendet",
            "Envoi d'un nouveau lien",
        ],
        AuthText::SendNewLink => [
            "send a new link",
            "envía un enlace nuevo",
            "sende einen neuen Link",
            "envoyez un nouveau lien",
        ],
        AuthText::SignInWord => [
            "sign in",
            "inicia sesión",
            "melde dich an",
            "connectez-vous",
        ],
        AuthText::AskNewLinkTail => [
            " and ask for a new link.",
            " y pide un enlace nuevo.",
            " und fordere einen neuen Link an.",
            " et demandez un nouveau lien.",
        ],
        AuthText::VerifyReady => [
            "Your $10 of free play is ready.",
            "Tus 10 USD de crédito para jugar están listos.",
            "Dein Spielguthaben von $10 ist bereit.",
            "Vos $10 de jeu gratuit sont prêts.",
        ],
        AuthText::AlreadyVerifiedTitle => [
            "This address is already verified",
            "Esta dirección ya está verificada",
            "Diese Adresse ist bereits bestätigt",
            "Cette adresse est déjà vérifiée",
        ],
        AuthText::NothingMore => [
            "There is nothing more to do.",
            "No hay nada más que hacer.",
            "Es ist nichts weiter zu tun.",
            "Il n'y a rien d'autre à faire.",
        ],
        AuthText::LinkExpiredTitle => [
            "This link has expired or was already used",
            "Este enlace ha caducado o ya se usó",
            "Dieser Link ist abgelaufen oder wurde bereits verwendet",
            "Ce lien a expiré ou a déjà été utilisé",
        ],
        AuthText::LinkExpiredLede => [
            "Verification links work once, for 24 hours. Sign in to ask for a new one.",
            concat!(
                "Los enlaces de verificación sirven una vez, durante 24 horas. ",
                "Inicia sesión para pedir uno nuevo."
            ),
            concat!(
                "Bestätigungslinks funktionieren einmal und 24 Stunden lang. ",
                "Melde dich an, um einen neuen anzufordern."
            ),
            concat!(
                "Les liens de vérification fonctionnent une fois, pendant 24 heures. ",
                "Connectez-vous pour en demander un nouveau."
            ),
        ],
        AuthText::VerifyTitle => [
            "Verify your email",
            "Verifica tu correo",
            "Bestätige deine E-Mail-Adresse",
            "Vérifiez votre e-mail",
        ],
        AuthText::VerifyLede => [
            "Confirm your password to finish verifying this email and activate your account.",
            "Confirma tu contraseña para terminar de verificar este correo y activar tu cuenta.",
            concat!(
                "Bestätige dein Passwort, um diese E-Mail-Adresse abzuschließen ",
                "und dein Konto zu aktivieren."
            ),
            concat!(
                "Confirmez votre mot de passe pour terminer la vérification ",
                "de cet e-mail et activer votre compte."
            ),
        ],
        AuthText::NewPassword => [
            "New password",
            "Contraseña nueva",
            "Neues Passwort",
            "Nouveau mot de passe",
        ],
        AuthText::NewPasswordAgain => [
            "New password again",
            "Repite la contraseña nueva",
            "Neues Passwort wiederholen",
            "Confirmez le nouveau mot de passe",
        ],
        AuthText::VerifyMyEmail => [
            "Verify my email",
            "Verificar mi correo",
            "Meine E-Mail-Adresse bestätigen",
            "Vérifier mon e-mail",
        ],
        AuthText::Verifying => ["Verifying", "Verificando", "Wird bestätigt", "Vérification"],
        AuthText::ForgotSentLede => [
            concat!(
                "If an account uses that address, we have sent it a link to choose ",
                "a new password. The link works once, for 15 minutes."
            ),
            concat!(
                "Si una cuenta usa esa dirección, le hemos enviado un enlace para elegir ",
                "una contraseña nueva. El enlace sirve una vez, durante 15 minutos."
            ),
            concat!(
                "Falls ein Konto diese Adresse verwendet, haben wir einen Link zum Festlegen ",
                "eines neuen Passworts geschickt. Der Link funktioniert einmal und 15 Minuten lang."
            ),
            concat!(
                "Si un compte utilise cette adresse, nous lui avons envoyé un lien pour choisir ",
                "un nouveau mot de passe. Le lien fonctionne une fois, pendant 15 minutes."
            ),
        ],
        AuthText::BackToSignIn => [
            "Back to sign in",
            "Volver a iniciar sesión",
            "Zurück zur Anmeldung",
            "Retour à la connexion",
        ],
        AuthText::ResetTitle => [
            "Reset your password",
            "Restablece tu contraseña",
            "Passwort zurücksetzen",
            "Réinitialisez votre mot de passe",
        ],
        AuthText::ResetLede => [
            "Enter the address you signed up with and we will email you a link.",
            "Introduce la dirección con la que te registraste y te enviaremos un enlace.",
            "Gib die Adresse ein, mit der du dich registriert hast, und wir senden dir einen Link.",
            concat!(
                "Saisissez l'adresse avec laquelle vous vous êtes inscrit ",
                "et nous vous enverrons un lien."
            ),
        ],
        AuthText::EmailMeLink => [
            "Email me a reset link",
            "Envíame un enlace de restablecimiento",
            "Link zum Zurücksetzen senden",
            "Envoyez-moi un lien de réinitialisation",
        ],
        AuthText::Sending => ["Sending", "Enviando", "Wird gesendet", "Envoi"],
        AuthText::ResetExpiredTitle => [
            "This reset link has expired or was already used",
            "Este enlace de restablecimiento ha caducado o ya se usó",
            "Dieser Link zum Zurücksetzen ist abgelaufen oder wurde bereits verwendet",
            "Ce lien de réinitialisation a expiré ou a déjà été utilisé",
        ],
        AuthText::ResetExpiredLede => [
            "Reset links work once, for 15 minutes. Ask for a new one.",
            "Los enlaces de restablecimiento sirven una vez, durante 15 minutos. Pide uno nuevo.",
            concat!(
                "Links zum Zurücksetzen funktionieren einmal und 15 Minuten lang. ",
                "Fordere einen neuen an."
            ),
            concat!(
                "Les liens de réinitialisation fonctionnent une fois, pendant 15 minutes. ",
                "Demandez-en un nouveau."
            ),
        ],
        AuthText::AskNewLink => [
            "Ask for a new link",
            "Pedir un enlace nuevo",
            "Neuen Link anfordern",
            "Demander un nouveau lien",
        ],
        AuthText::ChoosePasswordTitle => [
            "Choose a new password",
            "Elige una contraseña nueva",
            "Neues Passwort festlegen",
            "Choisissez un nouveau mot de passe",
        ],
        AuthText::ChoosePasswordLede => [
            "Every device signed in to your account will be signed out.",
            "Se cerrará la sesión en todos los dispositivos de tu cuenta.",
            "Auf allen Geräten, die bei deinem Konto angemeldet sind, wirst du abgemeldet.",
            "Tous les appareils connectés à votre compte seront déconnectés.",
        ],
        AuthText::SaveNewPassword => [
            "Save new password",
            "Guardar contraseña nueva",
            "Neues Passwort speichern",
            "Enregistrer le nouveau mot de passe",
        ],
        AuthText::Saving => ["Saving", "Guardando", "Wird gespeichert", "Enregistrement"],
        AuthText::SignedOutTitle => [
            "You are signed out",
            "Has cerrado sesión",
            "Du bist abgemeldet",
            "Vous êtes déconnecté",
        ],
        AuthText::SignedOutLede => [
            "This device no longer has access to your account.",
            "Este dispositivo ya no tiene acceso a tu cuenta.",
            "Dieses Gerät hat keinen Zugriff mehr auf dein Konto.",
            "Cet appareil n'a plus accès à votre compte.",
        ],
        AuthText::SignInAgain => [
            "Sign in again",
            "Iniciar sesión de nuevo",
            "Erneut anmelden",
            "Se reconnecter",
        ],
        AuthText::SkipToContent => [
            "Skip to content",
            "Saltar al contenido",
            "Zum Inhalt springen",
            "Aller au contenu",
        ],
        AuthText::HomeLabel => [
            "DungeonFlux home",
            "Inicio de DungeonFlux",
            "DungeonFlux Startseite",
            "Accueil DungeonFlux",
        ],
        AuthText::BackToSite => [
            "Back to DungeonFlux",
            "Volver a DungeonFlux",
            "Zurück zu DungeonFlux",
            "Retour à DungeonFlux",
        ],
    }
}

/// The line in the chosen language.
pub const fn auth(lang: Lang, text: AuthText) -> &'static str {
    words(text)[lang.index()]
}

/// "We sent a link to {address}. Open it to ..." in the chosen language.
pub fn sent_to(lang: Lang, address: &str) -> String {
    match lang {
        Lang::En => format!(
            "We sent a link to {address}. Open it to verify your address \
                        and get your $10 of free play. The link works for 24 hours."
        ),
        Lang::Es => format!(
            "Enviamos un enlace a {address}. Ábrelo para verificar tu dirección \
                        y recibir tus 10 USD de crédito para jugar. El enlace funciona durante 24 horas."
        ),
        Lang::De => format!(
            "Wir haben einen Link an {address} geschickt. Öffne ihn, um deine Adresse \
                        zu bestätigen und $10 Spielguthaben zu erhalten. Der Link gilt 24 Stunden."
        ),
        Lang::Fr => format!(
            "Nous avons envoyé un lien à {address}. Ouvrez-le pour vérifier votre \
                        adresse et recevoir vos $10 de jeu gratuit. Le lien est valable 24 heures."
        ),
    }
}
