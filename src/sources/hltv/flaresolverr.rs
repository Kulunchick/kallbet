//! Loads HLTV Match pages through a FlareSolverr service
//! (<https://github.com/FlareSolverr/FlareSolverr>), `POST {base}/v1` with
//! `request.get`. Operator decision 2026-12-04 (docs/deploy.md): the headless
//! Chrome of the Event polling is not let through on Match pages, FlareSolverr
//! is. One page at a time.

use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::sync::Mutex;

use super::PageLoader;
use crate::config::url_origin;
use crate::ports::SourceError;

/// How long FlareSolverr may take for one page, challenge included.
const MAX_TIMEOUT_MS: u64 = 60_000;

pub struct FlareSolverrPages {
    endpoint: String,
    http: reqwest::Client,
    one_at_a_time: Mutex<()>,
}

#[derive(Deserialize)]
struct Reply {
    status: String,
    #[serde(default)]
    message: String,
    solution: Option<Solution>,
}

#[derive(Deserialize)]
struct Solution {
    status: u16,
    #[serde(default)]
    response: String,
}

impl FlareSolverrPages {
    /// `base`: the service root, e.g. `http://flaresolverr:8191`.
    pub fn new(base: &str) -> FlareSolverrPages {
        super::install_tls_provider();
        FlareSolverrPages {
            endpoint: format!("{}/v1", base.trim_end_matches('/')),
            http: reqwest::Client::builder()
                .timeout(Duration::from_millis(MAX_TIMEOUT_MS + 30_000))
                .build()
                .expect("a reqwest client without custom TLS builds"),
            one_at_a_time: Mutex::new(()),
        }
    }
}

fn unavailable(message: String) -> SourceError {
    SourceError::Unavailable(format!("hltv (flaresolverr): {message}"))
}

/// The page out of a FlareSolverr reply, or why there is none.
fn page_of(reply: Reply, url: &str) -> Result<String, SourceError> {
    if reply.status != "ok" {
        return Err(unavailable(format!("{url}: {}", reply.message)));
    }
    let solution = reply
        .solution
        .ok_or_else(|| unavailable(format!("{url}: reply without a solution")))?;
    match solution.status {
        200 => Ok(solution.response),
        404 => Err(SourceError::NotFound),
        status => Err(unavailable(format!("{url}: HTTP {status}"))),
    }
}

#[async_trait]
impl PageLoader for FlareSolverrPages {
    async fn load(&self, url: &str) -> Result<String, SourceError> {
        let _turn = self.one_at_a_time.lock().await;
        let reply: Reply = self
            .http
            .post(&self.endpoint)
            .json(&serde_json::json!({
                "cmd": "request.get",
                "url": url,
                "maxTimeout": MAX_TIMEOUT_MS,
            }))
            .send()
            .await
            .map_err(|e| unavailable(format!("{}: {e}", url_origin(&self.endpoint))))?
            .json()
            .await
            .map_err(|e| unavailable(format!("unreadable reply: {e}")))?;
        page_of(reply, url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(json: &str) -> Reply {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_solved_page_is_returned() {
        let r = reply(r#"{"status":"ok","message":"Challenge not detected!","solution":{"url":"https://www.hltv.org/matches/1/a-vs-b","status":200,"response":"<html>page</html>","userAgent":"x"}}"#);
        assert_eq!(page_of(r, "u").unwrap(), "<html>page</html>");
    }

    #[test]
    fn an_error_or_a_blocked_page_is_unavailable() {
        let r = reply(r#"{"status":"error","message":"Error: Challenge not solved"}"#);
        assert!(matches!(page_of(r, "u"), Err(SourceError::Unavailable(_))));
        let r = reply(r#"{"status":"ok","message":"","solution":{"status":403,"response":""}}"#);
        assert!(matches!(page_of(r, "u"), Err(SourceError::Unavailable(_))));
        let r = reply(r#"{"status":"ok","message":""}"#);
        assert!(matches!(page_of(r, "u"), Err(SourceError::Unavailable(_))));
    }

    #[test]
    fn a_missing_page_is_not_found() {
        let r = reply(r#"{"status":"ok","message":"","solution":{"status":404,"response":""}}"#);
        assert!(matches!(page_of(r, "u"), Err(SourceError::NotFound)));
    }
}
