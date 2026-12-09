//! Scene transitions from player movement: "we walk to the town square", "we enter the hidden
//! door" and "we run down the hallway" become one typed path, [`types::MoveIntent`] to
//! [`types::SceneDesign`] to [`types::PlateBrief`] to a new plate
//! (`planning/scene-transitions.md`).
//!
//! Reading order: `types` (the frozen shared contract), `interpret` (a line to a move),
//! `design` (a move to a scene design), `brief` (a design to the image prompt and character
//! references), `transition` (the state of one transition, its deadlines and its records) and
//! `walk` (the sights shown on the way to the place, one after the other) and `approach` (steps
//! toward something on screen, each a plate continuing the one before).
//!
//! Every stage is a pure function of its inputs so it can be run alone with a hand-written input,
//! and none of them calls a provider; the provider calls belong to the dev verbs and the host.

#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod approach;
pub mod brief;
#[cfg(feature = "dev-surfaces")]
pub mod cli;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod cli;
pub mod design;
pub mod interpret;
#[cfg(feature = "dev-surfaces")]
pub mod routes;
#[cfg(not(feature = "dev-surfaces"))]
#[allow(dead_code, unused_imports, reason = "developer-only code")]
pub(crate) mod routes;
pub mod transition;
pub mod types;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod walk;

#[cfg(test)]
mod approach_tests;
#[cfg(test)]
mod brief_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod cli_tests;
#[cfg(test)]
mod design_tests;
#[cfg(test)]
mod interpret_tests;
#[cfg(test)]
mod transition_tests;
#[cfg(test)]
mod types_tests;
#[cfg(test)]
mod walk_tests;
