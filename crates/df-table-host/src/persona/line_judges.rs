//! What a said line does besides its words, each judged by a small call of its own once the words
//! exist (`planning/interaction-engine.md`): what it moves of what the speaker carries
//! (`judge_inventory`) and the trade it makes with someone present (`judge_deal`). Each answers a
//! closed schema whose ids are the holdings shown; code checks every id and count (`judged_miss`,
//! `deal_miss`) and asks again with why, at most `JUDGE_ATTEMPTS` times in all; an answer that
//! still does not stand is no change or no deal (`PERSONA judge_gave_up`). The two run together,
//! and the line waits for both, so a caller sees one consistent result. These judges are the one
//! owner of what a line moves: the line call words the speech and the feeling.
//!
//! Audit lines: `PERSONA inventory_judged id= expected= occasion= entries= ms=`, `PERSONA
//! deal_judged id= counterparty= state= gives= gets= ms= claims_exchange= because=`, `PERSONA
//! deal_sides_normalized id= state=` and `PERSONA judge_gave_up judge= id= attempts= reason=` (the
//! last refusal: typed keys for the inventory; for a deal, a check's key or code's own sentence of
//! ids).

mod deal;
mod inventory;
mod quest;
mod riddle;

use serde::Serialize;
use serde_json::{Value, json};

use df_ai::text::TextRequest;
use df_ai::text_attempts::OperationKey;

use self::deal::{JudgedDeal, judge_deal};
use self::inventory::judge_inventory;
use super::generate::{compact, operation_key, text_request};
use super::handles::Handles;
use super::request::{LineError, PersonaError};
use crate::state::AppState;
use crate::text::{TextAskError, TextRoute};
use crate::world::inventory::coin_of;
use crate::world::{DealRecord, InventoryDelta, InventoryItem, InventoryReason, without_deal};

pub(super) use self::deal::Trade;
pub(super) use self::quest::judge_quest_pick;
pub(super) use self::riddle::{RiddleAsk, judge_riddle};
pub use self::riddle::{RiddleJudged, RiddleVerdict};

/// How many times a judge is asked about one line, the first asking included: a model that keeps
/// misjudging must not hold a line (and the day) up.
const JUDGE_ATTEMPTS: usize = 3;

/// The log key of a judge's answer that is not the object asked for.
const MALFORMED: &str = "malformed";

/// What the judges of a said line read: the words, what they were meant to do, the talk before
/// them as the speaker was shown it, and what the speaker holds.
pub(super) struct SaidWords<'a> {
    pub(super) character: &'a str,
    pub(super) line: &'a str,
    pub(super) intent: Option<&'a str>,
    pub(super) recent: &'a [String],
    pub(super) inventory: &'a [InventoryItem],
    pub(super) present_ids: &'a [String],
    /// What the line is, for what it may use up.
    pub(super) occasion: LineOccasion,
}

/// What a said line is, as the inventory judge is told it (`now.occasion`): work in progress uses
/// nothing up, and work finished uses up its supplies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LineOccasion {
    /// A declaration of what the hands are doing now (`persona declare`).
    Declaring,
    /// An ordinary line.
    Speaking,
    /// A line the caller expects to move what the character carries (`expect=inventory`): work
    /// finished. The inventory is judged then even when the speaker holds nothing yet.
    Finishing,
    /// A deed whose outcome a roll decides after it is said (`expect=attempt`): it moves nothing
    /// yet, so the inventory is not judged; what came of it is judged later, as finishing.
    Attempting,
}

impl LineOccasion {
    fn key(self) -> &'static str {
        match self {
            Self::Declaring => "declaring",
            Self::Speaking => "speaking",
            Self::Finishing => "finishing",
            Self::Attempting => "attempting",
        }
    }
}

/// What a said line moves, as its judges found it.
#[derive(Default)]
pub(super) struct LineEffects {
    /// What the line moves of what the speaker carries, checked against it (`judged_miss`).
    pub(super) inventory_changes: Vec<InventoryDelta>,
    /// The judged entries that belonged to a trade (`item:reason`), moved by the deal alone.
    pub(super) deal_entries: Vec<String>,
    /// The deal the line makes with someone present, settled only when the line accepts it.
    pub(super) deal: Option<DealRecord>,
    /// Whether the deal judge found the line says goods or money change hands now.
    pub(super) claims_exchange: bool,
}

/// What the line `said` moves: the inventory judged when the speaker holds anything (or the line
/// finishes work), the deal when someone present holds anything to trade (`trade`), the two at
/// once. The time the calls took together, in milliseconds, comes with it.
pub(super) async fn judge_effects(
    app: &AppState,
    route: &TextRoute,
    said: &SaidWords<'_>,
    trade: Option<&Trade>,
    handles: &Handles,
) -> Result<(LineEffects, u64), PersonaError> {
    let carrying = said.occasion == LineOccasion::Finishing
        || (said.occasion != LineOccasion::Attempting && !said.inventory.is_empty());
    let inventory = async {
        if carrying {
            judge_inventory(app, route, said).await.map(Some)
        } else {
            Ok(None)
        }
    };
    let deal = async {
        match trade {
            Some(trade) => judge_deal(app, route, said, trade, handles).await.map(Some),
            None => Ok(None),
        }
    };
    let (inventory, deal) = tokio::join!(inventory, deal);
    let (changes, inventory_ms) = inventory?.unwrap_or_default();
    let (
        JudgedDeal {
            deal,
            claims_exchange,
        },
        deal_ms,
    ) = deal?.unwrap_or_default();
    // Goods pass between owners only by a deal both sides agree to, never by one line's word: a
    // sale, a purchase or a gift listed is taken out, and so is a loss of what the deal hands
    // over or a gain of what it receives.
    let (changes, mut deal_entries) = without_deal(changes);
    let others: Vec<InventoryItem> = trade
        .map(|trade| trade.others.values().flatten().cloned().collect())
        .unwrap_or_default();
    let (inventory_changes, traded): (Vec<InventoryDelta>, Vec<InventoryDelta>) =
        changes.into_iter().partition(|delta| {
            deal.as_ref()
                .is_none_or(|deal| !named_by(deal, delta, (said.inventory, &others)))
        });
    deal_entries.extend(traded.iter().map(|delta| {
        format!(
            "{}:{}",
            crate::world::logged_id(&delta.item),
            delta.reason.map_or("-", InventoryReason::key)
        )
    }));
    let effects = LineEffects {
        inventory_changes,
        deal_entries,
        deal,
        claims_exchange,
    };
    Ok((effects, inventory_ms + deal_ms))
}

/// Whether `deal` is what moves what `delta` lists: its item is named on either side of the terms
/// (a ware bought is never also used up by the words that buy it: "I'll take one ration" moves
/// the ration only by the deal), or, for a coin of the speaker's (`held`: the speaker's holdings
/// and the others'), the terms name any money at all, since money is paid from the purse with
/// change in whatever coins it holds.
fn named_by(
    deal: &DealRecord,
    delta: &InventoryDelta,
    (inventory, others): (&[InventoryItem], &[InventoryItem]),
) -> bool {
    let money = deal
        .gives
        .iter()
        .any(|named| coin_of(inventory, &named.item).is_some())
        || deal
            .gets
            .iter()
            .any(|named| coin_of(others, &named.item).is_some());
    deal.gives
        .iter()
        .chain(&deal.gets)
        .any(|named| named.item == delta.item)
        || (money && coin_of(inventory, &delta.item).is_some())
}

/// A list of item ids and counts, its ids closed to `ids` when there are any.
fn counted(description: &str, ids: &[String]) -> Value {
    let mut item = json!({ "type": "string" });
    if !ids.is_empty() {
        item["enum"] = json!(ids);
    }
    json!({
        "type": "array",
        "description": description,
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["item", "count"],
            "properties": { "item": item, "count": { "type": "integer" } },
        },
    })
}

/// Asks a judge once and reads the answer with `read`. An answer that is not the object asked for
/// is answered as why (`Ok(Err(..))`), to be asked again as one of the judge's attempts, never a
/// refusal of the line; only a text service that gives no answer fails it.
async fn ask_judge<T>(
    route: &TextRoute,
    key: &OperationKey,
    request: &TextRequest,
    read: impl Fn(&Value) -> Result<T, LineError>,
) -> Result<Result<T, String>, PersonaError> {
    match route.ask(key, request, read).await {
        Ok(asked) => Ok(Ok(asked.value)),
        Err(TextAskError::AnswerRefused(error) | TextAskError::ReplayRefused(error)) => Ok(Err(
            format!("your answer was not the object asked for: {error}"),
        )),
        Err(error) => Err(error.into()),
    }
}

/// The `PERSONA judge_gave_up` line of a `judge` whose last answer about `character`'s line was
/// still refused for `reason` after every attempt.
fn gave_up(app: &AppState, judge: &str, character: &str, reason: &str) {
    app.record_line(format!(
        "PERSONA judge_gave_up judge={judge} id={character} attempts={JUDGE_ATTEMPTS} \
         reason={reason}"
    ));
}

/// One judge's asking about one line, for [`judge_until_valid`]: its log names (`judge` in `PERSONA
/// judge_gave_up judge=`, `retry` the fields of its `WORLD retry` line before `attempt=`), whose
/// line it is (`speaker`), and its call: the operation kind, the instruction, the output's name and
/// schema, and the facts (`context`, and `now`, which takes the `retry_reason` of an asking again).
pub(super) struct JudgeCall<'a> {
    pub(super) judge: &'a str,
    pub(super) retry: String,
    pub(super) speaker: &'a str,
    pub(super) operation: &'a str,
    pub(super) instruction: &'a str,
    pub(super) output: &'a str,
    pub(super) schema: Value,
    pub(super) context: Value,
    pub(super) now: Value,
}

/// A judge's answer refused: what the judge is told when it is asked again (`note`) and the log's
/// reason (a key, or code's own sentence of ids for a deal).
pub(super) struct JudgeMiss {
    pub(super) note: String,
    pub(super) reason: String,
}

/// Asks the judge of `call` until its answer, read with `read`, stands against `check`: a refused
/// answer (one that is not the object asked for, or one `check` refuses) is asked again with every
/// refusal so far as `now.retry_reason`, one `WORLD retry <retry> attempt= reason=` line each
/// time, at most `JUDGE_ATTEMPTS` times in all; none stands then (`PERSONA judge_gave_up`). Only a
/// text service that gives no answer fails it.
pub(super) async fn judge_until_valid<A, T>(
    app: &AppState,
    route: &TextRoute,
    call: JudgeCall<'_>,
    read: impl Fn(&Value) -> Result<A, LineError>,
    mut check: impl FnMut(A) -> Result<T, JudgeMiss>,
) -> Result<Option<T>, PersonaError> {
    let mut refusals: Vec<String> = Vec::new();
    loop {
        let mut now = call.now.clone();
        if !refusals.is_empty() {
            now["retry_reason"] = json!(refusals.join(" | "));
        }
        let facts = compact(json!({ "context": call.context, "now": now }));
        let request = text_request(
            route.profile(),
            call.instruction,
            facts,
            call.output,
            call.schema.clone(),
        );
        let key = operation_key(call.operation)?;
        let miss = match ask_judge(route, &key, &request, &read).await? {
            Ok(answer) => match check(answer) {
                Ok(judged) => return Ok(Some(judged)),
                Err(miss) => miss,
            },
            Err(malformed) => JudgeMiss {
                note: malformed,
                reason: MALFORMED.to_owned(),
            },
        };
        refusals.push(miss.note);
        if refusals.len() == JUDGE_ATTEMPTS {
            gave_up(app, call.judge, call.speaker, &miss.reason);
            return Ok(None);
        }
        app.record_line(format!(
            "WORLD retry {} attempt={} reason={}",
            call.retry,
            refusals.len() + 1,
            miss.reason
        ));
    }
}
