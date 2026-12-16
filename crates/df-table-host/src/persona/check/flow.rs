//! One check, start to finish: the judge, the call, the roll, the card and the result.
//!
//! The judge says whether a roll is called. If it is, the dice are drawn from the host's recording
//! dice (real entropy in play) and resolved by `df-rules` before anything is said, so both lines
//! can be worded while nothing waits on the model and the table never hears a pause. Nothing shows
//! the dice yet. Then the dungeon master says the call and the run waits for it to be heard out
//! (the narrator's 3 s plus 70 ms a character), the roll card
//! goes on the TV, the dice tumble, and once the sum is on screen at the latest the dungeon master
//! reads the result. The card is held until the result line is heard out and two seconds more
//! (never under the page's six seconds) and then cleared. An attack that hits rolls its weapon's
//! damage at once from the same sheet entry (every die twice on a Critical Hit, SRD 5.2.1 page 16):
//! once the attack's card is cleared the damage card goes up, the dungeon master reads it, and it
//! is held and cleared the same way. With TTS off each line is shown as text only, and the audit
//! line says so.
//!
//! The waits go through a [`Pacer`], so the order and the times are tested on a virtual clock.
//!
//! Audit lines (times are milliseconds from the start of the run): `CHECK called at_ms=..
//! kind=.. skill=.. dc=.. mode=.. grounds=.. voice=..`, `CHECK rolled at_ms=.. drawn_ms=.. dice=..
//! total=.. outcome=.. natural=..`, `CHECK shown at_ms=.. id=.. revision=.. min_hold_ms=..`,
//! `CHECK result_read start_ms=.. end_ms=.. voice=..`, `CHECK cleared at_ms=.. hold_ms=..`, after a
//! hit `CHECK damage at_ms=.. dice=.. total=.. crit=yes|no` and, when no roll is called, `CHECK
//! skipped character=.. reason=..`.

mod context;
mod influence;
mod narrative;
mod pacer;
mod run;
#[cfg(test)]
mod tests;
mod wording;

pub(super) use self::context::{
    hero_has_non_proficient_armor, hydrate_live_context, rolling_seat, scene_creatures_here,
};
pub(super) use self::influence::InfluenceLockouts;
#[cfg(all(test, feature = "dev-surfaces"))]
pub(super) use self::influence::{
    INFLUENCE_LOCKOUT_SECS, SocialInfluenceContext, resolve_social_influence,
};
pub(super) use self::pacer::{Pacer, RunClock};
#[cfg(all(test, feature = "dev-surfaces"))]
pub(super) use self::run::dm_called;
pub(super) use self::run::run_check;
