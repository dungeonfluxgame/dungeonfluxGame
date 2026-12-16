//! Production `fal.ai` [`BattleModelPort`] adapter over hardened `df-providers` HTTP transport.

use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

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
            match polled.get("status").and_then(Value::as_str) {
                Some("COMPLETED") => break,
                Some("FAILED" | "CANCELLED") => {
                    return Err(BattleModelError::new(
                        BattleModelCause::ProviderFailed,
                        "fal queue reported failed status",
                    ));
                }
                _ => continue,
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
        let prefix = format!("{}/", self.config.queue_origin);
        if !url.starts_with(&prefix) {
            return Err(BattleModelError::new(
                BattleModelCause::InvalidOutput,
                "fal queue url left allowed origin",
            ));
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
