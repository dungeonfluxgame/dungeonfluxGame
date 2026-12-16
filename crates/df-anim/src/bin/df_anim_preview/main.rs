//! `df_anim_preview`: renders a df-anim request to standard-skeleton frames for the Rig
//! Explorer. Native only.
//!
//! ```text
//! df_anim_preview --scenario <name> [--height <m>]
//!     [--rig <glb> --skeletons <json> [--convention <name>]]
//! df_anim_preview [--height <m>] [--rig ...] < request.json
//! df_anim_preview --list
//! ```
//!
//! A request (stdin JSON, or a built-in scenario, which is a preset request) names mixer layers
//! of synthesized motions (blend mode, bone mask, weight, start, sync group, optional
//! impact-locked retime), a terrain, an optional walk across it with foot placement (which
//! needs a rig: `--rig` and `--skeletons`) and an optional ragdoll take-over (backend, and
//! mode `collapse`, `knockback`, `blast` or `stagger`, and for collapse, knockback and blast on
//! Rapier the protective `reflex`: `off`, `defend`, `guard`, `brace` or `curl`, and for `defend`
//! what it does `once_down`: `cover_up`, `writhe` or `black_out`). A `machine` request may name
//! df-anim's motion database in place of inline clips (`machine.database`: the index file's
//! path and a weapon class), whose guard and gaits it then stands and travels by, and whose
//! clips its cues ask for by `motion` (a move key and, for a directed move, a direction; the
//! track's `fit` says which form was asked, `whole_body` or `overlay`). A `duel` request (see
//! the crate's README, "The duel request") renders two figures who attack each other in turn,
//! every attack answered by a defence timed to it. In place of layers a request may hold a
//! `start_pose` (a standard frame, plus the frame `previous_s` before it for velocity) so a
//! ragdoll takes over mid-animation from the viewer's frame. The answer is one JSON object:
//! `label`, `summary`, `backend`, `terrain`, `world_grounded`, `hold`, `fps`, `duration_s`,
//! `reflex_track` (each change of what the ragdoll's muscles do: `{"t_s", "action"}`),
//! `machine_track` (a machine request's log: each ask `{"t_s", "asked", "outcome"}` with the
//! combat move's `group`, each change of state `{"t_s", "travel", "action", "released",
//! "off_feet"}`, and each ragdoll hand-over `{"t_s", "ragdoll"}`; empty otherwise),
//! `combat_moves` (with a machine's `combat`: every move of df-anim's catalog, `{"id",
//! "group"}`; null otherwise),
//! `footsteps` (where a walk's planned soles stand: `{"left", "heel", "tip", "contact_s",
//! "lift_s"}`, empty when the walk is not footstep-planned), `pace_track` (a paced walk's
//! speed and pace at each frame: `{"t_s", "speed_m_s", "pace"}`, empty otherwise) and
//! `frames` (each `{"rotations": [[x, y, z, w]; 22], "hips_travel": [x, y, z]}`, validated
//! through df-rig's clip format). `--height` is the figure's standing height in metres; its
//! hip height is 0.53 of it.

#[cfg(not(target_arch = "wasm32"))]
mod cli;
#[cfg(not(target_arch = "wasm32"))]
mod duel;
#[cfg(not(target_arch = "wasm32"))]
mod export;
#[cfg(not(target_arch = "wasm32"))]
mod machine;
#[cfg(not(target_arch = "wasm32"))]
mod ragdoll;
#[cfg(not(target_arch = "wasm32"))]
mod render;
#[cfg(not(target_arch = "wasm32"))]
mod scenarios;
#[cfg(not(target_arch = "wasm32"))]
mod spec;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    cli::main()
}

#[cfg(target_arch = "wasm32")]
fn main() {}
