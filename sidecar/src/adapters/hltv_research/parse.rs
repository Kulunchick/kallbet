//! Shared HLTV Match page parser, re-exported for existing sidecar callers.
pub use hltv_client::is_cloudflare_challenge;
pub use hltv_client::match_page::{ParseError, parse_match_page};
