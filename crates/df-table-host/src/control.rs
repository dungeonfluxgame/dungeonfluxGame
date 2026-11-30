//! The control listener of a placed host (`planning/hosted-placement.md` 2.2, 3.5; slice note
//! `planning/placement-slices/H1-host-production-start.md`): `GET /control/status` and nothing
//! else, on the loopback address `--control` names.
//!
//! Every request is authenticated first, whatever its path: `Authorization: HMAC <ts>.<nonce>.<mac>`
//! checked by `ControlKey::verify_request` over a clock and a bounded nonce cache, so a caller
//! without the control key cannot tell a mounted route from an unmounted one. Only then is the
//! route looked up. `/control/revoke` is mounted by slice H3 (it owns the revocation state) and
//! `/control/drain` by L1; until then they answer 404 like any other address.
//!
//! The status says what the host knows of itself. Until runner S5 composes the production runner
//! there is no engine, no lobby and no claim, so the report says `engine: false` and `run:
//! AwaitingClaim`, which the portal never accepts as ready ([`Readiness::AwaitingRunner`]). The
//! revision and the digests are what the host was given; a digest it has not been given is empty
//! and equals nothing the portal compares it with.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use df_campaign::clock::Clock;
use df_campaign::table_link::callback::{ControlAuthCause, ControlNonceCache, ControlRequest};
use df_campaign::table_link::status::{RunState, StartExit, StartPhase, StatusReport};
use df_campaign::table_link::token::ControlKey;
use df_campaign::table_link::{PlacementId, WireId};
use df_types::{CampaignId, SessionId};
use tokio::net::TcpListener;

use crate::descriptor::PlacedStart;
use crate::player::StopSignals;
use crate::release::ReleaseSeal;

/// The one route the control listener mounts.
pub const STATUS_PATH: &str = "/control/status";

/// How a placed host reports its own readiness. Runner S5 adds the states of a composed runner;
/// until then the host is never ready, and says why in a type rather than by leaving fields out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readiness {
    /// The production runner is not composed (runner S5): no engine, no lobby, no claim.
    AwaitingRunner,
}

impl Readiness {
    /// Whether the engine is started.
    pub fn engine(self) -> bool {
        match self {
            Self::AwaitingRunner => false,
        }
    }

    /// The run state the report carries.
    pub fn run(self) -> RunState {
        match self {
            Self::AwaitingRunner => RunState::AwaitingClaim {},
        }
    }

    /// The start progress the report carries.
    pub fn start_phase(self) -> StartPhase {
        match self {
            Self::AwaitingRunner => StartPhase::Idle,
        }
    }
}

/// What `GET /control/status` answers from: the identity the descriptor named, this process's
/// invocation and its readiness. Nothing here is secret.
#[derive(Debug)]
pub struct PlacedStatus {
    placement_id: WireId<PlacementId>,
    generation: u64,
    session: WireId<SessionId>,
    campaign: WireId<CampaignId>,
    revision: String,
    assets_digest: String,
    catalog_digest: String,
    invocation_id: String,
    readiness: Readiness,
    fault: Mutex<Option<StartExit>>,
}

impl PlacedStatus {
    /// The status of a host that passed its start checks and serves the release `seal` names. The
    /// catalog digest is empty until a catalog (S5) binds it.
    pub fn new(start: &PlacedStart, seal: ReleaseSeal) -> Self {
        let descriptor = &start.descriptor;
        Self {
            placement_id: descriptor.placement_id,
            generation: descriptor.generation,
            session: descriptor.session,
            campaign: descriptor.campaign,
            revision: seal.revision,
            assets_digest: seal.assets_digest,
            catalog_digest: String::new(),
            invocation_id: start.invocation_id.clone(),
            readiness: Readiness::AwaitingRunner,
            fault: Mutex::new(None),
        }
    }

    /// Records a typed failure after the listener existed (`StatusReport::fault`); the first one
    /// stands.
    pub fn set_fault(&self, exit: StartExit) {
        self.fault
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(exit);
    }

    /// The host's readiness.
    pub fn readiness(&self) -> Readiness {
        self.readiness
    }

    /// The report as of now. The applied link generation and membership revision are zero: this
    /// host has applied none (H3 does).
    pub fn report(&self) -> StatusReport {
        StatusReport {
            placement_id: self.placement_id,
            generation: self.generation,
            session: self.session,
            campaign: self.campaign,
            revision: self.revision.clone(),
            assets_digest: self.assets_digest.clone(),
            catalog_digest: self.catalog_digest.clone(),
            invocation_id: self.invocation_id.clone(),
            engine: self.readiness.engine(),
            run: self.readiness.run(),
            fault: *self.fault.lock().unwrap_or_else(PoisonError::into_inner),
            start_phase: self.readiness.start_phase(),
            links_generation: 0,
            members_revision: 0,
            room_code: None,
        }
    }
}

/// Takes one audit line (never a secret) into the host's shared record.
pub type AuditSink = Arc<dyn Fn(String) + Send + Sync>;

/// What the control routes need: the key that authenticates callers, the clock and nonce cache
/// that bound replay, and the status.
pub struct ControlState {
    key: ControlKey,
    clock: Arc<dyn Clock>,
    nonces: Mutex<ControlNonceCache>,
    status: Arc<PlacedStatus>,
    audit: AuditSink,
}

impl ControlState {
    /// Control state over `key`, with the nonce cache the caller chooses (production:
    /// `ControlNonceCache::default()`; tests inject a controlled clock).
    pub fn new(
        key: ControlKey,
        status: Arc<PlacedStatus>,
        clock: Arc<dyn Clock>,
        nonces: ControlNonceCache,
        audit: AuditSink,
    ) -> Self {
        Self {
            key,
            clock,
            nonces: Mutex::new(nonces),
            status,
            audit,
        }
    }
}

/// The word an audit line carries for a refused authorization.
fn cause_key(cause: ControlAuthCause) -> &'static str {
    match cause {
        ControlAuthCause::Malformed => "malformed",
        ControlAuthCause::BadMac => "bad_mac",
        ControlAuthCause::Skewed => "skewed",
        ControlAuthCause::Stale => "stale",
        ControlAuthCause::Replayed => "replayed",
        ControlAuthCause::CacheFull => "cache_full",
    }
}

/// The control routes: every request is authenticated, then only `GET /control/status` is
/// answered.
pub fn router(state: Arc<ControlState>) -> Router {
    Router::new().fallback(handle).with_state(state)
}

/// The most bytes of body a control request may carry, and the longest it may take to arrive. The
/// MAC covers the body's digest, so the body is read (bounded) before the request is judged.
pub const MAXIMUM_CONTROL_BODY_BYTES: usize = 4 * 1024;
/// How long the body of a control request may take to arrive.
pub const CONTROL_BODY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

async fn handle(State(control): State<Arc<ControlState>>, request: Request) -> Response {
    let (request, body) = request.into_parts();
    let body = match tokio::time::timeout(
        CONTROL_BODY_DEADLINE,
        axum::body::to_bytes(body, MAXIMUM_CONTROL_BODY_BYTES),
    )
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let method = request.method.clone();
    let path = request.uri.path().to_owned();
    // The MAC covers the target as sent, so a query string is part of what the caller signed.
    let target = request
        .uri
        .path_and_query()
        .map_or_else(|| path.clone(), |target| target.as_str().to_owned());
    let header = request
        .headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let verdict = match header {
        None => Err(ControlAuthCause::Malformed),
        Some(header) => {
            let signed = ControlRequest {
                method: method.as_str(),
                path: &target,
                body: &body,
            };
            let mut nonces = control
                .nonces
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            control
                .key
                .verify_request(header, &signed, control.clock.as_ref(), &mut nonces)
                .map_err(|error| error.cause)
        }
    };
    if let Err(cause) = verdict {
        (control.audit)(format!("CONTROL refused cause={}", cause_key(cause)));
        return match cause {
            ControlAuthCause::CacheFull => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::UNAUTHORIZED,
        }
        .into_response();
    }
    if path != STATUS_PATH {
        return StatusCode::NOT_FOUND.into_response();
    }
    if method != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    match serde_json::to_vec(&control.status.report()) {
        Ok(body) => {
            let mut response = (StatusCode::OK, body).into_response();
            let headers = response.headers_mut();
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Serves the control routes on `listener` until `stop` fires, like the player listener does:
/// a few connections at once, a header deadline, and every connection owned by the one task.
pub async fn serve(
    listener: TcpListener,
    state: Arc<ControlState>,
    stop: StopSignals,
) -> io::Result<()> {
    crate::player::serve_control(listener, router(state), stop).await
}
