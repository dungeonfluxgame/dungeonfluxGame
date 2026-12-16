//! Synthetic pressure only. Reports measurements without approving physical-device G02.

mod callback_capacity;
mod callback_progress;
mod connection_credit;
mod pressure;
mod probes;
mod support;
mod ui;

pub(super) use support::save_report;
pub(super) use ui::install;
