//! HLTV Data Source adapter (ADR-0001): a pure parser ([`parse`], Seam 2)
//! and a fetch layer that loads pages through headless Chrome over CDP
//! ([`ChromePages`]). Team logos are downloaded once ([`LogoCache`]).
//!
//! `fetch_event` of a Major's Stage event returns the Major (the parent
//! HLTV event): the canonical Event, whose Stages are those Stage events.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::domain::{Event, EventId, EventSnapshot, MatchId};
use crate::ports::{Clock, MatchDetails, MatchSource, SourceError};

pub mod chrome;
pub mod flaresolverr;
mod details;
pub mod logos;
pub mod parse;

pub use chrome::ChromePages;
pub use flaresolverr::FlareSolverrPages;

pub use logos::LogoCache;
use parse::EventPage;

const BASE: &str = "https://www.hltv.org";

/// reqwest (ours, and chromiumoxide's for `/json/version`) is built on
/// rustls without a bundled crypto provider; install ring once.
fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Loads one page and returns its rendered HTML.
#[async_trait]
pub trait PageLoader: Send + Sync {
    async fn load(&self, url: &str) -> Result<String, SourceError>;
}

/// How Match pages are fetched.
enum Details {
    /// The guarded HTTP client of `hltv-client` (stop rule, budget).
    Guarded(Arc<hltv_client::GuardedClient>, SqlitePool),
    /// The same Chrome loader as the Event pages, with a back-off and a
    /// daily cap (production since 2026-12-04, see `details::fetch_via_pages`).
    Pages(Arc<dyn PageLoader>, SqlitePool),
}

pub struct HltvSource {
    pages: Arc<dyn PageLoader>,
    clock: Arc<dyn Clock>,
    logos: Option<LogoCache>,
    details: Option<Details>,
    /// Pages of Stage events HLTV marks as finished: they no longer change.
    finished_stages: Mutex<HashMap<EventId, EventPage>>,
}

impl HltvSource {
    pub fn new(pages: Arc<dyn PageLoader>, clock: Arc<dyn Clock>) -> HltvSource {
        HltvSource {
            pages,
            clock,
            logos: None,
            details: None,
            finished_stages: Mutex::new(HashMap::new()),
        }
    }

    /// Downloads the logo of every team it sees into `logos`, once.
    pub fn with_logos(mut self, logos: LogoCache) -> HltvSource {
        self.logos = Some(logos);
        self
    }

    /// Adds the guarded client for fetching HLTV Match pages.
    pub fn with_match_details(
        mut self,
        client: Arc<hltv_client::GuardedClient>,
        db: SqlitePool,
    ) -> Self {
        self.details = Some(Details::Guarded(client, db));
        self
    }

    /// Fetches HLTV Match pages through `pages` (FlareSolverr in production,
    /// or the Event pages' own Chrome loader).
    pub fn with_match_details_via(mut self, pages: Arc<dyn PageLoader>, db: SqlitePool) -> Self {
        self.details = Some(Details::Pages(pages, db));
        self
    }

    async fn event_page(&self, id: EventId, slug: &str) -> Result<EventPage, SourceError> {
        let html = self.pages.load(&format!("{BASE}/events/{id}/{slug}")).await?;
        let page = parse::event_page(&html)?;
        if page.event.id != id {
            return Err(parse::parse_error(format!(
                "asked for event {id}, HLTV showed event {}",
                page.event.id
            )));
        }
        Ok(page)
    }

    async fn stage_page(&self, id: EventId, slug: &str) -> Result<EventPage, SourceError> {
        if let Some(page) = self.finished_stages.lock().await.get(&id) {
            return Ok(page.clone());
        }
        let page = self.event_page(id, slug).await?;
        if page.ended {
            self.finished_stages.lock().await.insert(id, page.clone());
        }
        Ok(page)
    }
}

#[async_trait]
impl MatchSource for HltvSource {
    async fn fetch_match_details(&self, id: MatchId) -> Result<MatchDetails, SourceError> {
        match self.details.as_ref().ok_or(SourceError::NotConfigured)? {
            Details::Guarded(client, db) => {
                details::fetch(client, db, id, self.clock.as_ref()).await
            }
            Details::Pages(pages, db) => {
                details::fetch_via_pages(pages.as_ref(), db, id, self.clock.as_ref()).await
            }
        }
    }

    async fn list_events(&self) -> Result<Vec<Event>, SourceError> {
        let html = self.pages.load(&format!("{BASE}/events")).await?;
        parse::event_list(&html)
    }

    async fn fetch_event(&self, id: EventId) -> Result<EventSnapshot, SourceError> {
        // HLTV redirects any slug to the event's own one.
        let mut main = self.event_page(id, "event").await?;
        if let Some(parent) = main.parent().cloned() {
            main = self.event_page(parent.id, &parent.slug).await?;
        }
        let mut stage_pages = Vec::new();
        for link in main.stage_events() {
            stage_pages.push(self.stage_page(link.id, &link.slug).await?);
        }
        let listing = self.pages.load(&format!("{BASE}/matches")).await?;
        let (live, upcoming) = parse::match_listing(&listing)?;
        let mut snapshot = parse::snapshot(&main, &stage_pages, &live, self.clock.now())?;
        snapshot.listed_matches = upcoming
            .into_iter()
            .filter(|game| {
                game.event_id.is_none_or(|event| {
                    event == main.event.id || stage_pages.iter().any(|stage| stage.event.id == event)
                })
            })
            .collect();

        if let Some(logos) = &self.logos {
            for team in &snapshot.teams {
                if let Err(e) = logos.ensure(team).await {
                    tracing::warn!("logo of team {} ({}): {e}", team.id, team.name);
                }
            }
        }
        Ok(snapshot)
    }
}
