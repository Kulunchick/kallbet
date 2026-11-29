//! Which HLTV paths a request may target, and how a redirect is followed.

/// The paths a client may request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathPolicy {
    /// `/matches/*` only (the research collector).
    MatchesOnly,
    /// `/matches/*` and the weekly team ranking `/ranking/teams` (spec #67).
    MatchesAndRanking,
}

fn path_of(url: &str) -> Result<&str, String> {
    let after_scheme = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .ok_or_else(|| format!("missing scheme in {url:?}"))?;
    let path = match after_scheme.find('/') {
        Some(idx) => &after_scheme[idx..],
        None => "/",
    };
    Ok(path.split(['?', '#']).next().unwrap_or(path))
}

/// Refuses every path the policy does not allow, any `/stats/` path and any
/// betting page (HLTV's bookmaker odds are never read).
pub fn validate_url(url: &str, policy: PathPolicy) -> Result<(), String> {
    let path = path_of(url)?;
    let lower = path.to_ascii_lowercase();
    let forbidden = lower.contains("/stats/") || lower.contains("betting");
    let matches = lower.starts_with("/matches/");
    let ranking = lower == "/ranking/teams" || lower.starts_with("/ranking/teams/");
    let allowed = match policy {
        PathPolicy::MatchesOnly => matches,
        PathPolicy::MatchesAndRanking => matches || ranking,
    };
    if forbidden || !allowed {
        let what = match policy {
            PathPolicy::MatchesOnly => "only /matches/* paths are permitted",
            PathPolicy::MatchesAndRanking => {
                "only /matches/* and /ranking/teams* paths are permitted"
            }
        };
        return Err(format!("{what}; refused {url:?}"));
    }
    Ok(())
}

/// Resolves a redirect `Location` against `origin_url`: same scheme and host,
/// and a path the policy allows.
pub fn resolve_same_origin_redirect(
    origin_url: &str,
    location: &str,
    policy: PathPolicy,
) -> Result<String, String> {
    let (scheme, rest) = origin_url
        .split_once("://")
        .ok_or_else(|| format!("bad origin {origin_url:?}"))?;
    let host_port = rest.split('/').next().unwrap_or("");
    let resolved = if let Some((loc_scheme, loc_rest)) = location
        .split_once("://")
        .filter(|_| location.starts_with("http://") || location.starts_with("https://"))
    {
        let loc_host = loc_rest.split('/').next().unwrap_or("");
        if !loc_scheme.eq_ignore_ascii_case(scheme) || !loc_host.eq_ignore_ascii_case(host_port) {
            return Err(format!("refused cross-origin redirect to {location:?}"));
        }
        location.to_string()
    } else if location.starts_with('/') && !location.starts_with("//") {
        format!("{scheme}://{host_port}{location}")
    } else {
        return Err(format!("refused relative redirect {location:?}"));
    };
    validate_url(&resolved, policy)?;
    Ok(resolved)
}

/// `http://127.0.0.1`, `http://localhost` or `http://[::1]`: a local stand-in
/// server, the only place the plain transport may talk to.
pub fn is_loopback_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = if rest.starts_with("[::1]") {
        "[::1]"
    } else {
        rest.split(['/', ':']).next().unwrap_or("")
    };
    host == "127.0.0.1" || host == "localhost" || host == "[::1]"
}

#[cfg(test)]
mod tests {
    use super::*;
    use PathPolicy::*;

    #[test]
    fn policies() {
        let m = "https://www.hltv.org/matches/2390000/a-vs-b";
        let r = "https://www.hltv.org/ranking/teams/2026/november/23";
        assert!(validate_url(m, MatchesOnly).is_ok());
        assert!(validate_url(r, MatchesOnly).is_err());
        assert!(validate_url(m, MatchesAndRanking).is_ok());
        assert!(validate_url(r, MatchesAndRanking).is_ok());
        assert!(validate_url("https://www.hltv.org/ranking/teams", MatchesAndRanking).is_ok());
        for bad in [
            "https://www.hltv.org/stats/matches/1/x",
            "https://www.hltv.org/matches/1/stats/x",
            "https://www.hltv.org/betting/money",
            "https://www.hltv.org/matches/1/x-betting",
            "https://www.hltv.org/ranking/players",
            "https://www.hltv.org/",
            "www.hltv.org/matches/1/x",
        ] {
            assert!(validate_url(bad, MatchesAndRanking).is_err(), "{bad}");
        }
    }

    #[test]
    fn redirects_stay_on_origin_and_policy() {
        let o = "https://www.hltv.org/matches/1/match";
        assert_eq!(
            resolve_same_origin_redirect(o, "/matches/1/a-vs-b", MatchesOnly).unwrap(),
            "https://www.hltv.org/matches/1/a-vs-b"
        );
        assert!(resolve_same_origin_redirect(o, "https://evil.test/matches/1/x", MatchesOnly).is_err());
        assert!(resolve_same_origin_redirect(o, "//evil.test/matches/1/x", MatchesOnly).is_err());
        assert!(resolve_same_origin_redirect(o, "/stats/matches/1", MatchesOnly).is_err());
        assert!(resolve_same_origin_redirect(o, "matches/1/x", MatchesOnly).is_err());
    }

    #[test]
    fn loopback() {
        assert!(is_loopback_url("http://127.0.0.1:8080/matches/1/x"));
        assert!(is_loopback_url("http://localhost/matches/1/x"));
        assert!(is_loopback_url("http://[::1]:9/matches/1/x"));
        assert!(!is_loopback_url("https://127.0.0.1/matches/1/x"));
        assert!(!is_loopback_url("http://www.hltv.org/matches/1/x"));
    }
}
