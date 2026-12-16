//! Per-frame character rig posing, motion-engine stepping, foot/arm IK, weapon holds, and
//! instance buffer allocation for [`super::ModelStage`].

mod arm_ik;
mod finalize;
mod footing;
mod holds;
mod pose;
mod update;
