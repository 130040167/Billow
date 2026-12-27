//! Shared validation for URLs supplied to the kernel, native host and Web panel.

use url::Url;

/// Require a literal authority before the parser repairs forms like `http:///path`.
/// Keep the original spelling for storage, especially for signed subscription URLs.
pub(crate) fn parse(raw: &str) -> Option<Url> {
    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || authority.ends_with(':')
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    (url.has_host() && url.port() != Some(0)).then_some(url)
}

fn login_url(raw: &str) -> Option<(Url, &str)> {
    let url = parse(raw)?;
    // Authentication must not accept a normalized-away path or even empty userinfo.
    let (_, rest) = raw.split_once("://")?;
    let (authority, suffix) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if authority.contains('@') || url.fragment().is_some() {
        return None;
    }
    Some((url, suffix))
}

pub(crate) fn control_origin(raw: &str) -> Option<String> {
    let (url, suffix) = login_url(raw)?;
    matches!(suffix, "" | "/").then(|| url.origin().ascii_serialization())
}

pub(crate) fn registration_url(raw: &str) -> Option<Url> {
    if raw.len() > 4096 {
        return None;
    }
    let (url, suffix) = login_url(raw)?;
    suffix.starts_with('/').then_some(url)
}
