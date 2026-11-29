//! An in-memory [`GuardStore`] for tests and one-off runs.

use crate::{
    guard::{GuardStore, StoreError},
    stop::StopRecord,
};
use async_trait::async_trait;
use std::{collections::HashMap, sync::Mutex};

#[derive(Default)]
pub struct MemoryStore {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    stop: Option<StopRecord>,
    stops_recorded: usize,
    days: HashMap<String, u32>,
    fail: bool,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
    /// What the operator's clear command does.
    pub fn clear_stop(&self) {
        self.inner.lock().unwrap().stop = None;
    }
    pub fn stops_recorded(&self) -> usize {
        self.inner.lock().unwrap().stops_recorded
    }
    pub fn set_spent(&self, day: &str, spent: u32) {
        self.inner.lock().unwrap().days.insert(day.into(), spent);
    }
    /// Makes every call fail (a store that cannot be read).
    pub fn set_failing(&self, fail: bool) {
        self.inner.lock().unwrap().fail = fail;
    }
}

#[async_trait]
impl GuardStore for MemoryStore {
    async fn open_stop(&self) -> Result<Option<StopRecord>, StoreError> {
        let inner = self.inner.lock().unwrap();
        if inner.fail {
            return Err(StoreError("store unavailable".into()));
        }
        Ok(inner.stop.clone())
    }
    async fn record_stop(&self, stop: &StopRecord) -> Result<(), StoreError> {
        let mut inner = self.inner.lock().unwrap();
        if inner.fail {
            return Err(StoreError("store unavailable".into()));
        }
        inner.stop = Some(stop.clone());
        inner.stops_recorded += 1;
        Ok(())
    }
    async fn try_charge(&self, day: &str, limit: u32) -> Result<bool, StoreError> {
        let mut inner = self.inner.lock().unwrap();
        if inner.fail {
            return Err(StoreError("store unavailable".into()));
        }
        let spent = inner.days.entry(day.to_string()).or_insert(0);
        if *spent >= limit {
            return Ok(false);
        }
        *spent += 1;
        Ok(true)
    }
    async fn spent(&self, day: &str) -> Result<u32, StoreError> {
        let inner = self.inner.lock().unwrap();
        if inner.fail {
            return Err(StoreError("store unavailable".into()));
        }
        Ok(inner.days.get(day).copied().unwrap_or(0))
    }
}
