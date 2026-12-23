//! Following redirects by hand, so what the user supplied never travels to a
//! host they didn't name.

use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue,
    LOCATION, RANGE, TRANSFER_ENCODING,
};
use reqwest::{Method, StatusCode, Url};

use crate::error::SendError;
use crate::response::ACCEPTED_ENCODINGS;

/// Where `response` redirects to, if it is a redirect with a usable
/// `Location`.
pub(crate) fn target(response: &reqwest::Response) -> Option<Url> {
    let redirects = matches!(
        response.status(),
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    );
    if !redirects {
        return None;
    }
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    let to = response.url().join(location).ok()?;
    matches!(to.scheme(), "http" | "https").then_some(to)
}

/// `request`, which got `status` from `from`, rewritten to go to `to`.
///
/// 307 and 308 resend the method and body; the others become a `GET`
/// without one, as browsers do. Leaving the origin drops every header the
/// request carried, so a token in any header stays with the host it was
/// meant for, and a body is never resent to another origin at all (a
/// 307/308 there is refused: the payload, often secret, was meant for
/// the first host). HTTPS to plain HTTP is refused outright when there
/// is anything beyond the URL to expose. `Range`/`If-Range` never follow
/// a redirect either: the offset was for the original resource, and
/// applying it to the target would splice two resources together.
pub(crate) fn follow(
    mut request: reqwest::Request,
    status: StatusCode,
    to: Url,
    has_payload: bool,
) -> Result<reqwest::Request, SendError> {
    let from = request.url();
    if from.scheme() == "https" && to.scheme() == "http" && has_payload {
        return Err(SendError::InsecureRedirect);
    }
    let same_origin = from.origin() == to.origin();
    let resends_body = matches!(
        status,
        StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT
    );
    let body_present = request
        .body()
        .is_some_and(|body| body.as_bytes().is_none_or(|bytes| !bytes.is_empty()));
    if resends_body && !same_origin && body_present {
        return Err(SendError::CrossOriginRedirectBody);
    }
    // The resume offset belongs to the original URL only.
    request.headers_mut().remove(RANGE);
    request
        .headers_mut()
        .remove(HeaderName::from_static("if-range"));
    if !resends_body {
        *request.body_mut() = None;
        if request.method() != Method::HEAD {
            *request.method_mut() = Method::GET;
        }
        let headers = request.headers_mut();
        for name in [
            CONTENT_TYPE,
            CONTENT_LENGTH,
            CONTENT_ENCODING,
            TRANSFER_ENCODING,
        ] {
            headers.remove(name);
        }
    }
    if !same_origin {
        let headers = request.headers_mut();
        let content_type = headers
            .remove(CONTENT_TYPE)
            .filter(|_| resends_body && body_present);
        headers.clear();
        headers.insert(
            ACCEPT_ENCODING,
            HeaderValue::from_static(ACCEPTED_ENCODINGS),
        );
        if let Some(content_type) = content_type {
            headers.insert(CONTENT_TYPE, content_type);
        }
    }
    *request.url_mut() = to;
    Ok(request)
}

#[cfg(test)]
mod tests {
    use reqwest::header::{AUTHORIZATION, HeaderName};

    use super::*;

    fn request(method: Method, url: &str) -> reqwest::Request {
        let mut request = reqwest::Request::new(method, Url::parse(url).unwrap());
        let headers = request.headers_mut();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret"));
        headers.insert(
            HeaderName::from_static("x-api-key"),
            HeaderValue::from_static("k"),
        );
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        *request.body_mut() = Some("{}".into());
        request
    }

    fn url(url: &str) -> Url {
        Url::parse(url).unwrap()
    }

    fn header_names(request: &reqwest::Request) -> Vec<&str> {
        let mut names: Vec<&str> = request.headers().keys().map(HeaderName::as_str).collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn leaving_the_origin_drops_every_supplied_header() {
        let next = follow(
            request(Method::GET, "https://api.test/a"),
            StatusCode::FOUND,
            url("https://elsewhere.test/b"),
            true,
        )
        .unwrap();
        assert_eq!(header_names(&next), ["accept-encoding"]);
        assert_eq!(next.url().as_str(), "https://elsewhere.test/b");
    }

    #[test]
    fn another_port_is_another_origin() {
        let next = follow(
            request(Method::GET, "http://127.0.0.1:1/a"),
            StatusCode::FOUND,
            url("http://127.0.0.1:2/a"),
            true,
        )
        .unwrap();
        assert!(next.headers().get(AUTHORIZATION).is_none());
    }

    #[test]
    fn the_same_origin_keeps_its_headers() {
        let next = follow(
            request(Method::GET, "https://api.test/a"),
            StatusCode::MOVED_PERMANENTLY,
            url("https://api.test/b"),
            true,
        )
        .unwrap();
        assert_eq!(header_names(&next), ["authorization", "x-api-key"]);
    }

    #[test]
    fn see_other_turns_a_post_into_a_get_without_a_body() {
        let next = follow(
            request(Method::POST, "https://api.test/a"),
            StatusCode::SEE_OTHER,
            url("https://api.test/b"),
            true,
        )
        .unwrap();
        assert_eq!(next.method(), Method::GET);
        assert!(next.body().is_none());
        assert!(next.headers().get(CONTENT_TYPE).is_none());
    }

    #[test]
    fn a_temporary_redirect_resends_the_method_body_and_content_type() {
        let next = follow(
            request(Method::POST, "https://api.test/a"),
            StatusCode::TEMPORARY_REDIRECT,
            url("https://api.test/b"),
            true,
        )
        .unwrap();
        assert_eq!(next.method(), Method::POST);
        assert!(next.body().is_some());
        assert_eq!(
            header_names(&next),
            ["authorization", "content-type", "x-api-key"]
        );
    }

    #[test]
    fn a_body_is_never_resent_to_another_origin() {
        for status in [
            StatusCode::TEMPORARY_REDIRECT,
            StatusCode::PERMANENT_REDIRECT,
        ] {
            let refused = follow(
                request(Method::POST, "https://api.test/a"),
                status,
                url("https://other.test/b"),
                true,
            );
            assert!(
                matches!(refused, Err(SendError::CrossOriginRedirectBody)),
                "{status}"
            );
        }
        // An empty body has nothing to leak and may still follow.
        let mut empty = request(Method::POST, "https://api.test/a");
        *empty.body_mut() = Some("".into());
        assert!(
            follow(
                empty,
                StatusCode::TEMPORARY_REDIRECT,
                url("https://other.test/b"),
                true,
            )
            .is_ok()
        );
    }

    #[test]
    fn range_never_follows_a_redirect() {
        let mut ranged = request(Method::GET, "https://api.test/a");
        ranged
            .headers_mut()
            .insert(RANGE, HeaderValue::from_static("bytes=100-"));
        ranged.headers_mut().insert(
            HeaderName::from_static("if-range"),
            HeaderValue::from_static("\"etag\""),
        );
        *ranged.body_mut() = None;
        for to in ["https://api.test/b", "https://other.test/b"] {
            let next = follow(
                ranged.try_clone().unwrap(),
                StatusCode::FOUND,
                url(to),
                true,
            )
            .unwrap();
            assert!(next.headers().get(RANGE).is_none(), "{to}");
            assert!(
                next.headers()
                    .get(HeaderName::from_static("if-range"))
                    .is_none(),
                "{to}"
            );
        }
    }

    #[test]
    fn https_to_http_is_refused_when_there_is_something_to_expose() {
        let downgrade = |has_payload| {
            follow(
                request(Method::GET, "https://api.test/a"),
                StatusCode::FOUND,
                url("http://api.test/a"),
                has_payload,
            )
        };
        assert!(matches!(downgrade(true), Err(SendError::InsecureRedirect)));
        assert!(downgrade(false).is_ok());
    }
}
