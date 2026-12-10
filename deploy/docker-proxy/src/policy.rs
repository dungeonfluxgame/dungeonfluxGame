//! The policy of the Docker API proxy (LAUNCH.md decision 18; planning/hosted-runtime-research.md section 7).
//!
//! The trusted runner may start, stop, kill, inspect, wait for and delete CAMPAIGN RUNTIME containers and nothing else.
//! This module decides, from the method, the target and the request body alone, whether one request may reach the Docker
//! daemon. It is pure (no I/O, no clock) so every rule is a unit test. Everything not listed is refused: unknown paths,
//! unknown JSON keys, unknown host settings. A container is addressed by NAME only, and only names that begin with
//! `df-rt-`, so the runner can never act on the control plane, the dispatcher, the proxy or any other container.

use serde_json::{Map, Value};
use std::sync::Arc;

/// What the policy needs to know about a path on the host (the one thing it cannot decide from the request alone).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

/// The result of `symlink_metadata` (never follows a symlink): kind, owner, mode and link count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Meta {
    pub kind: Kind,
    pub uid: u32,
    pub mode: u32,
    pub nlink: u64,
}

/// Looks at one path without following a symlink. The production implementation is `FsProbe`; tests use a map.
pub trait Probe: Send + Sync + std::fmt::Debug {
    fn symlink_metadata(&self, path: &str) -> Result<Meta, String>;
}

/// The real filesystem (unix only; elsewhere every lookup fails, so every bind is refused).
#[derive(Debug)]
pub struct FsProbe;

impl Probe for FsProbe {
    fn symlink_metadata(&self, path: &str) -> Result<Meta, String> {
        let metadata = std::fs::symlink_metadata(path).map_err(|error| error.kind().to_string())?;
        let file_type = metadata.file_type();
        let kind = if file_type.is_symlink() {
            Kind::Symlink
        } else if file_type.is_dir() {
            Kind::Dir
        } else if file_type.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Meta {
                kind,
                uid: metadata.uid(),
                mode: metadata.mode(),
                nlink: metadata.nlink(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = kind;
            Err("owner lookup needs a unix host".to_string())
        }
    }
}

/// Settings the policy needs. `allowed_images` is read from the root-owned allow-list on every request.
#[derive(Clone, Debug)]
pub struct Policy {
    /// Exact image references (`repository:tag@sha256:digest`) the runner may start, from `allowed-images`.
    pub allowed_images: Vec<String>,
    /// Slot `n` runs as uid `uid_base + n`.
    pub uid_base: u32,
    /// Highest slot number.
    pub max_slot: u32,
    /// The shared runtime group id.
    pub gid: u32,
    /// Slot `n`'s network is `network_prefix` + n and its subnet is `172.30.(subnet_base + n).0/24`.
    pub network_prefix: String,
    pub subnet_base: u32,
    /// Largest memory limit and process limit a runtime may be given.
    pub max_memory_bytes: u64,
    pub max_pids: i64,
    /// How bind sources are inspected (see `verify_bind_source`).
    pub probe: Arc<dyn Probe>,
}

impl Policy {
    /// The values of the staging and production run definitions.
    pub fn standard(allowed_images: Vec<String>, probe: Arc<dyn Probe>) -> Self {
        Policy {
            allowed_images,
            uid_base: 20_000,
            max_slot: 99,
            gid: 10_002,
            network_prefix: "df-slot-".to_string(),
            subnet_base: 10,
            max_memory_bytes: 2 * 1024 * 1024 * 1024,
            max_pids: 1024,
            probe,
        }
    }
}

/// Minimum and maximum Docker Engine API minor versions admitted under `/v1.<minor>/`.
pub const MIN_API_MINOR: u32 = 40;
pub const MAX_API_MINOR: u32 = 99;

const CANONICAL_RUNTIME_FILTER: &str =
    "%7B%22label%22%3A%5B%22com.dungeonflux.role%3Druntime%22%5D%7D";

/// Why a request was refused. The text is for the log and for the 403 body; it never contains
/// the request body.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal(pub String);

/// A policy-approved request rebuilt into its canonical forwarded target and JSON body.
#[derive(Debug, PartialEq, Eq)]
pub struct CanonicalRequest {
    pub target: String,
    pub body: Vec<u8>,
    pub is_wait: bool,
    pub is_stop: bool,
}

fn refuse<T>(reason: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(reason.into()))
}

/// Decide one request. `target` is the request target as received (path and optional query).
pub fn check(policy: &Policy, method: &str, target: &str, body: &[u8]) -> Result<(), Refusal> {
    canonical_request(policy, method, target, body).map(|_| ())
}

/// Validate one request and reconstruct a canonical forwarded target and JSON body so raw query
/// syntax, parameter ordering, or duplicate keys are never forwarded verbatim to Docker.
pub fn canonical_request(
    policy: &Policy,
    method: &str,
    target: &str,
    body: &[u8],
) -> Result<CanonicalRequest, Refusal> {
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target, ""),
    };
    if !path.is_ascii()
        || path.contains('%')
        || path.contains("..")
        || path.contains("//")
        || path.contains(';')
        || path.bytes().any(|b| !(0x21..=0x7e).contains(&b))
    {
        return refuse("the path contains an encoded, relative or non-ASCII part");
    }
    if !query.is_ascii()
        || query.contains(';')
        || query.bytes().any(|b| !(0x21..=0x7e).contains(&b))
    {
        return refuse("the query contains a disallowed, control, whitespace or non-ASCII part");
    }
    let (version_prefix, path) = split_version(path)?;
    let query = parse_query(query)?;

    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, segments.as_slice()) {
        ("GET", ["_ping"]) | ("HEAD", ["_ping"]) => {
            no_body(body)?;
            only_params(&query, &[])?;
            Ok(CanonicalRequest {
                target: format!("{version_prefix}/_ping"),
                body: Vec::new(),
                is_wait: false,
                is_stop: false,
            })
        }
        ("POST", ["containers", "create"]) => {
            only_params(&query, &["name"])?;
            let name = param(&query, "name")
                .ok_or_else(|| Refusal("a runtime container needs a name".into()))?;
            runtime_name(name)?;
            let canonical_body = create_body(policy, name, body)?;
            Ok(CanonicalRequest {
                target: format!("{version_prefix}/containers/create?name={name}"),
                body: canonical_body,
                is_wait: false,
                is_stop: false,
            })
        }
        ("GET", ["containers", "json"]) => {
            no_body(body)?;
            only_params(&query, &["all", "filters"])?;
            let mut params: Vec<String> = Vec::new();
            if let Some(all) = param(&query, "all") {
                bool_param_ok("all", all)?;
                params.push(format!("all={all}"));
            }
            // Listing is allowed only when it is filtered to runtime containers by label.
            let filters = param(&query, "filters")
                .ok_or_else(|| Refusal("listing needs a label filter".into()))?;
            if !filters_label_ok(filters) {
                return refuse("listing must filter by label com.dungeonflux.role=runtime");
            }
            params.push(format!("filters={CANONICAL_RUNTIME_FILTER}"));
            Ok(CanonicalRequest {
                target: build_target(&version_prefix, "/containers/json", &params),
                body: Vec::new(),
                is_wait: false,
                is_stop: false,
            })
        }
        ("POST", ["containers", name, "start"]) => {
            container_call(name, body, &query, &[])?;
            Ok(CanonicalRequest {
                target: format!("{version_prefix}/containers/{name}/start"),
                body: Vec::new(),
                is_wait: false,
                is_stop: false,
            })
        }
        ("POST", ["containers", name, "wait"]) => {
            container_call(name, body, &query, &["condition"])?;
            let mut params: Vec<String> = Vec::new();
            if let Some(condition) = param(&query, "condition") {
                wait_condition_ok(condition)?;
                params.push(format!("condition={condition}"));
            }
            Ok(CanonicalRequest {
                target: build_target(
                    &version_prefix,
                    &format!("/containers/{name}/wait"),
                    &params,
                ),
                body: Vec::new(),
                is_wait: true,
                is_stop: false,
            })
        }
        ("POST", ["containers", name, "stop"]) => {
            container_call(name, body, &query, &["t", "signal"])?;
            let mut params: Vec<String> = Vec::new();
            if let Some(t) = param(&query, "t") {
                let seconds = stop_timeout_ok(t)?;
                params.push(format!("t={seconds}"));
            }
            if let Some(signal) = param(&query, "signal") {
                signal_ok(signal)?;
                params.push(format!("signal={signal}"));
            }
            Ok(CanonicalRequest {
                target: build_target(
                    &version_prefix,
                    &format!("/containers/{name}/stop"),
                    &params,
                ),
                body: Vec::new(),
                is_wait: false,
                is_stop: true,
            })
        }
        ("POST", ["containers", name, "kill"]) => {
            container_call(name, body, &query, &["signal"])?;
            let mut params: Vec<String> = Vec::new();
            if let Some(signal) = param(&query, "signal") {
                signal_ok(signal)?;
                params.push(format!("signal={signal}"));
            }
            Ok(CanonicalRequest {
                target: build_target(
                    &version_prefix,
                    &format!("/containers/{name}/kill"),
                    &params,
                ),
                body: Vec::new(),
                is_wait: false,
                is_stop: false,
            })
        }
        ("GET", ["containers", name, "json"]) => {
            container_call(name, body, &query, &[])?;
            Ok(CanonicalRequest {
                target: format!("{version_prefix}/containers/{name}/json"),
                body: Vec::new(),
                is_wait: false,
                is_stop: false,
            })
        }
        ("GET", ["containers", name, "stats"]) => {
            container_call(name, body, &query, &["stream", "one-shot"])?;
            // Usage is polled; a streaming stats connection would hold the proxy open forever.
            let stream = match param(&query, "stream") {
                Some("false") => "false",
                Some("0") => "0",
                _ => return refuse("stats must be requested with stream=false"),
            };
            let mut params = vec![format!("stream={stream}")];
            if let Some(one_shot) = param(&query, "one-shot") {
                bool_param_ok("one-shot", one_shot)?;
                params.push(format!("one-shot={one_shot}"));
            }
            Ok(CanonicalRequest {
                target: build_target(
                    &version_prefix,
                    &format!("/containers/{name}/stats"),
                    &params,
                ),
                body: Vec::new(),
                is_wait: false,
                is_stop: false,
            })
        }
        ("DELETE", ["containers", name]) => {
            container_call(name, body, &query, &["force", "v"])?;
            let mut params: Vec<String> = Vec::new();
            if let Some(force) = param(&query, "force") {
                bool_param_ok("force", force)?;
                params.push(format!("force={force}"));
            }
            if let Some(v) = param(&query, "v") {
                bool_param_ok("v", v)?;
                params.push(format!("v={v}"));
            }
            Ok(CanonicalRequest {
                target: build_target(&version_prefix, &format!("/containers/{name}"), &params),
                body: Vec::new(),
                is_wait: false,
                is_stop: false,
            })
        }
        _ => refuse(format!("{method} {path} is not a call the runner may make")),
    }
}

fn build_target(version_prefix: &str, path: &str, params: &[String]) -> String {
    if params.is_empty() {
        format!("{version_prefix}{path}")
    } else {
        format!("{version_prefix}{path}?{}", params.join("&"))
    }
}

fn container_call(
    name: &str,
    body: &[u8],
    query: &[(String, String)],
    allowed: &[&str],
) -> Result<(), Refusal> {
    runtime_name(name)?;
    no_body(body)?;
    only_params(query, allowed)
}

fn runtime_name(name: &str) -> Result<(), Refusal> {
    let basic_ok = name.len() >= 8
        && name.len() <= 100
        && name.starts_with("df-rt-")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !basic_ok {
        return refuse(
            "a container name must be df-rt- followed by lowercase letters, digits and dashes",
        );
    }
    let Some((prefix, slot_digits)) = name.rsplit_once("-slot") else {
        return refuse("a container name must end with a single -slot<N> suffix");
    };
    let single_slot_ok = prefix.len() > "df-rt-".len()
        && !prefix.contains("-slot")
        && !slot_digits.is_empty()
        && slot_digits.bytes().all(|b| b.is_ascii_digit())
        && !slot_digits.starts_with('0')
        && slot_digits.parse::<u32>().is_ok();
    if single_slot_ok {
        Ok(())
    } else {
        refuse("a container name must end with a single -slot<N> suffix")
    }
}

fn name_carries_single_slot(name: &str, slot: u32) -> bool {
    let suffix = format!("-slot{slot}");
    let Some(prefix) = name.strip_suffix(&suffix) else {
        return false;
    };
    prefix.len() > "df-rt-".len() && prefix.starts_with("df-rt-") && !prefix.contains("-slot")
}

fn bool_param_ok(key: &str, value: &str) -> Result<(), Refusal> {
    match value {
        "0" | "1" | "true" | "false" => Ok(()),
        _ => refuse(format!("query parameter {key} must be 0, 1, true or false")),
    }
}

fn wait_condition_ok(condition: &str) -> Result<(), Refusal> {
    match condition {
        "not-running" | "next-exit" | "removed" => Ok(()),
        _ => refuse("wait condition must be not-running, next-exit or removed"),
    }
}

fn stop_timeout_ok(value: &str) -> Result<u32, Refusal> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return refuse("stop timeout must be a number of seconds up to 300");
    }
    match value.parse::<u32>() {
        Ok(seconds) if seconds <= 300 => Ok(seconds),
        _ => refuse("stop timeout must be a number of seconds up to 300"),
    }
}

fn signal_ok(signal: &str) -> Result<(), Refusal> {
    match signal {
        "SIGTERM" | "SIGKILL" | "SIGINT" | "SIGHUP" | "TERM" | "KILL" | "INT" | "HUP" | "15"
        | "9" | "2" | "1" => Ok(()),
        _ => refuse("signal not allowed"),
    }
}

fn split_version(path: &str) -> Result<(String, &str), Refusal> {
    if !path.starts_with("/v") {
        return Ok((String::new(), path));
    }
    // Only /v1.40..=/v1.99 prefixes are accepted; older API versions are rejected as downgrades.
    if let Some(rest) = path.strip_prefix("/v1.")
        && let Some((digits, tail)) = rest.split_once('/')
        && digits.len() == 2
        && digits.bytes().all(|b| b.is_ascii_digit())
        && let Ok(minor) = digits.parse::<u32>()
        && (MIN_API_MINOR..=MAX_API_MINOR).contains(&minor)
    {
        return Ok((format!("/v1.{minor}"), &path[path.len() - tail.len() - 1..]));
    }
    refuse("unsupported Docker API version prefix")
}

fn no_body(body: &[u8]) -> Result<(), Refusal> {
    if body.is_empty() {
        Ok(())
    } else {
        refuse("this call takes no request body")
    }
}

fn parse_query(query: &str) -> Result<Vec<(String, String)>, Refusal> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    if query.is_empty() {
        return Ok(pairs);
    }
    for part in query.split('&') {
        if part.is_empty() {
            return refuse("empty query parameter");
        }
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| Refusal("query parameter must have a value".into()))?;
        if pairs.iter().any(|(seen, _)| seen == key) {
            return refuse(format!("duplicate query parameter {key}"));
        }
        let decoded = percent_decode(value)?;
        pairs.push((key.to_string(), decoded));
    }
    Ok(pairs)
}

fn percent_decode(value: &str) -> Result<String, Refusal> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return refuse("bad percent escape in the query");
                }
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .map_err(|_| Refusal("bad percent escape".into()))?;
                let byte = u8::from_str_radix(hex, 16)
                    .map_err(|_| Refusal("bad percent escape".into()))?;
                out.push(byte);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| Refusal("the query is not UTF-8".into()))
}

fn param<'a>(query: &'a [(String, String)], key: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn only_params(query: &[(String, String)], allowed: &[&str]) -> Result<(), Refusal> {
    for (key, _) in query {
        if !allowed.contains(&key.as_str()) {
            return refuse(format!("query parameter {key} is not allowed here"));
        }
    }
    Ok(())
}

fn filters_label_ok(filters: &str) -> bool {
    match crate::strict::parse_str(filters) {
        Ok(Value::Object(map)) => {
            map.len() == 1
                && match map.get("label") {
                    Some(Value::Array(labels)) => {
                        labels.len() == 1 && labels[0] == "com.dungeonflux.role=runtime"
                    }
                    Some(Value::Object(labels)) => {
                        labels.len() == 1
                            && labels.get("com.dungeonflux.role=runtime")
                                == Some(&Value::Bool(true))
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// containers/create

const TOP_LEVEL_KEYS: &[&str] = &[
    "Image",
    "Env",
    "Cmd",
    "User",
    "Labels",
    "HostConfig",
    "NetworkingConfig",
    "StopTimeout",
    "AttachStdout",
    "AttachStderr",
    "Tty",
];

/// The only SecurityOpt strings a runtime create may carry, compared with ==.
const ALLOWED_SECURITY_OPT: &[&str] = &["no-new-privileges", "no-new-privileges:true"];

const HOST_CONFIG_KEYS: &[&str] = &[
    "Binds",
    "Tmpfs",
    "NetworkMode",
    "Privileged",
    "CapAdd",
    "CapDrop",
    "Devices",
    "PidMode",
    "IpcMode",
    "UTSMode",
    "UsernsMode",
    "CgroupnsMode",
    "ReadonlyRootfs",
    "SecurityOpt",
    "Memory",
    "MemorySwap",
    "NanoCpus",
    "PidsLimit",
    "AutoRemove",
    "Init",
    "RestartPolicy",
    "PublishAllPorts",
    "ShmSize",
    "OomKillDisable",
    "Runtime",
];

fn create_body(policy: &Policy, name: &str, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    // Strict parse: a repeated key anywhere, trailing data or invalid JSON is a refusal.
    let value: Value = crate::strict::parse(body)
        .map_err(|why| Refusal(format!("the create body is not strict JSON: {why}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| Refusal("the create body is not a JSON object".into()))?;

    for key in object.keys() {
        if !TOP_LEVEL_KEYS.contains(&key.as_str()) {
            return refuse(format!("create body key {key} is not allowed"));
        }
    }

    // The image must be one of the digests the deploy tool verified.
    let image = object
        .get("Image")
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal("create needs an Image".into()))?;
    if !image.contains("@sha256:") || !policy.allowed_images.iter().any(|allowed| allowed == image)
    {
        return refuse("the image is not in the allow-list of verified digests");
    }

    // The user fixes the slot; everything else must agree with it.
    let user = object
        .get("User")
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal("create needs a numeric User".into()))?;
    let (uid, gid) = parse_user(user)?;
    if gid != policy.gid {
        return refuse("the group id is not the runtime group");
    }
    if uid <= policy.uid_base || uid > policy.uid_base + policy.max_slot {
        return refuse("the user id is outside the runtime slot range");
    }
    let slot = uid - policy.uid_base;

    // Require a single trailing -slot<N> matching the user's slot and no earlier -slot token.
    if !name_carries_single_slot(name, slot) {
        return refuse("the container name must carry a single trailing slot (-slot<N>)");
    }

    match object.get("Labels") {
        Some(Value::Object(labels)) => labels_ok(labels)?,
        _ => return refuse("create needs the label com.dungeonflux.role=runtime"),
    }
    if let Some(cmd) = object.get("Cmd") {
        let expected = [
            "campaign-runtime",
            "--descriptor",
            "/etc/dungeonflux/runtime.toml",
        ];
        let ok = cmd.as_array().is_some_and(|a| {
            a.len() == expected.len() && a.iter().zip(expected).all(|(x, e)| x == e)
        });
        if !ok {
            return refuse("Cmd must be absent or exactly the runtime command line");
        }
    }
    // The runtime starts with an EMPTY environment: configuration comes from the descriptor file.
    if !empty_or_absent(object, "Env") {
        return refuse("Env must be empty");
    }
    for key in ["AttachStdout", "AttachStderr", "Tty"] {
        if object.get(key).is_some_and(|v| v != &Value::Bool(false)) {
            return refuse(format!("{key} must be false or absent"));
        }
    }
    if let Some(timeout) = object.get("StopTimeout") {
        match timeout.as_u64() {
            Some(t) if t <= 300 => {}
            _ => return refuse("StopTimeout must be at most 300"),
        }
    }

    let host = object
        .get("HostConfig")
        .and_then(Value::as_object)
        .ok_or_else(|| Refusal("create needs a HostConfig".into()))?;
    host_config(policy, slot, uid, host)?;
    networking_config(policy, slot, object.get("NetworkingConfig"))?;
    Ok(crate::strict::canonical(&value))
}

fn parse_user(user: &str) -> Result<(u32, u32), Refusal> {
    let (uid, gid) = user
        .split_once(':')
        .ok_or_else(|| Refusal("User must be uid:gid".into()))?;
    let uid = uid
        .parse::<u32>()
        .map_err(|_| Refusal("User must be numeric".into()))?;
    let gid = gid
        .parse::<u32>()
        .map_err(|_| Refusal("User must be numeric".into()))?;
    Ok((uid, gid))
}

fn labels_ok(labels: &Map<String, Value>) -> Result<(), Refusal> {
    if labels.get("com.dungeonflux.role") != Some(&Value::String("runtime".into())) {
        return refuse("create needs the label com.dungeonflux.role=runtime");
    }
    for (key, value) in labels {
        if !key.starts_with("com.dungeonflux.") || !value.is_string() {
            return refuse("labels must be com.dungeonflux.* strings");
        }
    }
    Ok(())
}

fn empty_or_absent(host: &Map<String, Value>, key: &str) -> bool {
    match host.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        Some(_) => false,
    }
}

fn private_namespace(host: &Map<String, Value>, key: &str) -> bool {
    match host.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty() || s == "private",
        Some(_) => false,
    }
}

fn host_config(
    policy: &Policy,
    slot: u32,
    uid: u32,
    host: &Map<String, Value>,
) -> Result<(), Refusal> {
    for key in host.keys() {
        if !HOST_CONFIG_KEYS.contains(&key.as_str()) {
            return refuse(format!("HostConfig key {key} is not allowed"));
        }
    }
    if host
        .get("Privileged")
        .is_some_and(|v| v != &Value::Bool(false))
    {
        return refuse("Privileged containers are not allowed");
    }
    if !empty_or_absent(host, "CapAdd") {
        return refuse("CapAdd must be empty");
    }
    match host.get("CapDrop").and_then(Value::as_array) {
        Some(drop) if drop.len() == 1 && drop[0] == "ALL" => {}
        _ => return refuse("CapDrop must be exactly [\"ALL\"]"),
    }
    if !empty_or_absent(host, "Devices") {
        return refuse("devices are not allowed");
    }
    for key in ["PidMode", "IpcMode", "UTSMode", "UsernsMode"] {
        if !private_namespace(host, key) {
            return refuse(format!("{key} must be private"));
        }
    }
    if host.get("CgroupnsMode").and_then(Value::as_str) != Some("private") {
        return refuse("CgroupnsMode must be explicitly set to private");
    }
    if host.get("ReadonlyRootfs") != Some(&Value::Bool(true)) {
        return refuse("ReadonlyRootfs must be true");
    }
    let wanted_network = format!("{}{}", policy.network_prefix, slot);
    if host.get("NetworkMode").and_then(Value::as_str) != Some(wanted_network.as_str()) {
        return refuse("NetworkMode must be the runtime network of this slot");
    }
    // SecurityOpt is an exact ALLOWLIST: no-new-privileges is required and nothing else is
    // accepted (no seccomp, apparmor, label or systempaths option, in any spelling).
    match host.get("SecurityOpt").and_then(Value::as_array) {
        Some(options)
            if !options.is_empty()
                && options.iter().all(|o| {
                    o.as_str()
                        .is_some_and(|o| ALLOWED_SECURITY_OPT.contains(&o))
                }) => {}
        _ => {
            return refuse(
                "SecurityOpt must be exactly no-new-privileges (no other option is allowed)",
            );
        }
    }
    let memory = match host.get("Memory").and_then(Value::as_u64) {
        Some(m) if m > 0 && m <= policy.max_memory_bytes => m,
        _ => return refuse("Memory must be set and within the configured maximum"),
    };
    if host.get("MemorySwap").and_then(Value::as_u64) != Some(memory) {
        return refuse("MemorySwap must be explicitly set equal to Memory");
    }
    match host.get("NanoCpus").and_then(Value::as_u64) {
        Some(n) if n > 0 && n <= 8_000_000_000 => {}
        _ => return refuse("NanoCpus must be set (at most 8 CPUs)"),
    }
    match host.get("PidsLimit").and_then(Value::as_i64) {
        Some(p) if p > 0 && p <= policy.max_pids => {}
        _ => return refuse("PidsLimit must be set within the configured maximum"),
    }
    if host
        .get("PublishAllPorts")
        .is_some_and(|v| v != &Value::Bool(false))
    {
        return refuse("ports cannot be published");
    }
    if host
        .get("OomKillDisable")
        .is_some_and(|v| v != &Value::Bool(false))
    {
        return refuse("OomKillDisable is not allowed");
    }
    if let Some(runtime) = host.get("Runtime")
        && runtime != "runc"
        && runtime != ""
    {
        return refuse("only the default runtime is allowed");
    }
    if let Some(policy_object) = host.get("RestartPolicy") {
        let object = policy_object
            .as_object()
            .ok_or_else(|| Refusal("RestartPolicy must be an object".into()))?;
        if object
            .keys()
            .any(|k| k != "Name" && k != "MaximumRetryCount")
            || object
                .get("MaximumRetryCount")
                .is_some_and(|v| v.as_u64() != Some(0))
        {
            return refuse("RestartPolicy may only carry Name and a zero MaximumRetryCount");
        }
        if !matches!(
            object.get("Name").and_then(Value::as_str),
            None | Some("") | Some("no")
        ) {
            return refuse("containers are not restarted by Docker: the runner supervises them");
        }
    }
    for key in ["Init", "AutoRemove"] {
        if host.get(key).is_some_and(|v| !v.is_boolean()) {
            return refuse(format!("{key} must be a boolean"));
        }
    }
    if let Some(shm) = host.get("ShmSize") {
        match shm.as_u64() {
            Some(s) if s <= 64 * 1024 * 1024 => {}
            _ => return refuse("ShmSize is limited to 64 MiB"),
        }
    }

    // Mounts: the descriptor and the secrets directory of THIS slot, and nothing else. There is NO persistent spool bind: a spool that
    // outlives the container would hand the next tenant of the slot (the same uid) the previous tenant's spooled data, and a bind under
    // /run has no quota. The spool is a per-container Tmpfs with a size, below. The string must match exactly,
    // AND the host path behind it must be what it claims (`verify_bind_source`): a string comparison alone would let a symlink
    // planted at one of these paths mount any host directory.
    let root = format!("/run/dungeonflux/runtime/slot{slot}");
    let allowed_binds: [(String, String, Kind); 2] = [
        (
            format!("{root}/descriptor.toml:/etc/dungeonflux/runtime.toml:ro"),
            format!("{root}/descriptor.toml"),
            Kind::File,
        ),
        (
            format!("{root}/secrets:/run/secrets:ro"),
            format!("{root}/secrets"),
            Kind::Dir,
        ),
    ];
    if let Some(binds) = host.get("Binds") {
        let binds = binds
            .as_array()
            .ok_or_else(|| Refusal("Binds must be a list".into()))?;
        // The same bind twice (the same source or the same target) is refused: every allowed bind has its own source and its own target, so a
        // repeat is never legitimate, and Docker would resolve a repeated target in a way the policy did not look at.
        let mut seen: Vec<&str> = Vec::new();
        for bind in binds {
            let bind = bind
                .as_str()
                .ok_or_else(|| Refusal("a bind must be a string".into()))?;
            let mut parts = bind.split(':');
            let (source, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            if seen.iter().any(|earlier| {
                let mut p = earlier.split(':');
                p.next().unwrap_or("") == source || p.next().unwrap_or("") == target
            }) {
                return refuse("a bind source or target is listed twice");
            }
            seen.push(bind);
            let Some((_, source, kind)) =
                allowed_binds.iter().find(|(allowed, _, _)| allowed == bind)
            else {
                return refuse(
                    "a bind mount is not the descriptor or secrets directory of this slot",
                );
            };
            verify_bind_source(policy, source, *kind, uid)?;
        }
    }
    if let Some(tmpfs) = host.get("Tmpfs") {
        let tmpfs = tmpfs
            .as_object()
            .ok_or_else(|| Refusal("Tmpfs must be an object".into()))?;
        for (path, options) in tmpfs {
            if path != "/tmp" && path != "/var/lib/dungeonflux/spool" {
                return refuse("a tmpfs mount is not /tmp or the spool directory");
            }
            tmpfs_options_ok(path, options.as_str().unwrap_or("\u{0}"), uid, policy.gid)?;
        }
    }
    Ok(())
}

/// Walks every component of a bind source with `symlink_metadata` and refuses a symlink anywhere
/// on the path. Every directory above the leaf must be a non-group/world-writable directory owned
/// by root; the leaf must be the expected type, owned by the slot's uid, and (when a file) not
/// hard-linked (`nlink == 1`).
fn verify_bind_source(
    policy: &Policy,
    source: &str,
    expected: Kind,
    owner: u32,
) -> Result<(), Refusal> {
    let components: Vec<&str> = source.split('/').filter(|c| !c.is_empty()).collect();
    if !source.starts_with('/')
        || components.iter().any(|c| *c == "." || *c == "..")
        || components.is_empty()
    {
        return refuse("a bind source must be an absolute path without . or .. components");
    }
    let mut path = String::new();
    for (index, component) in components.iter().enumerate() {
        path.push('/');
        path.push_str(component);
        let meta = policy
            .probe
            .symlink_metadata(&path)
            .map_err(|error| Refusal(format!("cannot inspect the bind source {path}: {error}")))?;
        if meta.kind == Kind::Symlink {
            return refuse(format!("the bind source {path} is a symlink"));
        }
        if index + 1 == components.len() {
            if meta.kind != expected {
                return refuse(format!(
                    "the bind source {path} is not a {}",
                    if expected == Kind::File {
                        "regular file"
                    } else {
                        "directory"
                    }
                ));
            }
            if meta.uid != owner {
                return refuse(format!(
                    "the bind source {path} is not owned by the slot's uid"
                ));
            }
            if expected == Kind::File && meta.nlink != 1 {
                return refuse(format!(
                    "the bind source {path} must not be hard-linked (nlink != 1)"
                ));
            }
        } else {
            if meta.kind != Kind::Dir || meta.uid != 0 {
                return refuse(format!("{path} must be a directory owned by root"));
            }
            if (meta.mode & 0o022) != 0 {
                return refuse(format!("{path} must not be group- or world-writable"));
            }
        }
    }
    Ok(())
}

/// The largest tmpfs a runtime may have (it is memory-accounted against the container).
const MAX_TMPFS_BYTES: u64 = 1024 * 1024 * 1024;

/// `size=` as Docker reads it: digits with an optional lowercase k, m or g suffix (bare digits
/// are bytes).
fn parse_tmpfs_size(value: &str) -> Option<u64> {
    let (digits, factor) = match value.as_bytes().last()? {
        b'k' => (&value[..value.len() - 1], 1024u64),
        b'm' => (&value[..value.len() - 1], 1024 * 1024),
        b'g' => (&value[..value.len() - 1], 1024 * 1024 * 1024),
        _ => (value, 1),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || digits.len() > 12 {
        return None;
    }
    digits.parse::<u64>().ok()?.checked_mul(factor)
}

fn tmpfs_mode_ok(mount_path: &str, value: &str) -> bool {
    if value.is_empty() || value.len() > 4 || !value.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return false;
    }
    let Ok(mode) = u32::from_str_radix(value, 8) else {
        return false;
    };
    mode <= 0o0777 || (mount_path == "/tmp" && mode == 0o1777)
}

fn tmpfs_options_ok(mount_path: &str, options: &str, uid: u32, gid: u32) -> Result<(), Refusal> {
    let mut sized = false;
    let mut noexec = false;
    let mut nosuid = false;
    let mut nodev = false;
    for option in options.split(',') {
        match option.split_once('=') {
            Some(("size", value))
                if parse_tmpfs_size(value)
                    .is_some_and(|bytes| bytes > 0 && bytes <= MAX_TMPFS_BYTES) =>
            {
                sized = true;
            }
            Some(("uid", value)) if value == uid.to_string() => {}
            Some(("gid", value)) if value == gid.to_string() => {}
            Some(("mode", value)) if tmpfs_mode_ok(mount_path, value) => {}
            None => match option {
                "rw" => {}
                "noexec" => noexec = true,
                "nosuid" => nosuid = true,
                "nodev" => nodev = true,
                _ => {
                    return refuse(
                        "a tmpfs option is not one of rw, size, uid, gid, mode, noexec, \
                         nosuid, nodev with this slot's ids",
                    );
                }
            },
            _ => {
                return refuse(
                    "a tmpfs option is not one of rw, size, uid, gid, mode, noexec, \
                     nosuid, nodev with this slot's ids",
                );
            }
        }
    }
    // Every tmpfs carries a size: an unsized one would default to half the host's memory.
    if !sized {
        return refuse("a tmpfs mount must carry a size of at most 1 GiB");
    }
    if !(noexec && nosuid && nodev) {
        return refuse("a tmpfs mount must set noexec, nosuid, and nodev");
    }
    Ok(())
}

fn networking_config(policy: &Policy, slot: u32, config: Option<&Value>) -> Result<(), Refusal> {
    let Some(config) = config else { return Ok(()) };
    let object = config
        .as_object()
        .ok_or_else(|| Refusal("NetworkingConfig must be an object".into()))?;
    for key in object.keys() {
        if key != "EndpointsConfig" {
            return refuse("NetworkingConfig may only carry EndpointsConfig");
        }
    }
    let Some(endpoints) = object.get("EndpointsConfig") else {
        return Ok(());
    };
    let endpoints = endpoints
        .as_object()
        .ok_or_else(|| Refusal("EndpointsConfig must be an object".into()))?;
    let network = format!("{}{}", policy.network_prefix, slot);
    for (name, endpoint) in endpoints {
        if name != &network {
            return refuse("an endpoint is not on this slot's network");
        }
        let endpoint = endpoint
            .as_object()
            .ok_or_else(|| Refusal("an endpoint must be an object".into()))?;
        for (key, value) in endpoint {
            match key.as_str() {
                "IPAMConfig" => {
                    let ipam = value
                        .as_object()
                        .ok_or_else(|| Refusal("IPAMConfig must be an object".into()))?;
                    for (k, v) in ipam {
                        let expected = format!("172.30.{}.10", policy.subnet_base + slot);
                        if k != "IPv4Address" || v.as_str() != Some(expected.as_str()) {
                            return refuse("the runtime address must be 172.30.<10 + slot>.10");
                        }
                    }
                }
                _ => return refuse("an endpoint may only carry IPAMConfig"),
            }
        }
    }
    Ok(())
}

/// The same decision as `check`, returning the canonical JSON body to forward (empty when the
/// request takes no body).
pub fn canonical_body(
    policy: &Policy,
    method: &str,
    target: &str,
    body: &[u8],
) -> Result<Vec<u8>, Refusal> {
    canonical_request(policy, method, target, body).map(|req| req.body)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[derive(Debug)]
    struct NoopProbe;

    impl Probe for NoopProbe {
        fn symlink_metadata(&self, _path: &str) -> Result<Meta, String> {
            Err("unused".to_string())
        }
    }

    #[test]
    fn tmpfs_options_require_noexec_nosuid_nodev_size_and_safe_mode() {
        assert_eq!(
            tmpfs_options_ok("/tmp", "rw,noexec,nosuid,nodev,size=64m", 20_001, 10_002),
            Ok(())
        );
        assert_eq!(
            tmpfs_options_ok(
                "/tmp",
                "rw,noexec,nosuid,nodev,size=64m,mode=1777",
                20_001,
                10_002,
            ),
            Ok(())
        );
        assert_eq!(
            tmpfs_options_ok(
                "/var/lib/dungeonflux/spool",
                "rw,noexec,nosuid,nodev,size=256m,uid=20001,gid=10002,mode=0700",
                20_001,
                10_002,
            ),
            Ok(())
        );
        for (path, bad) in [
            ("/tmp", "rw,nosuid,nodev,size=64m"),
            ("/tmp", "rw,noexec,nodev,size=64m"),
            ("/tmp", "rw,noexec,nosuid,size=64m"),
            ("/tmp", "rw,noexec,nosuid,nodev"),
            ("/tmp", "size=64m"),
            ("/tmp", "rw,noexec=,nosuid,nodev,size=64m"),
            ("/tmp", "rw,noexec,nosuid,nodev,size=64m,mode=4755"),
            ("/tmp", "rw,noexec,nosuid,nodev,size=64m,mode=2755"),
            ("/tmp", "rw,noexec,nosuid,nodev,size=64m,mode=6777"),
            ("/tmp", "rw,noexec,nosuid,nodev,size=64m,mode=1700"),
            (
                "/var/lib/dungeonflux/spool",
                "rw,noexec,nosuid,nodev,size=64m,mode=1777",
            ),
            (
                "/var/lib/dungeonflux/spool",
                "rw,noexec,nosuid,nodev,size=64m,mode=4700",
            ),
            (
                "/var/lib/dungeonflux/spool",
                "rw,noexec,nosuid,nodev,size=64m,mode=2700",
            ),
        ] {
            assert!(
                tmpfs_options_ok(path, bad, 20_001, 10_002).is_err(),
                "{path} {bad} must be rejected"
            );
        }
    }

    #[test]
    fn duplicate_query_parameters_are_rejected() {
        assert!(parse_query("force=1&v=1").is_ok());
        for duplicated in [
            "force=0&force=1",
            "v=0&v=1",
            "stream=false&stream=true",
            "t=10&t=999",
            "name=df-rt-abc-slot1&name=control-plane",
        ] {
            let err = parse_query(duplicated).unwrap_err();
            assert!(
                err.0.contains("duplicate"),
                "{duplicated} failed with unexpected reason: {}",
                err.0
            );
        }

        let policy = Policy::standard(Vec::new(), Arc::new(NoopProbe));
        assert_eq!(
            check(
                &policy,
                "DELETE",
                "/containers/df-rt-abc-slot1?force=1&v=1",
                b""
            ),
            Ok(())
        );
        for (method, target) in [
            ("DELETE", "/containers/df-rt-abc-slot1?force=0&force=1"),
            ("DELETE", "/containers/df-rt-abc-slot1?v=0&v=1"),
            (
                "GET",
                "/containers/df-rt-abc-slot1/stats?stream=false&stream=true",
            ),
            ("POST", "/containers/df-rt-abc-slot1/stop?t=10&t=999"),
            (
                "POST",
                "/containers/create?name=df-rt-abc-slot1&name=control-plane",
            ),
        ] {
            let err = check(&policy, method, target, b"").unwrap_err();
            assert!(
                err.0.contains("duplicate"),
                "{method} {target} failed with unexpected reason: {}",
                err.0
            );
        }
    }

    #[test]
    fn query_discrepancies_values_and_version_floor_are_enforced() {
        let policy = Policy::standard(Vec::new(), Arc::new(NoopProbe));
        let bad_all_list = concat!(
            "/containers/json?all=yes&filters=",
            "%7B%22label%22%3A%5B%22com.dungeonflux.role%3Druntime%22%5D%7D"
        );

        // Semicolons, whitespace, control chars, non-ASCII, and invalid values are rejected.
        for (method, target) in [
            ("DELETE", "/containers/df-rt-abc-slot1?force=1;v=1"),
            ("DELETE", "/containers/df-rt-abc-slot1?force=yes"),
            ("DELETE", "/containers/df-rt-abc-slot1?v=2"),
            ("DELETE", "/containers/df-rt-abc-slot1?force"),
            ("DELETE", "/containers/df-rt-abc-slot1?force=1&"),
            ("POST", "/containers/df-rt-abc-slot1/wait?condition=always"),
            (
                "POST",
                "/containers/df-rt-abc-slot1/wait?condition=not-running;extra=1",
            ),
            ("POST", "/containers/df-rt-abc-slot1/stop?t=+10"),
            ("POST", "/containers/df-rt-abc-slot1/stop?t=301"),
            (
                "GET",
                "/containers/df-rt-abc-slot1/stats?stream=false&one-shot=yes",
            ),
            ("GET", bad_all_list),
            // API version downgrade and malformed prefixes are rejected.
            ("GET", "/v1.0/_ping"),
            ("GET", "/v1.24/_ping"),
            ("GET", "/v1.39/_ping"),
            ("GET", "/v0.9/_ping"),
            ("GET", "/v2.0/_ping"),
            ("GET", "/v1.100/_ping"),
            ("GET", "/v1.045/_ping"),
            // Multi-slot container names are rejected.
            ("POST", "/containers/df-rt-x-slot1-slot2/start"),
            ("POST", "/containers/df-rt-x-slot1-slot1/start"),
            ("POST", "/containers/df-rt-x-slot01/start"),
        ] {
            assert!(
                canonical_request(&policy, method, target, b"").is_err(),
                "{method} {target} must be rejected"
            );
        }

        // Valid API version floor and canonical target reconstruction.
        let req = canonical_request(
            &policy,
            "DELETE",
            "/v1.40/containers/df-rt-abc-slot1?v=%31&force=true",
            b"",
        )
        .expect("v1.40 delete allowed");
        assert_eq!(
            req.target,
            "/v1.40/containers/df-rt-abc-slot1?force=true&v=1"
        );
        assert!(!req.is_wait && !req.is_stop);

        let wait_req = canonical_request(
            &policy,
            "POST",
            "/v1.99/containers/df-rt-abc-slot1/wait?condition=next-exit",
            b"",
        )
        .expect("v1.99 wait allowed");
        assert_eq!(
            wait_req.target,
            "/v1.99/containers/df-rt-abc-slot1/wait?condition=next-exit"
        );
        assert!(wait_req.is_wait && !wait_req.is_stop);

        let stop_req = canonical_request(
            &policy,
            "POST",
            "/containers/df-rt-abc-slot1/stop?signal=SIGTERM&t=015",
            b"",
        )
        .expect("stop allowed");
        assert_eq!(
            stop_req.target,
            "/containers/df-rt-abc-slot1/stop?t=15&signal=SIGTERM"
        );
        assert!(stop_req.is_stop && !stop_req.is_wait);

        let list_target = concat!(
            "/containers/json?filters=",
            "%7B%22label%22%3A%7B%22com.dungeonflux.role%3Druntime%22%3Atrue%7D%7D&all=1"
        );
        let list_req = canonical_request(&policy, "GET", list_target, b"").expect("list allowed");
        assert_eq!(
            list_req.target,
            format!("/containers/json?all=1&filters={CANONICAL_RUNTIME_FILTER}")
        );
    }
}
