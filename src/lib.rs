//! Account, library, cache and playback-queue logic for the Sleepy Player client.
//!
//! The desktop UI (`main.rs`) is a thin consumer of this crate. Everything
//! here is UI-agnostic and talks to Google only through documented, public
//! interfaces: OAuth 2.0 for installed apps and the YouTube Data API v3.
//!
//! Module map:
//! - [`auth`]: loopback OAuth flow with PKCE, token refresh, credential storage
//! - [`api`]: [`api::YtMusicClient`], typed access to the signed-in user's library
//! - [`models`]: plain data types shared by every layer
//! - [`config`]: Google OAuth client credentials (environment or config file)
//! - [`library`]: GUI-free controller tying sign-in, sync and cache together
//! - [`cache`]: SQLite mirror of the library for instant, offline-capable startup
//! - [`spotify`]: Spotify sign-in, library and search through the official Web API
//! - [`player`]: queue, prefetch policy and the async playback worker

pub mod api;
pub mod auth;
pub mod cache;
pub mod config;
pub mod library;
pub mod models;
pub mod player;
pub mod spotify;

#[cfg(test)]
pub(crate) mod testutil;
