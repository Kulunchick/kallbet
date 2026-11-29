//! Ticket #36: research parsers and guarded HLTV historical match collector.
//!
//! Never wired into the live sidecar scheduler or the server crate. The
//! transport, User-Agent, stop rule, budget and pacing come from the shared
//! `hltv-client` crate (ticket #68); its iOS-impersonating `wreq` transport is
//! behind the optional Cargo feature `hltv-impersonate` (`default = []`).

pub mod archive;
pub mod cli;
pub mod collector;
pub mod liquipedia_maps;
pub mod parse;
pub mod rank_badges;
