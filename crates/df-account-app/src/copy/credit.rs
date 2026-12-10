//! The words of adding credit, the payment return and spending limits, in the four languages
//! (`planning/i18n-account-app.md`): `[English, Spanish, German, French]` per line, English the
//! source.

use super::{Lang, Problem, Tr};
use crate::wire::{CheckoutStatus, PacePreset};

pub const ADD_CREDIT_LEDE: Tr = Tr::new([
    "Credit pays for table time, narration and pictures when you play. You pay on a secure \
        payment page, then come back here.",
    "El crédito paga el tiempo de mesa, la narración y las imágenes cuando juegas. Pagas en una \
        página de pago segura y luego vuelves aquí.",
    "Guthaben bezahlt Tischzeit, Erzählung und Bilder, wenn du spielst. Du bezahlst auf einer \
        sicheren Zahlungsseite und kommst dann hierher zurück.",
    "Le crédit paie le temps de table, la narration et les images pendant vos parties. Vous payez \
        sur une page de paiement sécurisée, puis revenez ici.",
]);
pub const LOADING_AMOUNTS: Tr = Tr::new([
    "Loading amounts",
    "Cargando importes",
    "Beträge werden geladen",
    "Chargement des montants",
]);
pub const TEST_MODE: Tr = Tr::new([
    "Test mode: no real card is charged",
    "Modo de prueba: no se cobra ninguna tarjeta real",
    "Testmodus: Es wird keine echte Karte belastet",
    "Mode test : aucune carte réelle n'est débitée",
]);
pub const CHOOSE_AMOUNT: Tr = Tr::new([
    "Choose an amount",
    "Elige un importe",
    "Betrag wählen",
    "Choisissez un montant",
]);
pub const OTHER_AMOUNT: Tr = Tr::new([
    "Other amount in dollars",
    "Otro importe en dólares",
    "Anderer Betrag in Dollar",
    "Autre montant en dollars",
]);
pub const SELECTED: Tr = Tr::new(["Selected", "Seleccionado", "Ausgewählt", "Sélectionné"]);
pub const TAX_AT_CHECKOUT: Tr = Tr::new([
    "Tax, if any, is shown at checkout.",
    "Los impuestos, si los hay, se muestran al pagar.",
    "Steuern fallen gegebenenfalls an und werden beim Bezahlen angezeigt.",
    "Les taxes éventuelles sont affichées au moment de payer.",
]);
pub const CREDIT_TERMS: Tr = Tr::new([
    "Prepaid compute credit is closed-loop, for your own use only, never expires, has zero cash \
        value, and cannot be transferred to another person. Refunds are limited to untouched \
        credit packs within 14 days of purchase or verified service defects.",
    "El crédito prepago de cómputo es de circuito cerrado, solo para tu propio uso, no caduca, \
        no tiene valor en efectivo y no puede transferirse a otra persona. Los reembolsos se \
        limitan a paquetes de crédito sin usar dentro de los 14 días posteriores a la compra o a \
        fallos verificados del servicio.",
    "Vorausbezahltes Rechenguthaben ist geschlossen, nur für deinen eigenen Gebrauch bestimmt, \
        verfällt nicht, hat keinen Barwert und kann nicht an eine andere Person übertragen \
        werden. Erstattungen sind auf ungenutzte Guthabenpakete innerhalb von 14 Tagen nach dem \
        Kauf oder auf bestätigte Dienststörungen beschränkt.",
    "Le crédit de calcul prépayé est en boucle fermée, réservé à votre usage, n'expire pas, n'a \
        aucune valeur monétaire et ne peut pas être transféré à une autre personne. Les \
        remboursements sont limités aux packs de crédit non utilisés dans les 14 jours suivant \
        l'achat ou aux incidents de service vérifiés.",
]);
pub const CONTINUE_TO_PAYMENT: Tr = Tr::new([
    "Continue to payment",
    "Continuar al pago",
    "Weiter zur Zahlung",
    "Continuer vers le paiement",
]);
pub const OPENING_PAYMENT_PAGE: Tr = Tr::new([
    "Opening the payment page",
    "Abriendo la página de pago",
    "Zahlungsseite wird geöffnet",
    "Ouverture de la page de paiement",
]);
pub const CHOOSE_DIFFERENT_AMOUNT: Tr = Tr::new([
    "Choose a different amount",
    "Elegir otro importe",
    "Anderen Betrag wählen",
    "Choisir un autre montant",
]);
pub const PAY_WITH: Tr = Tr::new(["Pay with", "Pagar con", "Bezahlen mit", "Payer avec"]);
pub const PAYMENT_UNAVAILABLE: Tr = Tr::new([
    "Payment is unavailable right now, so credit cannot be added. Try again later.",
    "El pago no está disponible ahora, así que no se puede añadir crédito. Inténtalo más tarde.",
    "Die Zahlung ist gerade nicht verfügbar, daher kann kein Guthaben hinzugefügt werden. \
        Versuche es später erneut.",
    "Le paiement est indisponible pour le moment, donc le crédit ne peut pas être ajouté. \
        Réessayez plus tard.",
]);

/// `"Between {from} and {to}."`: the range of a custom amount.
pub fn between(lang: Lang, from: &str, to: &str) -> String {
    match lang {
        Lang::En => format!("Between {from} and {to}."),
        Lang::Es => format!("Entre {from} y {to}."),
        Lang::De => format!("Zwischen {from} und {to}."),
        Lang::Fr => format!("Entre {from} et {to}."),
    }
}

pub fn enter_between(lang: Lang, from: &str, to: &str) -> String {
    match lang {
        Lang::En => format!("Enter an amount from {from} to {to} to see the credit you receive."),
        Lang::Es => {
            format!("Introduce un importe de {from} a {to} para ver el crédito que recibes.")
        }
        Lang::De => format!(
            "Gib einen Betrag von {from} bis {to} ein, um das Guthaben zu sehen, das du erhältst."
        ),
        Lang::Fr => {
            format!("Saisissez un montant de {from} à {to} pour voir le crédit que vous recevez.")
        }
    }
}

pub const CHOOSE_TO_SEE: Tr = Tr::new([
    "Choose an amount to see the credit you receive.",
    "Elige un importe para ver el crédito que recibes.",
    "Wähle einen Betrag, um das Guthaben zu sehen, das du erhältst.",
    "Choisissez un montant pour voir le crédit que vous recevez.",
]);

pub fn you_receive(lang: Lang, credit: &str) -> String {
    match lang {
        Lang::En => format!("You receive {credit} of DungeonFlux service credit"),
        Lang::Es => format!("Recibes {credit} de crédito de servicio de DungeonFlux"),
        Lang::De => format!("Du erhältst {credit} DungeonFlux-Dienstguthaben"),
        Lang::Fr => format!("Vous recevez {credit} de crédit de service DungeonFlux"),
    }
}

pub fn payment_started(lang: Lang, paid: &str, credit: &str) -> String {
    match lang {
        Lang::En => format!(
            "Your payment of {paid} is already started and its amount cannot change. You receive \
                {credit} of DungeonFlux service credit."
        ),
        Lang::Es => format!(
            "Tu pago de {paid} ya está iniciado y su importe no puede cambiar. Recibes {credit} \
                de crédito de servicio de DungeonFlux."
        ),
        Lang::De => format!(
            "Deine Zahlung über {paid} ist bereits gestartet, ihr Betrag kann nicht geändert \
                werden. Du erhältst {credit} DungeonFlux-Dienstguthaben."
        ),
        Lang::Fr => format!(
            "Votre paiement de {paid} est déjà commencé et son montant ne peut plus changer. Vous \
                recevez {credit} de crédit de service DungeonFlux."
        ),
    }
}

pub fn will_pay_with(lang: Lang, method: &str) -> String {
    match lang {
        Lang::En => format!("You will pay with {method}."),
        Lang::Es => format!("Pagarás con {method}."),
        Lang::De => format!("Du bezahlst mit {method}."),
        Lang::Fr => format!("Vous paierez avec {method}."),
    }
}

pub const NO_PAYMENT_TO_SHOW: Tr = Tr::new([
    "We could not find a payment to show. No payment was started from this link.",
    "No encontramos ningún pago que mostrar. Desde este enlace no se inició ningún pago.",
    "Wir konnten keine Zahlung zum Anzeigen finden. Über diesen Link wurde keine Zahlung \
        gestartet.",
    "Nous n'avons trouvé aucun paiement à afficher. Aucun paiement n'a été commencé depuis ce \
        lien.",
]);
pub const CHECKING_PAYMENT: Tr = Tr::new([
    "Checking your payment...",
    "Comprobando tu pago...",
    "Zahlung wird geprüft...",
    "Vérification de votre paiement...",
]);
pub const ADD_MORE_CREDIT: Tr = Tr::new([
    "Add more credit",
    "Añadir más crédito",
    "Mehr Guthaben aufladen",
    "Ajouter encore du crédit",
]);
pub const TAKING_LONGER: Tr = Tr::new([
    "This is taking longer than usual. Nothing is lost: the credit appears once, as soon as the \
        payment is confirmed.",
    "Esto tarda más de lo habitual. No se pierde nada: el crédito aparece una sola vez, en cuanto \
        se confirme el pago.",
    "Das dauert länger als üblich. Nichts geht verloren: Das Guthaben erscheint genau einmal, \
        sobald die Zahlung bestätigt ist.",
    "Cela prend plus de temps que d'habitude. Rien n'est perdu : le crédit apparaît une seule \
        fois, dès que le paiement est confirmé.",
]);

pub const PILL_WAITING: Tr = Tr::new([
    "Waiting for confirmation",
    "Esperando confirmación",
    "Warten auf Bestätigung",
    "En attente de confirmation",
]);
pub const PILL_PAID: Tr = Tr::new(["Paid", "Pagado", "Bezahlt", "Payé"]);
pub const PILL_ON_HOLD: Tr = Tr::new(["On hold", "En revisión", "In Prüfung", "En vérification"]);
pub const PILL_TAKEN_BACK: Tr = Tr::new(["Taken back", "Revertido", "Zurückgebucht", "Rétrocédé"]);
pub const PILL_NOT_PAID: Tr = Tr::new(["Not paid", "No pagado", "Nicht bezahlt", "Non payé"]);
pub const PILL_CANCELLED: Tr = Tr::new(["Cancelled", "Cancelado", "Abgebrochen", "Annulé"]);
pub const PILL_TIMED_OUT: Tr = Tr::new([
    "Timed out",
    "Tiempo agotado",
    "Zeitüberschreitung",
    "Délai dépassé",
]);

pub fn credit_amount(lang: Lang, amount: &str) -> String {
    match lang {
        Lang::En => format!("Credit amount: {amount}"),
        Lang::Es => format!("Importe del crédito: {amount}"),
        Lang::De => format!("Guthabenbetrag: {amount}"),
        Lang::Fr => format!("Montant du crédit : {amount}"),
    }
}

/// Said under a paid checkout when a refund or a lost dispute took part of the credit back.
pub fn checkout_partly_taken_back(lang: Lang, taken: &str, remaining: &str) -> String {
    match lang {
        Lang::En => format!(
            "{taken} of this payment was refunded or taken back by your card company or PayPal; \
                {remaining} of the credit remains."
        ),
        Lang::Es => format!(
            "Tu banco o PayPal reembolsó o revirtió {taken} de este pago; queda {remaining} del \
                crédito."
        ),
        Lang::De => format!(
            "{taken} dieser Zahlung wurden von deinem Kartenanbieter oder PayPal erstattet \
                oder zurückgebucht; {remaining} des Guthabens bleibt erhalten."
        ),
        Lang::Fr => format!(
            "{taken} de ce paiement ont été remboursés ou rétrocédés par votre banque ou PayPal ; \
                {remaining} du crédit reste disponible."
        ),
    }
}

/// What the checkout status means and what to do next (the payment return page).
pub fn checkout_status(lang: Lang, status: CheckoutStatus) -> Problem {
    let (what, fix) = match status {
        CheckoutStatus::Pending => (PENDING_WHAT.get(lang), PENDING_FIX.get(lang)),
        CheckoutStatus::Paid => (PAID_WHAT.get(lang), ""),
        CheckoutStatus::OnHold => (ON_HOLD_WHAT.get(lang), ON_HOLD_FIX.get(lang)),
        CheckoutStatus::Failed => (FAILED_WHAT.get(lang), FAILED_FIX.get(lang)),
        CheckoutStatus::Cancelled => (CANCELLED_WHAT.get(lang), CANCELLED_FIX.get(lang)),
        CheckoutStatus::Expired => (EXPIRED_WHAT.get(lang), EXPIRED_FIX.get(lang)),
    };
    Problem { what, fix }
}

const PENDING_WHAT: Tr = Tr::new([
    "We're confirming your payment.",
    "Estamos confirmando tu pago.",
    "Wir bestätigen deine Zahlung.",
    "Nous confirmons votre paiement.",
]);
const PENDING_FIX: Tr = Tr::new([
    "This usually takes a few seconds. You can leave this page; the credit appears once.",
    "Suele tardar unos segundos. Puedes salir de esta página; el crédito aparece una sola vez.",
    "Das dauert meist nur wenige Sekunden. Du kannst diese Seite verlassen; das Guthaben \
        erscheint genau einmal.",
    "Cela prend généralement quelques secondes. Vous pouvez quitter cette page ; le crédit \
        n'apparaît qu'une fois.",
]);
const PAID_WHAT: Tr = Tr::new([
    "Your credit has been added.",
    "Tu crédito se ha añadido.",
    "Dein Guthaben wurde hinzugefügt.",
    "Votre crédit a été ajouté.",
]);
const ON_HOLD_WHAT: Tr = Tr::new([
    "Your credit is on hold while this payment is under review.",
    "Tu crédito está en revisión mientras se examina este pago.",
    "Dein Guthaben ist in Prüfung, solange diese Zahlung untersucht wird.",
    "Votre crédit est en vérification tant que ce paiement est examiné.",
]);
const ON_HOLD_FIX: Tr = Tr::new([
    "The review is by your card company or PayPal. You cannot spend the credit until it ends; if \
        it goes your way it is released.",
    "La revisión la hace tu banco o PayPal. No puedes gastar el crédito hasta que termine; si se \
        resuelve a tu favor, se libera.",
    "Die Prüfung erfolgt durch deinen Kartenanbieter oder PayPal. Du kannst das Guthaben erst \
        ausgeben, wenn sie abgeschlossen ist; fällt sie zu deinen Gunsten aus, wird es \
        freigegeben.",
    "L'examen est mené par votre banque ou PayPal. Vous ne pouvez pas dépenser le crédit tant \
        qu'il n'est pas terminé ; s'il vous est favorable, il est débloqué.",
]);
const FAILED_WHAT: Tr = Tr::new([
    "The payment was not completed, or it was taken back by your card company.",
    "El pago no se completó, o tu banco lo revirtió.",
    "Die Zahlung wurde nicht abgeschlossen oder von deinem Kartenanbieter zurückgebucht.",
    "Le paiement n'a pas abouti, ou votre banque l'a annulé.",
]);
const FAILED_FIX: Tr = Tr::new([
    "If your card shows a charge for this, contact support; this page cannot promise a refund. \
        You can try again.",
    "Si tu tarjeta muestra un cargo por esto, contacta con soporte; esta página no puede \
        garantizar un reembolso. Puedes intentarlo de nuevo.",
    "Wenn deine Karte dafür eine Belastung zeigt, wende dich an den Support; diese Seite kann \
        keine Erstattung zusichern. Du kannst es erneut versuchen.",
    "Si votre carte affiche un débit pour ce paiement, contactez le support ; cette page ne peut \
        pas garantir un remboursement. Vous pouvez réessayer.",
]);
const CANCELLED_WHAT: Tr = Tr::new([
    "You cancelled the payment. Nothing has been charged.",
    "Cancelaste el pago. No se ha cobrado nada.",
    "Du hast die Zahlung abgebrochen. Es wurde nichts berechnet.",
    "Vous avez annulé le paiement. Rien n'a été débité.",
]);
const CANCELLED_FIX: Tr = Tr::new([
    "Choose an amount again whenever you are ready.",
    "Elige un importe de nuevo cuando quieras.",
    "Wähle einen Betrag, wenn du bereit bist.",
    "Choisissez à nouveau un montant quand vous voulez.",
]);
const EXPIRED_WHAT: Tr = Tr::new([
    "The payment page timed out. Nothing was charged.",
    "La página de pago ha caducado. No se ha cobrado nada.",
    "Die Zahlungsseite ist abgelaufen. Es wurde nichts berechnet.",
    "La page de paiement a expiré. Rien n'a été débité.",
]);
const EXPIRED_FIX: Tr = Tr::new([
    "Start again from Add credit.",
    "Empieza de nuevo desde Añadir crédito.",
    "Beginne erneut bei Guthaben aufladen.",
    "Recommencez depuis Ajouter du crédit.",
]);

pub const FUNDING_LEDE: Tr = Tr::new([
    "The pace is the most a table may spend in an hour of play. You pay for what is used, never \
        more than that.",
    "El ritmo es lo máximo que una mesa puede gastar en una hora de juego. Pagas lo que usas, \
        nunca más que eso.",
    "Das Tempo ist das Höchstmaß, das ein Tisch in einer Stunde Spiel ausgeben darf. Du zahlst \
        nur, was genutzt wird, niemals mehr.",
    "Le rythme est le montant maximum qu'une table peut dépenser en une heure de jeu. Vous payez \
        ce qui est utilisé, jamais plus.",
]);
pub const LOADING_PACE: Tr = Tr::new([
    "Loading table pace",
    "Cargando el ritmo de la mesa",
    "Tischtempo wird geladen",
    "Chargement du rythme de la table",
]);
pub const PROPOSED_PILOT_PRICING: Tr = Tr::new([
    "Proposed pilot pricing",
    "Precios piloto propuestos",
    "Vorgeschlagene Pilotpreise",
    "Tarifs proposés pour la phase pilote",
]);
pub const PROPOSED_PILOT_NOTE: Tr = Tr::new([
    " These prices are proposed for the pilot and may change.",
    " Estos precios son una propuesta para el piloto y pueden cambiar.",
    " Diese Preise sind für die Pilotphase vorgeschlagen und können sich ändern.",
    " Ces prix sont proposés pour le pilote et peuvent changer.",
]);
pub const YOUR_CAMPAIGNS: Tr = Tr::new([
    "Your campaigns",
    "Tus campañas",
    "Deine Kampagnen",
    "Vos campagnes",
]);
pub const NOT_IN_CAMPAIGN: Tr = Tr::new([
    "You are not in a campaign yet. Create or join one from your dashboard and its pace appears \
        here.",
    "Aún no estás en ninguna campaña. Crea una o únete a una desde tu panel y su ritmo aparecerá \
        aquí.",
    "Du bist noch in keiner Kampagne. Erstelle oder tritt auf deinem Dashboard einer bei, dann \
        erscheint ihr Tempo hier.",
    "Vous n'êtes encore dans aucune campagne. Créez-en une ou rejoignez-en une depuis votre \
        tableau de bord ; son rythme apparaîtra ici.",
]);
pub const THE_PACES: Tr = Tr::new(["The paces", "Los ritmos", "Die Tempi", "Les rythmes"]);
pub const PACE: Tr = Tr::new(["Pace", "Ritmo", "Tempo", "Rythme"]);
pub const CURRENT_PACE: Tr = Tr::new([
    "Current pace",
    "Ritmo actual",
    "Aktuelles Tempo",
    "Rythme actuel",
]);
pub const HOURLY_MAXIMUM: Tr = Tr::new([
    "Hourly maximum",
    "Máximo por hora",
    "Höchstwert pro Stunde",
    "Maximum par heure",
]);
pub const HOURLY_MAXIMUM_IN_DOLLARS: Tr = Tr::new([
    "Hourly maximum in dollars",
    "Máximo por hora en dólares",
    "Höchstbetrag pro Stunde in Dollar",
    "Maximum par heure en dollars",
]);
pub const CHANGE_PACE: Tr = Tr::new([
    "Change pace",
    "Cambiar ritmo",
    "Tempo ändern",
    "Modifier le rythme",
]);
pub const ONLY_HOST_CHOOSES_PACE: Tr = Tr::new([
    "Only the host chooses the pace.",
    "Solo el anfitrión elige el ritmo.",
    "Nur der Gastgeber wählt das Tempo.",
    "Seul l'hôte choisit le rythme.",
]);
pub const SAVE_PACE: Tr = Tr::new([
    "Save pace",
    "Guardar ritmo",
    "Tempo speichern",
    "Enregistrer le rythme",
]);
pub const SAVING_PACE: Tr = Tr::new([
    "Saving pace",
    "Guardando ritmo",
    "Tempo wird gespeichert",
    "Enregistrement du rythme",
]);
pub const FUNDING_LABEL: Tr = Tr::new(["Funding", "Financiación", "Finanzierung", "Financement"]);
pub const FUNDED: Tr = Tr::new(["Funded", "Financiado", "Finanziert", "Financé"]);
pub const LOW: Tr = Tr::new(["Low", "Bajo", "Niedrig", "Faible"]);
pub const FUNDING_REQUIRED: Tr = Tr::new([
    "Funding required",
    "Se requiere financiación",
    "Finanzierung erforderlich",
    "Financement requis",
]);
pub const AVAILABLE_IN_POT: Tr = Tr::new([
    "Available in session compute authorization",
    "Disponible en la autorización compartida de cómputo",
    "In der gemeinsamen Sitzungs-Rechenautorisierung verfügbar",
    "Disponible dans l'autorisation partagée de calcul",
]);
pub const HELD_FOR_PENDING: Tr = Tr::new([
    "Held for pending work",
    "Reservado para trabajo pendiente",
    "Für ausstehende Arbeit reserviert",
    "Réservé pour les travaux en attente",
]);
pub const SPENT_SO_FAR: Tr = Tr::new([
    "Spent so far",
    "Gastado hasta ahora",
    "Bisher ausgegeben",
    "Dépensé jusqu'ici",
]);
pub const YOUR_SHARE_OF_POT: Tr = Tr::new([
    "Your share of session compute authorization",
    "Tu parte de la autorización compartida de cómputo",
    "Dein Anteil an der gemeinsamen Sitzungs-Rechenautorisierung",
    "Votre part de l'autorisation partagée de calcul",
]);
pub const LEFT_OF_YOUR_SHARE: Tr = Tr::new([
    "Left of your share",
    "Queda de tu parte",
    "Von deinem Anteil übrig",
    "Reste de votre part",
]);
pub const LASTS_AT_CEILING: Tr = Tr::new([
    "Lasts at the pace maximum",
    "Dura al ritmo máximo",
    "Reicht im höchsten Tempo",
    "Dure au rythme maximal",
]);
pub const LASTS_AT_RECENT_RATE: Tr = Tr::new([
    "Lasts at the recent rate",
    "Dura al ritmo reciente",
    "Reicht im letzten Tempo",
    "Dure au rythme récent",
]);
pub const CONTRIBUTIONS: Tr =
    Tr::new(["Contributions", "Aportaciones", "Beiträge", "Contributions"]);
pub const CONTRIBUTIONS_VISIBLE: Tr = Tr::new([
    "Other players can see what you add.",
    "Los demás jugadores ven lo que aportas.",
    "Andere Spieler können sehen, was du hinzufügst.",
    "Les autres joueurs voient ce que vous ajoutez.",
]);
pub const CONTRIBUTIONS_HIDDEN: Tr = Tr::new([
    "Other players cannot see what you add.",
    "Los demás jugadores no ven lo que aportas.",
    "Andere Spieler können nicht sehen, was du hinzufügst.",
    "Les autres joueurs ne voient pas ce que vous ajoutez.",
]);
pub const THIS_TABLE_FUNDING: Tr = Tr::new([
    "This table's funding",
    "Financiación de esta mesa",
    "Finanzierung dieses Tisches",
    "Financement de cette table",
]);
pub const ADD_CREDIT_TO_THIS_TABLE: Tr = Tr::new([
    "Add credit to this table",
    "Añadir crédito a esta mesa",
    "Guthaben zu diesem Tisch hinzufügen",
    "Ajouter du crédit à cette table",
]);
pub const AMOUNT_TO_ADD: Tr = Tr::new([
    "Amount to add in dollars",
    "Importe a añadir en dólares",
    "Hinzuzufügender Betrag in Dollar",
    "Montant à ajouter en dollars",
]);
pub const COMES_FROM_CREDIT: Tr = Tr::new([
    "This comes from your available credit.",
    "Sale de tu crédito disponible.",
    "Dies kommt aus deinem verfügbaren Guthaben.",
    "Cela vient de votre crédit disponible.",
]);
pub const AGREE_HOST_SPENDING: Tr = Tr::new([
    "I agree the host may spend up to this amount at this table's pace",
    "Acepto que el anfitrión pueda gastar hasta este importe al ritmo de esta mesa",
    "Ich stimme zu, dass der Gastgeber bis zu diesem Betrag im Tempo dieses Tisches ausgeben darf",
    "J'accepte que l'hôte puisse dépenser jusqu'à ce montant au rythme de cette table",
]);
pub const ADD_TO_THE_TABLE: Tr = Tr::new([
    "Add to the table",
    "Añadir a la mesa",
    "Zum Tisch hinzufügen",
    "Ajouter à la table",
]);
pub const ADDING_TO_THE_TABLE: Tr = Tr::new([
    "Adding to the table",
    "Añadiendo a la mesa",
    "Wird zum Tisch hinzugefügt",
    "Ajout à la table en cours",
]);

pub fn change_pace_for(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Change pace for {name}"),
        Lang::Es => format!("Cambiar el ritmo de {name}"),
        Lang::De => format!("Tempo für {name} ändern"),
        Lang::Fr => format!("Modifier le rythme de {name}"),
    }
}

pub fn pace_saved(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Your change to {name} is saved."),
        Lang::Es => format!("Tu cambio en {name} está guardado."),
        Lang::De => format!("Deine Änderung für {name} ist gespeichert."),
        Lang::Fr => format!("Votre modification pour {name} est enregistrée."),
    }
}

pub fn add_credit_to(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Add credit to {name}"),
        Lang::Es => format!("Añadir crédito a {name}"),
        Lang::De => format!("Guthaben zu {name} hinzufügen"),
        Lang::Fr => format!("Ajouter du crédit à {name}"),
    }
}

/// `"{price} an hour at most"`: a pace's hourly maximum.
pub fn an_hour_at_most(lang: Lang, price: &str) -> String {
    match lang {
        Lang::En => format!("{price} an hour at most"),
        Lang::Es => format!("{price} por hora como máximo"),
        Lang::De => format!("höchstens {price} pro Stunde"),
        Lang::Fr => format!("{price} par heure au maximum"),
    }
}

pub fn hourly_between(lang: Lang, from: &str, to: &str) -> String {
    match lang {
        Lang::En => format!("Between {from} and {to} an hour."),
        Lang::Es => format!("Entre {from} y {to} por hora."),
        Lang::De => format!("Zwischen {from} und {to} pro Stunde."),
        Lang::Fr => format!("Entre {from} et {to} par heure."),
    }
}

pub fn you_choose_between(lang: Lang, from: &str, to: &str) -> String {
    match lang {
        Lang::En => format!("You choose, from {from} to {to} an hour."),
        Lang::Es => format!("Tú eliges, de {from} a {to} por hora."),
        Lang::De => format!("Du wählst, von {from} bis {to} pro Stunde."),
        Lang::Fr => format!("Vous choisissez, de {from} à {to} par heure."),
    }
}

pub const fn preset_name(lang: Lang, preset: PacePreset) -> &'static str {
    match preset {
        PacePreset::Story => PRESET_STORY.get(lang),
        PacePreset::Immersive => PRESET_IMMERSIVE.get(lang),
        PacePreset::Cinematic => PRESET_CINEMATIC.get(lang),
        PacePreset::Custom => PRESET_CUSTOM.get(lang),
    }
}

/// What a preset buys (plan 4.3), in the customer's words.
pub const fn preset_description(lang: Lang, preset: PacePreset) -> &'static str {
    match preset {
        PacePreset::Story => PRESET_STORY_DETAIL.get(lang),
        PacePreset::Immersive => PRESET_IMMERSIVE_DETAIL.get(lang),
        PacePreset::Cinematic => PRESET_CINEMATIC_DETAIL.get(lang),
        PacePreset::Custom => PRESET_CUSTOM_DETAIL.get(lang),
    }
}

const PRESET_STORY: Tr = Tr::new(["Story", "Historia", "Geschichte", "Histoire"]);
const PRESET_IMMERSIVE: Tr = Tr::new(["Immersive", "Inmersivo", "Immersiv", "Immersif"]);
const PRESET_CINEMATIC: Tr = Tr::new(["Cinematic", "Cinematográfico", "Filmisch", "Cinématique"]);
const PRESET_CUSTOM: Tr = Tr::new([
    "Custom",
    "Personalizado",
    "Benutzerdefiniert",
    "Personnalisé",
]);
const PRESET_STORY_DETAIL: Tr = Tr::new([
    "Narration and text first, with art the table already has. No video.",
    "Primero narración y texto, con las imágenes que la mesa ya tiene. Sin vídeo.",
    "Zuerst Erzählung und Text, mit den Bildern, die der Tisch schon hat. Kein Video.",
    "D'abord la narration et le texte, avec les images que la table possède déjà. Pas de vidéo.",
]);
const PRESET_IMMERSIVE_DETAIL: Tr = Tr::new([
    "Spoken voices and new scene pictures from time to time.",
    "Voces habladas y nuevas imágenes de escena de vez en cuando.",
    "Gesprochene Stimmen und gelegentlich neue Szenenbilder.",
    "Voix parlées et nouvelles images de scène de temps en temps.",
]);
const PRESET_CINEMATIC_DETAIL: Tr = Tr::new([
    "More frequent new pictures. Video always asks first.",
    "Imágenes nuevas con más frecuencia. El vídeo siempre pregunta antes.",
    "Häufiger neue Bilder. Video fragt immer zuerst nach.",
    "Des images nouvelles plus souvent. La vidéo demande toujours d'abord.",
]);
const PRESET_CUSTOM_DETAIL: Tr = Tr::new([
    "You set the most the table may spend in an hour.",
    "Tú fijas lo máximo que la mesa puede gastar en una hora.",
    "Du legst fest, wie viel der Tisch höchstens in einer Stunde ausgeben darf.",
    "Vous fixez le montant maximum que la table peut dépenser en une heure.",
]);

const MINUTE: Tr = Tr::new(["minute", "minuto", "Minute", "minute"]);
const MINUTES: Tr = Tr::new(["minutes", "minutos", "Minuten", "minutes"]);
const HOUR: Tr = Tr::new(["hour", "hora", "Stunde", "heure"]);
const HOURS: Tr = Tr::new(["hours", "horas", "Stunden", "heures"]);
const ABOUT: Tr = Tr::new(["About", "Aproximadamente", "Etwa", "Environ"]);

/// A count with its unit in the language's plural form.
fn counted(lang: Lang, count: u32, one: Tr, many: Tr) -> String {
    let unit = if count == 1 { one } else { many };
    format!("{count} {}", unit.get(lang))
}

/// "About 1 hour 5 minutes": how long the credit lasts at a rate.
pub fn runway(lang: Lang, minutes: u32) -> String {
    let (hours, rest) = (minutes / 60, minutes % 60);
    let words = match (hours, rest) {
        (0, minutes) => counted(lang, minutes, MINUTE, MINUTES),
        (hours, 0) => counted(lang, hours, HOUR, HOURS),
        (hours, minutes) => format!(
            "{} {}",
            counted(lang, hours, HOUR, HOURS),
            counted(lang, minutes, MINUTE, MINUTES)
        ),
    };
    format!("{} {words}", ABOUT.get(lang))
}
