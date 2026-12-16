//! ElevenLabs wire-format encoding, request validation, and strict JSON response parsing.

use std::{io::Write, time::Duration};

use serde_json::{Map, Value};

use df_provider_api::RequestIdentity;
use df_types::LocaleTag;

use crate::http_contract::lowercase_hex;
use crate::native_http::BoundedRequestBody;
use crate::text_schema::parse_unique_json;
use crate::{NativeHttpCause, ProviderRequestId, TextSchemaLimits};

use super::config::{
    ELEVEN_STT_LANGUAGE, ELEVEN_STT_MODEL, MAXIMUM_STT_KEYTERM_CHARACTERS, MAXIMUM_STT_KEYTERMS,
    MAXIMUM_SUPPLIER_ID_BYTES, MAXIMUM_TRANSCRIPT_BYTES, MAXIMUM_TRANSCRIPT_WORDS,
};
use super::types::{
    SpeechAdapterCause, SpeechAdapterError, SupplierVoice, TranscriptWord, TranscriptWordKind,
    ValidatedTranscript,
};

pub(super) fn english_locale(locale: &LocaleTag) -> Result<(), SpeechAdapterError> {
    if locale
        .as_str()
        .split('-')
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("en"))
    {
        Ok(())
    } else {
        Err(SpeechAdapterError::new(
            SpeechAdapterCause::UnsupportedLocale,
        ))
    }
}

pub(super) fn multipart(
    payload: &[u8],
    identity: RequestIdentity,
    keyterms: &[String],
    limit: usize,
) -> Result<(String, Vec<u8>), SpeechAdapterError> {
    let operation = lowercase_hex(identity.operation.as_bytes());
    let boundary = (0..8)
        .map(|n| format!("df-scribe-v2-{operation}-{n}"))
        .find(|b| !payload.windows(b.len()).any(|w| w == b.as_bytes()))
        .ok_or_else(|| SpeechAdapterError::new(SpeechAdapterCause::InvalidInput))?;
    let mut body = BoundedRequestBody::new(limit);
    let append_error = |_| {
        SpeechAdapterError::new(SpeechAdapterCause::Transport(
            NativeHttpCause::RequestTooLarge,
        ))
    };
    for (name, value) in [
        ("model_id", ELEVEN_STT_MODEL),
        ("language_code", ELEVEN_STT_LANGUAGE),
        ("file_format", "pcm_s16le_16"),
        ("timestamps_granularity", "word"),
        ("diarize", "false"),
        ("tag_audio_events", "false"),
        ("webhook", "false"),
        ("use_multi_channel", "false"),
        ("no_verbatim", "false"),
        ("use_speaker_library", "false"),
        ("detect_speaker_roles", "false"),
    ] {
        let part = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
        body.write_all(part.as_bytes()).map_err(append_error)?;
    }
    // The supplier takes one `keyterms` field per term; a JSON array in one field is refused
    // ("invalid_keyword"), observed against the live API 2026-11-06.
    for term in keyterms {
        let part = format!(
            concat!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"keyterms\"\r\n\r\n",
                "{term}\r\n"
            ),
            boundary = boundary,
            term = term
        );
        body.write_all(part.as_bytes()).map_err(append_error)?;
    }
    let file_header = format!(
        concat!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; ",
            "filename=\"audio.pcm\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        ),
        boundary = boundary
    );
    body.write_all(file_header.as_bytes())
        .map_err(append_error)?;
    body.write_all(payload).map_err(append_error)?;
    body.write_all(format!("\r\n--{boundary}--\r\n").as_bytes())
        .map_err(append_error)?;
    Ok((
        format!("multipart/form-data; boundary={boundary}"),
        body.into_bytes(),
    ))
}

pub(super) fn validate_keyterms(keyterms: &[String]) -> Result<(), SpeechAdapterError> {
    if keyterms.len() > MAXIMUM_STT_KEYTERMS
        || keyterms.iter().any(|term| {
            term.trim().is_empty()
                || term.chars().count() > MAXIMUM_STT_KEYTERM_CHARACTERS
                || term.split_whitespace().count() > 5
                || term.chars().any(|character| {
                    character.is_control()
                        || matches!(character, '<' | '>' | '{' | '}' | '[' | ']' | '\\')
                })
        })
    {
        return Err(SpeechAdapterError::new(SpeechAdapterCause::InvalidInput));
    }
    Ok(())
}

pub(super) fn decode_json(
    bytes: &[u8],
    limits: TextSchemaLimits,
) -> Result<Value, SpeechAdapterCause> {
    if bytes.len() > limits.maximum_schema_bytes {
        return Err(SpeechAdapterCause::Json);
    }
    parse_unique_json(bytes, limits).map_err(|_| SpeechAdapterCause::Json)
}

/// The voices of a `GET /v1/voices` answer, in the supplier's order. A voice that cannot be used
/// (no id, an id that cannot be sent, no name, a text with control characters) is left out; an
/// answer without a `voices` list is refused. Labels that are not text are left out.
pub(super) fn parse_voice_list(json: &Value) -> Result<Vec<SupplierVoice>, SpeechAdapterCause> {
    let listed = json
        .get("voices")
        .and_then(Value::as_array)
        .ok_or(SpeechAdapterCause::VoiceList)?;
    Ok(listed
        .iter()
        .filter_map(|voice| {
            let labels = voice
                .get("labels")
                .and_then(Value::as_object)
                .map(|labels| {
                    labels
                        .iter()
                        .filter_map(|(key, value)| {
                            value
                                .as_str()
                                .filter(|value| !value.trim().is_empty())
                                .map(|value| (key.clone(), value.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let description = voice
                .get("description")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty());
            SupplierVoice::new(
                voice.get("voice_id")?.as_str()?,
                voice.get("name")?.as_str()?,
                labels,
                description,
            )
            .ok()
        })
        .collect())
}

pub(super) fn optional_id(
    value: Option<&Value>,
) -> Result<Option<ProviderRequestId>, SpeechAdapterCause> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s))
            if s.len() <= MAXIMUM_SUPPLIER_ID_BYTES && !s.chars().any(char::is_control) =>
        {
            ProviderRequestId::new(s)
                .map(Some)
                .map_err(|_| SpeechAdapterCause::Transcript)
        }
        _ => Err(SpeechAdapterCause::Transcript),
    }
}

fn optional_time(value: Option<&Value>, maximum: f64) -> Result<Option<f64>, SpeechAdapterCause> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= maximum)
            .map(Some)
            .ok_or(SpeechAdapterCause::Transcript),
    }
}

fn closed_object<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, SpeechAdapterCause> {
    let object = value.as_object().ok_or(SpeechAdapterCause::Transcript)?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(SpeechAdapterCause::Transcript);
    }
    Ok(object)
}

fn absent_or_empty(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null))
        || value.is_some_and(|v| v.as_array().is_some_and(Vec::is_empty))
}

pub(super) fn parse_transcript(
    json: &Value,
    locale: &LocaleTag,
    duration: Duration,
    maximum: Duration,
) -> Result<ValidatedTranscript, SpeechAdapterCause> {
    let o = closed_object(
        json,
        &[
            "language_code",
            "language_probability",
            "text",
            "words",
            "channel_index",
            "additional_formats",
            "transcription_id",
            "entities",
            "audio_duration_secs",
            "edited_transcript",
        ],
    )?;
    if !matches!(o.get("channel_index"), None | Some(Value::Null))
        || !matches!(o.get("edited_transcript"), None | Some(Value::Null))
        || !absent_or_empty(o.get("entities"))
        || !absent_or_empty(o.get("additional_formats"))
    {
        return Err(SpeechAdapterCause::Transcript);
    }
    optional_id(o.get("transcription_id"))?;
    optional_time(o.get("audio_duration_secs"), maximum.as_secs_f64())?;
    let detected = o
        .get("language_code")
        .and_then(Value::as_str)
        .filter(|s| (2..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .ok_or(SpeechAdapterCause::Transcript)?;
    let probability = o
        .get("language_probability")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
        .ok_or(SpeechAdapterCause::Transcript)?;
    let text = o
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| s.len() <= MAXIMUM_TRANSCRIPT_BYTES)
        .ok_or(SpeechAdapterCause::Transcript)?;
    let values = o
        .get("words")
        .and_then(Value::as_array)
        .filter(|w| w.len() <= MAXIMUM_TRANSCRIPT_WORDS)
        .ok_or(SpeechAdapterCause::Transcript)?;
    let mut words = Vec::new();
    words
        .try_reserve(values.len())
        .map_err(|_| SpeechAdapterCause::Transcript)?;
    let mut bytes = 0usize;
    let mut last_start = 0.0;
    for value in values {
        let w = closed_object(
            value,
            &[
                "text",
                "type",
                "logprob",
                "start",
                "end",
                "speaker_id",
                "characters",
                "channel_index",
            ],
        )?;
        if !matches!(w.get("channel_index"), None | Some(Value::Null))
            || !matches!(w.get("speaker_id"), None | Some(Value::Null))
            || !absent_or_empty(w.get("characters"))
        {
            return Err(SpeechAdapterCause::Transcript);
        }
        let word = w
            .get("text")
            .and_then(Value::as_str)
            .ok_or(SpeechAdapterCause::Transcript)?;
        bytes = bytes
            .checked_add(word.len())
            .filter(|n| *n <= MAXIMUM_TRANSCRIPT_BYTES)
            .ok_or(SpeechAdapterCause::Transcript)?;
        let kind = match w.get("type").and_then(Value::as_str) {
            Some("word") => TranscriptWordKind::Word,
            Some("spacing") => TranscriptWordKind::Spacing,
            _ => return Err(SpeechAdapterCause::Transcript),
        };
        let log_probability = w
            .get("logprob")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n <= 0.0)
            .ok_or(SpeechAdapterCause::Transcript)?;
        let start = optional_time(w.get("start"), duration.as_secs_f64())?;
        let end = optional_time(w.get("end"), duration.as_secs_f64())?;
        if kind == TranscriptWordKind::Word && (start.is_none() || end.is_none()) {
            return Err(SpeechAdapterCause::Transcript);
        }
        if start.zip(end).is_some_and(|(s, e)| s > e) || start.is_some_and(|s| s < last_start) {
            return Err(SpeechAdapterCause::Transcript);
        }
        if let Some(start) = start {
            last_start = start;
        }
        words.push(TranscriptWord {
            text: word.to_owned(),
            kind,
            start_seconds: start,
            end_seconds: end,
            log_probability,
        });
    }
    Ok(ValidatedTranscript::new(
        locale.clone(),
        text.to_owned(),
        detected.to_owned(),
        probability,
        words,
    ))
}
