//! The fixture host's dev routes: loopback only. The harness reads the barrier events through
//! them, sets the row before it releases an input, and reads what the host noted.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::response::Response;
use axum::routing::post;

use super::limits::LONGEST_BARRIER_WAIT;
use super::request::{BarrierQuery, Barriers, FixtureRouteError, RowSet};
use super::{FixtureHost, installed};
use crate::dev_http::{read_body, reply};

/// The paths of the routes.
pub mod path {
    /// `POST`: the barrier events after one, waiting for the first (`BarrierQuery`).
    pub const BARRIERS: &str = "/dev/fixture/barriers";
    /// `POST`: starts the row of an action (`RowSet`).
    pub const ROW: &str = "/dev/fixture/row";
    /// `POST`: what the fixture host noted (`FixtureReport`).
    pub const STATE: &str = "/dev/fixture/state";
}

fn host() -> Result<Arc<FixtureHost>, FixtureRouteError> {
    installed().ok_or(FixtureRouteError::NotInstalled)
}

async fn barriers(bytes: Result<Bytes, BytesRejection>) -> Response {
    let result = async {
        let query: BarrierQuery = read_body(bytes)?;
        let wait = Duration::from_millis(query.wait_ms).min(LONGEST_BARRIER_WAIT);
        let events = host()?.wait_for(query.after, wait).await;
        Ok::<_, FixtureRouteError>(Barriers { events })
    }
    .await;
    reply(result)
}

async fn row(bytes: Result<Bytes, BytesRejection>) -> Response {
    let result = async {
        let RowSet { row } = read_body(bytes)?;
        host()?.set_row(row);
        Ok::<_, FixtureRouteError>(RowSet { row })
    }
    .await;
    reply(result)
}

async fn state() -> Response {
    reply(host().map(|host| host.report()))
}

/// The fixture host's dev routes.
pub fn router() -> Router {
    Router::new()
        .route(path::BARRIERS, post(barriers))
        .route(path::ROW, post(row))
        .route(path::STATE, post(state))
}
