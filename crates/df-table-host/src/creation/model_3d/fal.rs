//! Production `fal.ai` [`BattleModelPort`] adapter over hardened `df-providers` HTTP transport.

use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use axum::http::Uri;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::{Value, json};
use tokio::time::Instant;

use df_commerce::margin::{DEFAULT_MODEL_3D_MESH_MICRO_USD, DEFAULT_MODEL_3D_RIG_MICRO_USD};
use df_providers::{
    HttpMethod, HttpRequest, NativeHttp, NativeHttpCause, ProviderLimits, fetch_fal_binary,
    is_valid_credential,
};

use super::port::{
    BattleModelCause, BattleModelError, BattleModelFuture, BattleModelPort, MESHY_RIG_ENDPOINT,
    MeshOutput, MeshRequest, RigOutput, RigRequest, TRIPO_MULTIVIEW_ENDPOINT,
    TRIPO_SINGLE_ENDPOINT,
};

const FAL_QUEUE_ORIGIN: &str = "https://queue.fal.run";
const MAXIMUM_QUEUE_URL_BYTES: usize = 2_048;
const FAL_POLL_INTERVAL: Duration = Duration::from_secs(5);
const FAL_SINGLE_HTTP_TIMEOUT: Duration = Duration::from_secs(90);
const MAXIMUM_JSON_REQUEST_BYTES: usize = 32 * 1024 * 1024;
const MAXIMUM_JSON_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAXIMUM_GLB_BYTES: usize = 64 * 1024 * 1024;
const ALLOWED_GLB_MIMES: [&str; 2] = ["model/gltf-binary", "application/octet-stream"];

/// Configuration for [`FalBattleModelAdapter`].
#[derive(Clone)]
pub struct FalBattleModelConfig {
    credential: String,
    queue_origin: String,
    rig_enabled: bool,
    poll_interval: Duration,
    fixture: Option<SocketAddr>,
}

impl fmt::Debug for FalBattleModelConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FalBattleModelConfig")
            .field("queue_origin", &self.queue_origin)
            .field("rig_enabled", &self.rig_enabled)
            .field("fixture", &self.fixture)
            .finish_non_exhaustive()
    }
}

impl FalBattleModelConfig {
    /// Builds live fal.ai configuration validated against [`is_valid_credential`].
    pub fn live(credential: &str, rig_enabled: bool) -> Result<Self, BattleModelError> {
        let trimmed = credential.trim();
        if !is_valid_credential(trimmed) {
            return Err(BattleModelError::new(
                BattleModelCause::InvalidConfig,
                "invalid fal api credential",
            ));
        }
        Ok(Self {
            credential: trimmed.to_owned(),
            queue_origin: FAL_QUEUE_ORIGIN.to_owned(),
            rig_enabled,
            poll_interval: FAL_POLL_INTERVAL,
            fixture: None,
        })
    }

    /// Builds a loopback HTTP fixture configuration for deterministic transport testing.
    #[cfg(test)]
    pub fn loopback_fixture(
        address: SocketAddr,
        credential: &str,
        rig_enabled: bool,
    ) -> Result<Self, BattleModelError> {
        let mut config = Self::live(credential, rig_enabled)?;
        config.queue_origin = format!("http://{address}");
        config.poll_interval = Duration::from_millis(10);
        config.fixture = Some(address);
        Ok(config)
    }
}

/// Production [`BattleModelPort`] calling `fal.ai` Tripo multiview / single-view image-to-3d and
/// optional `fal-ai/meshy/rigging` over hardened `df-providers` HTTP transport (no retries).
pub struct FalBattleModelAdapter {
    config: FalBattleModelConfig,
}

impl fmt::Debug for FalBattleModelAdapter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FalBattleModelAdapter")
            .field("config", &self.config)
            .finish()
    }
}

impl FalBattleModelAdapter {
    /// Creates a new adapter from validated [`FalBattleModelConfig`].
    #[must_use]
    pub fn new(config: FalBattleModelConfig) -> Self {
        Self { config }
    }

    fn build_http(&self, remaining: Duration) -> Result<NativeHttp, BattleModelError> {
        let timeout = FAL_SINGLE_HTTP_TIMEOUT.min(remaining);
        if timeout.is_zero() {
            return Err(BattleModelError::new(
                BattleModelCause::Deadline,
                "deadline expired before fal request",
            ));
        }
        let limits = ProviderLimits::new(
            timeout,
            MAXIMUM_JSON_REQUEST_BYTES,
            MAXIMUM_JSON_RESPONSE_BYTES,
        )
        .build();
        NativeHttp::new(limits, self.config.fixture.is_some())
            .map_err(|error| BattleModelError::new(map_http_cause(error.cause), error.cause.key()))
    }

    async fn run_queue_job(
        &self,
        endpoint: &str,
        body: Value,
        deadline: Duration,
    ) -> Result<Value, BattleModelError> {
        let started = Instant::now();
        let remaining = || deadline.saturating_sub(started.elapsed());
        let http = self.build_http(remaining())?;
        let payload = serde_json::to_vec(&body).map_err(|error| {
            BattleModelError::new(BattleModelCause::InvalidInput, error.to_string())
        })?;
        let submit_url = format!("{}/{endpoint}", self.config.queue_origin);
        let submit_req = HttpRequest::fal_native(
            HttpMethod::Post,
            &submit_url,
            &self.config.credential,
            payload,
        )
        .with_operation("model_3d_submit");
        let submit_resp = http
            .execute(submit_req, remaining(), std::future::pending())
            .await
            .map_err(|error| {
                BattleModelError::new(map_http_cause(error.cause), error.cause.key())
            })?;
        if !(200..300).contains(&submit_resp.status) {
            return Err(BattleModelError::new(
                BattleModelCause::ProviderStatus(submit_resp.status),
                format!("fal submit returned HTTP {}", submit_resp.status),
            ));
        }
        let queued: Value = serde_json::from_slice(&submit_resp.body).map_err(|_| {
            BattleModelError::new(BattleModelCause::InvalidOutput, "unreadable fal queue JSON")
        })?;
        let status_url = queued
            .get("status_url")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BattleModelError::new(BattleModelCause::InvalidOutput, "missing status_url")
            })?
            .to_owned();
        let response_url = queued
            .get("response_url")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BattleModelError::new(BattleModelCause::InvalidOutput, "missing response_url")
            })?
            .to_owned();
        self.validate_queue_url(&status_url)?;
        self.validate_queue_url(&response_url)?;

        loop {
            let left = remaining();
            if left.is_zero() {
                return Err(BattleModelError::new(
                    BattleModelCause::Deadline,
                    "fal 3d job timed out while polling",
                ));
            }
            tokio::time::sleep(self.config.poll_interval.min(left)).await;
            let status_req = HttpRequest::fal_native(
                HttpMethod::Get,
                &status_url,
                &self.config.credential,
                Vec::new(),
            )
            .with_operation("model_3d_status");
            let status_resp = http
                .execute(status_req, remaining(), std::future::pending())
                .await
                .map_err(|error| {
                    BattleModelError::new(map_http_cause(error.cause), error.cause.key())
                })?;
            if !(200..300).contains(&status_resp.status) {
                return Err(BattleModelError::new(
                    BattleModelCause::ProviderStatus(status_resp.status),
                    format!("fal status returned HTTP {}", status_resp.status),
                ));
            }
            let polled: Value = serde_json::from_slice(&status_resp.body).map_err(|_| {
                BattleModelError::new(BattleModelCause::InvalidOutput, "unreadable status JSON")
            })?;
            if let Some(error_value) = polled.get("error").filter(|value| !value.is_null()) {
                let detail = error_value
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map_or_else(
                        || "fal queue reported error".to_owned(),
                        |text| format!("fal queue reported error: {text}"),
                    );
                return Err(BattleModelError::new(
                    BattleModelCause::ProviderFailed,
                    detail,
                ));
            }
            match polled.get("status").and_then(Value::as_str) {
                Some("COMPLETED") => break,
                Some("IN_QUEUE" | "IN_PROGRESS") => continue,
                Some("FAILED" | "CANCELLED") => {
                    return Err(BattleModelError::new(
                        BattleModelCause::ProviderFailed,
                        "fal queue reported failed status",
                    ));
                }
                Some(unexpected) => {
                    return Err(BattleModelError::new(
                        BattleModelCause::InvalidOutput,
                        format!("unexpected fal queue status: {unexpected}"),
                    ));
                }
                None => {
                    return Err(BattleModelError::new(
                        BattleModelCause::InvalidOutput,
                        "missing fal queue status",
                    ));
                }
            }
        }

        let result_req = HttpRequest::fal_native(
            HttpMethod::Get,
            &response_url,
            &self.config.credential,
            Vec::new(),
        )
        .with_operation("model_3d_result");
        let result_resp = http
            .execute(result_req, remaining(), std::future::pending())
            .await
            .map_err(|error| {
                BattleModelError::new(map_http_cause(error.cause), error.cause.key())
            })?;
        if !(200..300).contains(&result_resp.status) {
            return Err(BattleModelError::new(
                BattleModelCause::ProviderStatus(result_resp.status),
                format!("fal result returned HTTP {}", result_resp.status),
            ));
        }
        serde_json::from_slice(&result_resp.body).map_err(|_| {
            BattleModelError::new(
                BattleModelCause::InvalidOutput,
                "unreadable fal result JSON",
            )
        })
    }

    fn validate_queue_url(&self, url: &str) -> Result<(), BattleModelError> {
        let reject = |detail: &'static str| {
            Err(BattleModelError::new(
                BattleModelCause::InvalidOutput,
                detail,
            ))
        };
        if url.is_empty()
            || url.len() > MAXIMUM_QUEUE_URL_BYTES
            || url.bytes().any(|byte| !(0x21..=0x7e).contains(&byte))
            || url.contains(['#', '\\', '%'])
        {
            return reject("fal queue url failed confinement check");
        }
        let Ok(origin) = self.config.queue_origin.parse::<Uri>() else {
            return Err(BattleModelError::new(
                BattleModelCause::InvalidConfig,
                "invalid fal queue origin",
            ));
        };
        let Ok(parsed) = url.parse::<Uri>() else {
            return reject("unparseable fal queue url");
        };
        let (Some(origin_scheme), Some(origin_authority)) =
            (origin.scheme_str(), origin.authority())
        else {
            return Err(BattleModelError::new(
                BattleModelCause::InvalidConfig,
                "invalid fal queue origin",
            ));
        };
        let (Some(scheme), Some(authority)) = (parsed.scheme_str(), parsed.authority()) else {
            return reject("fal queue url missing scheme or authority");
        };
        if authority.as_str().contains('@') {
            return reject("fal queue url must not contain userinfo");
        }
        #[cfg(not(test))]
        let scheme_allowed = scheme.eq_ignore_ascii_case("https");
        #[cfg(test)]
        let scheme_allowed = scheme.eq_ignore_ascii_case("https")
            || (self.config.fixture.is_some() && scheme.eq_ignore_ascii_case("http"));
        if !scheme_allowed || !scheme.eq_ignore_ascii_case(origin_scheme) {
            return reject("fal queue url scheme not allowed");
        }
        let origin_port = effective_port(origin_scheme, origin_authority.port_u16());
        let parsed_port = effective_port(scheme, authority.port_u16());
        if !authority
            .host()
            .eq_ignore_ascii_case(origin_authority.host())
            || parsed_port.is_none()
            || parsed_port != origin_port
        {
            return reject("fal queue url left allowed origin");
        }
        let Some(path_and_query) = parsed.path_and_query() else {
            return reject("fal queue url missing path");
        };
        if !path_and_query.as_str().starts_with('/') {
            return reject("fal queue url path must start with /");
        }
        let path = path_and_query.path();
        if path.len() <= 1
            || path[1..]
                .split('/')
                .any(|segment| segment.is_empty() || matches!(segment, "." | ".."))
        {
            return reject("fal queue url path failed confinement check");
        }
        Ok(())
    }

    async fn download_glb(
        &self,
        url: &str,
        deadline: Duration,
    ) -> Result<Vec<u8>, BattleModelError> {
        let http = self.build_http(deadline)?;
        let (bytes, _mime) = fetch_fal_binary(
            &http,
            url,
            &ALLOWED_GLB_MIMES,
            MAXIMUM_GLB_BYTES,
            deadline,
            self.config.fixture,
        )
        .await
        .map_err(|cause| BattleModelError::new(map_http_cause(cause), cause.key()))?;
        if bytes.get(0..4) != Some(b"glTF".as_slice()) {
            return Err(BattleModelError::new(
                BattleModelCause::InvalidOutput,
                "downloaded binary is not a glTF 2.0 GLB",
            ));
        }
        Ok(bytes)
    }

    async fn run_mesh(
        &self,
        request: &MeshRequest,
        deadline: Duration,
    ) -> Result<MeshOutput, BattleModelError> {
        let started = Instant::now();
        let front_uri = data_uri(&request.front_mime, &request.front_image_bytes);
        let (endpoint, body) = match (&request.back_image_bytes, &request.back_mime) {
            (Some(back_bytes), Some(back_mime)) => {
                let back_uri = data_uri(back_mime, back_bytes);
                (
                    TRIPO_MULTIVIEW_ENDPOINT,
                    json!({
                        "image_urls": [front_uri, back_uri],
                        "texture": true,
                        "pbr": true,
                        "texture_quality": "standard",
                        "geometry_quality": "detailed",
                        "face_limit": 60_000,
                        "orientation": "align_image",
                    }),
                )
            }
            _ => (
                TRIPO_SINGLE_ENDPOINT,
                json!({
                    "image_url": front_uri,
                    "texture": true,
                    "pbr": true,
                    "texture_quality": "standard",
                    "geometry_quality": "detailed",
                    "face_limit": 60_000,
                }),
            ),
        };
        let result = self.run_queue_job(endpoint, body, deadline).await?;
        let glb_url = extract_mesh_url(&result).ok_or_else(|| {
            BattleModelError::new(
                BattleModelCause::InvalidOutput,
                "missing mesh url in fal output",
            )
        })?;
        let remaining = deadline.saturating_sub(started.elapsed());
        let glb_bytes = self.download_glb(glb_url, remaining).await?;
        Ok(MeshOutput {
            glb_bytes,
            provider: "fal".to_owned(),
            model: endpoint.to_owned(),
            supplier_micro_usd: DEFAULT_MODEL_3D_MESH_MICRO_USD,
        })
    }

    async fn run_rig(
        &self,
        request: &RigRequest,
        deadline: Duration,
    ) -> Result<RigOutput, BattleModelError> {
        let started = Instant::now();
        let body = json!({
            "model_url": data_uri("model/gltf-binary", &request.turned_glb_bytes),
            "skeleton_template": "mixamo",
            "height_meters": request.height_meters,
            "enable_animation": false,
        });
        let result = self
            .run_queue_job(MESHY_RIG_ENDPOINT, body, deadline)
            .await?;
        let glb_url = result
            .pointer("/rigged_character_glb/url")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BattleModelError::new(
                    BattleModelCause::InvalidOutput,
                    "missing rigged_character_glb.url in fal output",
                )
            })?;
        let remaining = deadline.saturating_sub(started.elapsed());
        let glb_bytes = self.download_glb(glb_url, remaining).await?;
        Ok(RigOutput {
            glb_bytes,
            provider: "fal".to_owned(),
            model: MESHY_RIG_ENDPOINT.to_owned(),
            supplier_micro_usd: DEFAULT_MODEL_3D_RIG_MICRO_USD,
        })
    }
}

impl BattleModelPort for FalBattleModelAdapter {
    fn name(&self) -> &'static str {
        "fal"
    }

    fn is_enabled(&self) -> bool {
        true
    }

    fn rig_enabled(&self) -> bool {
        self.config.rig_enabled
    }

    fn generate_mesh<'a>(
        &'a self,
        request: &'a MeshRequest,
        deadline: Duration,
    ) -> BattleModelFuture<'a, MeshOutput> {
        Box::pin(self.run_mesh(request, deadline))
    }

    fn rig_character<'a>(
        &'a self,
        request: &'a RigRequest,
        deadline: Duration,
    ) -> BattleModelFuture<'a, RigOutput> {
        Box::pin(self.run_rig(request, deadline))
    }
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", BASE64_STANDARD.encode(bytes))
}

fn extract_mesh_url(result: &Value) -> Option<&str> {
    // Always prefer explicit PBR GLB outputs first so future Tripo/fal responses that return
    // both a plain base mesh and a PBR-textured GLB never drop PBR maps.
    for pointer in [
        "/pbr_model/url",
        "/model_urls/pbr_model/url",
        "/model_urls/pbr_model",
        "/model_mesh/url",
        "/model_urls/model/url",
        "/model_urls/model",
        "/base_model/url",
    ] {
        if let Some(url) = result.pointer(pointer).and_then(Value::as_str) {
            return Some(url);
        }
    }
    None
}

fn effective_port(scheme: &str, port: Option<u16>) -> Option<u16> {
    if let Some(port) = port {
        return Some(port);
    }
    if scheme.eq_ignore_ascii_case("https") {
        Some(443)
    } else if scheme.eq_ignore_ascii_case("http") {
        Some(80)
    } else {
        None
    }
}

fn map_http_cause(cause: NativeHttpCause) -> BattleModelCause {
    match cause {
        NativeHttpCause::Deadline => BattleModelCause::Deadline,
        NativeHttpCause::Cancelled => BattleModelCause::Cancelled,
        NativeHttpCause::InvalidLimits
        | NativeHttpCause::InvalidConfiguration
        | NativeHttpCause::InvalidCredential => BattleModelCause::InvalidConfig,
        _ => BattleModelCause::Transport,
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn mesh_request() -> MeshRequest {
        MeshRequest {
            hero_id: 1,
            front_image_bytes: b"png".to_vec(),
            front_mime: "image/png".to_owned(),
            back_image_bytes: None,
            back_mime: None,
        }
    }

    async fn serve_fal_poll_sequence(
        statuses: Vec<Value>,
    ) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let seen_server = Arc::clone(&seen);
        let handle = tokio::spawn(async move {
            let total_steps = 1 + statuses.len();
            for step in 0..total_steps {
                let (mut socket, _) = listener.accept().await.unwrap();
                seen_server.fetch_add(1, Ordering::SeqCst);
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                let (header_end, content_length) = loop {
                    let n = socket.read(&mut chunk).await.unwrap();
                    assert!(n > 0, "unexpected EOF reading loopback HTTP request");
                    buffer.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buffer[..pos]);
                        let len = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        break (pos + 4, len);
                    }
                };
                while buffer.len() < header_end + content_length {
                    let n = socket.read(&mut chunk).await.unwrap();
                    assert!(n > 0, "unexpected EOF reading loopback HTTP body");
                    buffer.extend_from_slice(&chunk[..n]);
                }
                let body = if step == 0 {
                    json!({
                        "request_id": "req-poll",
                        "status_url": format!("http://{address}/status/req-poll"),
                        "response_url": format!("http://{address}/result/req-poll"),
                    })
                } else {
                    statuses[step - 1].clone()
                }
                .to_string()
                .into_bytes();
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
            }
        });
        (address, seen, handle)
    }

    #[test]
    fn validate_queue_url_enforces_origin_scheme_and_path_confinement() {
        let live =
            FalBattleModelAdapter::new(FalBattleModelConfig::live("test-fal-key", false).unwrap());
        assert!(
            live.validate_queue_url("https://queue.fal.run/fal-ai/tripo3d/requests/abc/status")
                .is_ok()
        );
        assert!(
            live.validate_queue_url("https://queue.fal.run:443/fal-ai/tripo3d/requests/abc")
                .is_ok()
        );

        for rejected in [
            "http://queue.fal.run/fal-ai/tripo3d/requests/abc/status",
            "https://queue.fal.run.evil.example/status/abc",
            "https://evil.example/status/abc",
            "https://queue.fal.run:8443/status/abc",
            "https://user:pass@queue.fal.run/status/abc",
            "https://queue.fal.run@evil.example/status/abc",
            "https://queue.fal.run/status/../other",
            "https://queue.fal.run/status/./abc",
            "https://queue.fal.run/status/%2e%2e/other",
            "https://queue.fal.run/status/abc#frag",
            "https://queue.fal.run/status\\abc",
            "https://queue.fal.run",
            "https://queue.fal.run/",
            "https://queue.fal.run//evil",
            "https://queue.fal.run?foo=1",
        ] {
            let Err(error) = live.validate_queue_url(rejected) else {
                panic!("must reject {rejected}");
            };
            assert_eq!(error.cause, BattleModelCause::InvalidOutput, "{rejected}");
        }

        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 43_210);
        let fixture = FalBattleModelAdapter::new(
            FalBattleModelConfig::loopback_fixture(addr, "test-fal-key", false).unwrap(),
        );
        assert!(
            fixture
                .validate_queue_url("http://127.0.0.1:43210/status/req-1")
                .is_ok()
        );
        assert!(
            fixture
                .validate_queue_url("http://127.0.0.1:43211/status/req-1")
                .is_err()
        );
        assert!(
            fixture
                .validate_queue_url("https://127.0.0.1:43210/status/req-1")
                .is_err()
        );
        assert!(
            fixture
                .validate_queue_url("http://127.0.0.1:43210/status/../req-1")
                .is_err()
        );
    }

    #[tokio::test]
    async fn poll_loop_fails_immediately_on_error_field_without_spinning() {
        let (address, seen, server) = serve_fal_poll_sequence(vec![json!({
            "status": "IN_PROGRESS",
            "error": "upstream worker crashed"
        })])
        .await;
        let config =
            FalBattleModelConfig::loopback_fixture(address, "test-fal-key", false).unwrap();
        let adapter = FalBattleModelAdapter::new(config);
        let error = adapter
            .generate_mesh(&mesh_request(), Duration::from_secs(5))
            .await
            .expect_err("non-null error field must fail immediately");
        server.await.unwrap();
        assert_eq!(error.cause, BattleModelCause::ProviderFailed);
        assert!(error.detail.contains("upstream worker crashed"));
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn poll_loop_rejects_unexpected_and_missing_status_and_polls_only_active_states() {
        for (statuses, expected_cause, expected_requests) in [
            (
                vec![json!({ "status": "MYSTERY_STATE" })],
                BattleModelCause::InvalidOutput,
                2usize,
            ),
            (vec![json!({})], BattleModelCause::InvalidOutput, 2usize),
            (
                vec![
                    json!({ "status": "IN_QUEUE", "error": null }),
                    json!({ "status": "IN_PROGRESS" }),
                    json!({ "status": "FAILED" }),
                ],
                BattleModelCause::ProviderFailed,
                4usize,
            ),
        ] {
            let (address, seen, server) = serve_fal_poll_sequence(statuses).await;
            let config =
                FalBattleModelConfig::loopback_fixture(address, "test-fal-key", false).unwrap();
            let adapter = FalBattleModelAdapter::new(config);
            let error = adapter
                .generate_mesh(&mesh_request(), Duration::from_secs(5))
                .await
                .expect_err("poll sequence must terminate with error");
            server.await.unwrap();
            assert_eq!(error.cause, expected_cause);
            assert_eq!(seen.load(Ordering::SeqCst), expected_requests);
        }
    }
}
