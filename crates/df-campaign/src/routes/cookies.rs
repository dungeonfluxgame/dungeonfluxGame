//! The display cookies and the request checks that stand in for a CSRF token on redeem and renew.

use http::{HeaderMap, header};

pub const DEVICE_COOKIE: &str = "__Host-df_display_device";
pub const TICKET_COOKIE: &str = "__Host-df_display_ticket";
/// The custom header that forces a CORS preflight no server answers.
pub const DEVICE_HEADER: &str = "x-df-device";

/// `Secure; HttpOnly; SameSite=Strict; Path=/` and a `Max-Age` in seconds.
pub fn set_cookie(name: &str, value: &str, max_age_seconds: u64) -> String {
    format!("{name}={value}; Max-Age={max_age_seconds}; Path=/; Secure; HttpOnly; SameSite=Strict")
}

pub fn clear_cookie(name: &str) -> String {
    format!("{name}=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict")
}

/// The value of a cookie by name, across every `Cookie` header.
fn cookie_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
}

/// The value of a cookie by name, across every `Cookie` header.
pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    cookie_str(headers, name).map(str::to_owned)
}

/// Why a display request was refused before it reached the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayRequestRefusal {
    MissingOrForeignOrigin,
    CrossSite,
    MissingDeviceHeader,
    NotJson,
    MissingDeviceCookie,
}

/// Returns the single UTF-8 header value for `name` when present once, `Ok(None)` when absent,
/// or `Err(())` when duplicated or non-UTF-8.
fn single_header(
    headers: &HeaderMap,
    name: impl http::header::AsHeaderName,
) -> Result<Option<&str>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    first.to_str().map(Some).map_err(|_| ())
}

/// The checks that replace a CSRF token on `display/redeem` and `display/renew` (8.5): the
/// `Strict` device cookie, a single `Origin` equal to the configured origin, a `Sec-Fetch-Site`
/// that, when present, appears once and is `same-origin` (absent is accepted only because the
/// Origin, the custom header and the Strict cookie are all present), a JSON content type and the
/// custom `X-DF-Device` header.
pub fn check_display_request(
    headers: &HeaderMap,
    origin: &str,
) -> Result<(), DisplayRequestRefusal> {
    match single_header(headers, header::ORIGIN) {
        Ok(Some(value)) if value == origin => {}
        _ => return Err(DisplayRequestRefusal::MissingOrForeignOrigin),
    }
    match single_header(headers, "sec-fetch-site") {
        Ok(None) | Ok(Some("same-origin")) => {}
        Ok(Some(_)) | Err(()) => return Err(DisplayRequestRefusal::CrossSite),
    }
    if headers
        .get(DEVICE_HEADER)
        .is_none_or(|value| value.is_empty())
    {
        return Err(DisplayRequestRefusal::MissingDeviceHeader);
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|kind| kind.trim() == "application/json")
        });
    if !json {
        return Err(DisplayRequestRefusal::NotJson);
    }
    if cookie_str(headers, DEVICE_COOKIE).is_none() {
        return Err(DisplayRequestRefusal::MissingDeviceCookie);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use http::{HeaderMap, HeaderValue, header};

    use super::{DEVICE_COOKIE, DEVICE_HEADER, DisplayRequestRefusal, check_display_request};

    const ORIGIN: &str = "https://table.example.test";

    fn valid_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, HeaderValue::from_static(ORIGIN));
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        headers.insert(DEVICE_HEADER, HeaderValue::from_static("1"));
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{DEVICE_COOKIE}=dev-secret")).unwrap(),
        );
        headers
    }

    #[test]
    fn duplicate_origin_or_sec_fetch_site_headers_are_rejected() {
        assert_eq!(check_display_request(&valid_headers(), ORIGIN), Ok(()));

        let mut dup_origin_foreign = valid_headers();
        dup_origin_foreign.append(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example.test"),
        );
        assert_eq!(
            check_display_request(&dup_origin_foreign, ORIGIN),
            Err(DisplayRequestRefusal::MissingOrForeignOrigin)
        );

        let mut dup_origin_same = valid_headers();
        dup_origin_same.append(header::ORIGIN, HeaderValue::from_static(ORIGIN));
        assert_eq!(
            check_display_request(&dup_origin_same, ORIGIN),
            Err(DisplayRequestRefusal::MissingOrForeignOrigin)
        );

        let mut dup_fetch_site = valid_headers();
        dup_fetch_site.append("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert_eq!(
            check_display_request(&dup_fetch_site, ORIGIN),
            Err(DisplayRequestRefusal::CrossSite)
        );

        let mut dup_fetch_site_same = valid_headers();
        dup_fetch_site_same.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert_eq!(
            check_display_request(&dup_fetch_site_same, ORIGIN),
            Err(DisplayRequestRefusal::CrossSite)
        );
    }
}
