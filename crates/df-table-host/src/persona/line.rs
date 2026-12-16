//! One line of a persona, in one model call: the facts, the question, the checks of the answer and
//! what the line does to the character (`planning/persona-emotion.md`).
//!
//! The answer is one closed JSON: the line, the behavior and fired triggers, the secrets given
//! away and a leak flag, the quote, the `gaps` (what the question needed that the persona and the
//! world facts do not hold), the `appraisal` of what was just said and the model's own check that
//! the line repeats `recent`. A model judges all of it, by meaning; code only validates every id
//! and number against the lists, makes a fired trigger's behavior the line's, clamps a quote with
//! the bible and keeps the state. What the line moves (what the speaker carries, a trade with
//! someone present) is judged once the words exist, by small calls of their own (`line_judges`).
//!
//! The facts are compact, the stable part first (`context`: the character, the voice, the world as
//! this character sees it, the others, the scene) and the part that changes last (`now`: the
//! state, the recent lines, the asker, the situation, the question), so a prefix cache can hit.
//! The audit line `PERSONA said id=.. model_ms=.. total_ms=.. leak_suspect=.. retried=.. gaps=..`
//! never holds persona text, a situation, a question or a line.

mod facts;
mod pricing;
mod prompts;
mod say;
mod schema;
mod settle;

pub(super) use self::facts::state_facts;
pub(super) use self::prompts::Occasion;
pub(super) use self::say::{millis, say_line};
pub(super) use self::schema::{emotion_config, nullable};

#[cfg(test)]
mod prompt_guardrail_tests {
    use super::prompts::SAY_INSTRUCTION;

    #[test]
    fn say_instruction_bans_nsfw_and_legacy_trademarks() {
        let lower = SAY_INSTRUCTION.to_ascii_lowercase();
        assert!(lower.contains("nsfw") && lower.contains("sexually explicit"));
        assert!(lower.contains("srd 5.2.1"));
        assert!(!lower.contains("dungeon master"));
        assert!(!lower.contains("d&d"));
    }
}
