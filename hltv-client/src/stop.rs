//! The stop rule: the first HTTP 403, HTTP 429, `cf-mitigated` header or
//! Cloudflare challenge body stops all HLTV requests until the operator clears
//! the stop. Nothing is retried and nothing tries to get around it.

use crate::transport::HttpResponse;
use chrono::{DateTime, Utc};

/// Detects Cloudflare challenge / block pages from the status, the
/// `cf-mitigated` header or the start of the body.
pub fn is_cloudflare_challenge(status: u16, cf_mitigated: Option<&str>, body: &str) -> bool {
    if status == 403 || status == 429 {
        return true;
    }
    if cf_mitigated.is_some_and(|v| !v.trim().is_empty()) {
        return true;
    }
    let mut end = body.len().min(8192);
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let head = &body[..end];
    head.contains("<title>Just a moment...</title>")
        || head.contains("_cf_chl_opt")
        || head.contains("cf-browser-verification")
        || head.contains("Attention Required! | Cloudflare")
        || head.contains("challenges.cloudflare.com")
}

/// Why `resp` stops collection, or `None` when it does not.
pub fn stop_reason(resp: &HttpResponse) -> Option<String> {
    if !is_cloudflare_challenge(resp.status, resp.cf_mitigated.as_deref(), &resp.body) {
        return None;
    }
    Some(if let Some(cf) = &resp.cf_mitigated {
        format!("cf-mitigated={cf}")
    } else if resp.status == 429 {
        "rate limited (429)".to_string()
    } else if resp.status == 403 {
        "forbidden (403)".to_string()
    } else {
        "Cloudflare challenge body".to_string()
    })
}

/// A stop, as persisted and as shown to the operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopRecord {
    pub at: DateTime<Utc>,
    pub url: String,
    pub status: u16,
    pub reason: String,
    /// SHA-256 of the response body that triggered the stop (for the audit;
    /// the body itself is not kept by the guard).
    pub body_sha256: String,
}

impl std::fmt::Display for StopRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "HLTV collection stopped at {} after HTTP {} ({}) on {}",
            self.at.to_rfc3339(),
            self.status,
            self.reason,
            self.url
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(status: u16, cf: Option<&str>, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            cf_mitigated: cf.map(str::to_owned),
            location: None,
            body: body.into(),
        }
    }

    #[test]
    fn reasons() {
        assert_eq!(stop_reason(&resp(403, None, "")).unwrap(), "forbidden (403)");
        assert_eq!(stop_reason(&resp(429, None, "")).unwrap(), "rate limited (429)");
        assert_eq!(
            stop_reason(&resp(200, Some("challenge"), "")).unwrap(),
            "cf-mitigated=challenge"
        );
        assert_eq!(
            stop_reason(&resp(200, None, "<title>Just a moment...</title>")).unwrap(),
            "Cloudflare challenge body"
        );
        assert!(stop_reason(&resp(200, None, "<html>match</html>")).is_none());
        assert!(stop_reason(&resp(404, None, "")).is_none());
        assert!(stop_reason(&resp(503, Some(" "), "")).is_none());
    }

    #[test]
    fn multibyte_body_at_the_cut_does_not_panic() {
        let body = "é".repeat(5000);
        assert!(!is_cloudflare_challenge(200, None, &body));
    }
}
