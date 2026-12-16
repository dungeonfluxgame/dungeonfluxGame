use std::time::Duration;

use serde_json::Value;

use crate::ProviderRequestId;

use super::models::KLING_O1_IMAGE_TO_VIDEO;
use super::payload::{
    queue_path, queue_url_confined, same_frame_shape, sound_body, wan_video_body,
};
use super::types::{FalSoundProfile, FalVideoProfile};

#[test]
fn a_smaller_frame_of_the_requested_shape_is_accepted_and_another_shape_is_not() {
    assert!(same_frame_shape((1920, 1080), (1920, 1080)));
    assert!(
        same_frame_shape((1280, 720), (1920, 1080)),
        "720p for a 1080p request"
    );
    assert!(
        same_frame_shape((1920, 1088), (1920, 1080)),
        "a codec's padded height"
    );
    assert!(
        !same_frame_shape((640, 480), (1920, 1080)),
        "4:3 is another shape"
    );
    assert!(
        !same_frame_shape((320, 180), (1920, 1080)),
        "too small to show"
    );
    assert!(
        !same_frame_shape((1080, 1920), (1920, 1080)),
        "portrait is another shape"
    );
    assert!(!same_frame_shape((1280, 720), (0, 0)));
}

#[test]
fn queue_url_confined_enforces_length_encoding_dots_origin_and_model_prefix() {
    let id = ProviderRequestId::new("req_123").unwrap();
    let model = KLING_O1_IMAGE_TO_VIDEO;
    let loopback: std::net::SocketAddr = "127.0.0.1:18080".parse().unwrap();

    // Exact model and owner/app base prefix are accepted on queue.fal.run.
    assert!(queue_url_confined(
        "https://queue.fal.run/fal-ai/kling-video/o1/image-to-video/requests/req_123/status",
        &id,
        Some("status"),
        model,
        None,
    ));
    assert!(queue_url_confined(
        "https://queue.fal.run/fal-ai/kling-video/requests/req_123",
        &id,
        None,
        model,
        None,
    ));
    assert!(queue_url_confined(
        "https://queue.fal.run/fal-ai/kling-video/requests/req_123/response",
        &id,
        None,
        model,
        None,
    ));
    // Configured loopback base is accepted in tests, and queue_path strips it.
    let local_url = "http://127.0.0.1:18080/fal-ai/kling-video/requests/req_123/status";
    assert!(queue_url_confined(
        local_url,
        &id,
        Some("status"),
        model,
        Some(loopback),
    ));
    assert_eq!(
        queue_path(local_url, Some(loopback)).unwrap(),
        "/fal-ai/kling-video/requests/req_123/status"
    );
    // Loopback URL is refused when no fixture is configured.
    assert!(!queue_url_confined(
        local_url,
        &id,
        Some("status"),
        model,
        None,
    ));

    let overlong = format!(
        "https://queue.fal.run/fal-ai/kling-video/{}/requests/req_123/status",
        "a".repeat(2_048)
    );
    for rejected in [
        overlong.as_str(),
        // Wrong model / arbitrary app prefix on queue.fal.run.
        "https://queue.fal.run/other-owner/other-app/requests/req_123/status",
        // Percent encoding, backslash, control char, dot segments, userinfo, query/fragment.
        "https://queue.fal.run/fal-ai/kling-video/%2e%2e/requests/req_123/status",
        "https://queue.fal.run/fal-ai/kling-video/./requests/req_123/status",
        "https://queue.fal.run/fal-ai/kling-video/../requests/req_123/status",
        "https://queue.fal.run/fal-ai\\kling-video/requests/req_123/status",
        "https://queue.fal.run/fal-ai/kling-video/requests/req_123/status\x07",
        "https://queue.fal.run@evil.example/fal-ai/kling-video/requests/req_123/status",
        "https://queue.fal.run/fal-ai/kling-video/requests/req_123/status?x=1",
        "https://queue.fal.run/fal-ai/kling-video/requests/req_123/status#frag",
        "http://queue.fal.run/fal-ai/kling-video/requests/req_123/status",
    ] {
        assert!(
            !queue_url_confined(rejected, &id, Some("status"), model, Some(loopback)),
            "expected rejected queue URL: {rejected:?}"
        );
    }
}

#[test]
fn fal_payloads_unconditionally_enable_safety_checker() {
    let video = FalVideoProfile {
        model: "fal-ai/wan-25-preview/image-to-video".to_owned(),
        duration_seconds: 5,
        resolution: "480p".to_owned(),
        width: 640,
        height: 480,
        accepted_duration_min: Duration::from_secs(5),
        accepted_duration_max: Duration::from_secs(5),
        seed: 1,
        safety: false,
        prompt_expansion: false,
    };
    let video_payload = wan_video_body("Lanterns sway", &video, "https://fal.media/a.png");
    assert_eq!(video_payload["enable_safety_checker"], Value::Bool(true));

    let sound = FalSoundProfile {
        model: "fal-ai/stable-audio-25/text-to-audio".to_owned(),
        duration_seconds: 2,
        steps: 20,
        seed: 1,
        safety: false,
        sample_rate: 8000,
        channels: 1,
        bits_per_sample: 16,
        accepted_duration_min: Duration::from_secs(1),
        accepted_duration_max: Duration::from_secs(5),
    };
    let sound_payload = sound_body("Rain on stone", &sound);
    assert_eq!(sound_payload["enable_safety_checker"], Value::Bool(true));
}
