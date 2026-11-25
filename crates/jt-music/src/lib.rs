pub mod command;
pub mod models;
pub mod soundcloud;

use std::collections::HashMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub struct HttpClient {
    allowed_hosts: Vec<String>,
}
impl HttpClient {
    pub fn new(allowed_hosts: Vec<String>) -> Self {
        Self { allowed_hosts }
    }
    pub fn allowed_hosts(&self) -> &[String] {
        &self.allowed_hosts
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration: i64,
    pub thumbnail: Option<String>,
    pub source: String,
    pub source_url: Option<String>,
    pub plays: i64,
    pub likes: i64,
    pub preview_url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Pending {
    pub provider_name: String,
    pub tracks: Vec<Track>,
    pub query: String,
    pub page: i64,
    pub quality: Option<i64>,
}

#[derive(Error, Debug)]
pub enum MusicError {
    #[error("No results")]
    NoResults,
    #[error("Not available: {0}")]
    NotAvailable(String),
    #[error("Need credentials")]
    NeedCredentials,
    #[error("Privacy blocked")]
    PrivacyBlocked,
    #[error("Provider not found: {0}")]
    ProviderNotFound(String),
    #[error("Network error: {0}")]
    NetworkError(String),
    #[error("Parse error: {0}")]
    ParseError(String),
}

pub struct MusicEngine {
    http: HttpClient,
    client: reqwest::Client,
    pending_cache: HashMap<String, Pending>,
    resolve_cache: HashMap<String, String>,
}

impl MusicEngine {
    pub fn new(allowed_hosts: Vec<String>) -> Self {
        Self {
            http: HttpClient::new(allowed_hosts),
            client: reqwest::Client::new(),
            pending_cache: HashMap::new(),
            resolve_cache: HashMap::new(),
        }
    }

    pub fn with_client(allowed_hosts: Vec<String>, client: reqwest::Client) -> Self {
        Self {
            http: HttpClient::new(allowed_hosts),
            client,
            pending_cache: HashMap::new(),
            resolve_cache: HashMap::new(),
        }
    }

    fn check_provider(&self, provider: &str) -> Result<(), MusicError> {
        // Hiện chỉ có SoundCloud, alias "scl" như bản JS (PROVIDER_ALIASES).
        let name = match provider {
            "scl" | "soundcloud" => "scl",
            other => {
                return Err(MusicError::ProviderNotFound(other.to_string()));
            }
        };
        let _ = name;
        Ok(())
    }

    pub async fn search(
        &mut self,
        provider: &str,
        query: &str,
        limit: Option<i64>,
    ) -> Result<Vec<Track>, MusicError> {
        self.check_provider(provider)?;
        if query.trim().is_empty() {
            return Err(MusicError::NoResults);
        }
        // Privacy guard: nếu admin đã cấu hình allowed_hosts thì chỉ cho
        // phép gọi host SoundCloud. Danh sách rỗng = không chặn (giữ hành vi
        // cũ của bot khi chưa cấu hình privacy.allowed_hosts).
        let hosts = self.http.allowed_hosts();
        if !hosts.is_empty()
            && !hosts.iter().any(|h| {
                h.contains("soundcloud.com") || h.contains("sndcdn.com")
            })
        {
            return Err(MusicError::PrivacyBlocked);
        }
        let tracks = soundcloud::search(&self.client, query, limit).await?;
        if tracks.is_empty() {
            return Err(MusicError::NoResults);
        }
        Ok(tracks)
    }

    pub async fn resolve(
        &mut self,
        provider: &str,
        track: &Track,
    ) -> Result<String, MusicError> {
        self.check_provider(provider)?;
        if track.id.trim().is_empty() {
            return Err(MusicError::NoResults);
        }
        let cache_key = format!("{provider}|{}", track.id);
        if let Some(url) = self.resolve_cache.get(&cache_key) {
            return Ok(url.clone());
        }
        let url = soundcloud::resolve(&self.client, track).await?;
        self.resolve_cache.insert(cache_key, url.clone());
        Ok(url)
    }

    pub fn set_pending(
        &mut self,
        key: &str,
        provider: &str,
        tracks: Vec<Track>,
        query: &str,
        page: i64,
    ) {
        self.pending_cache.insert(
            key.to_string(),
            Pending {
                provider_name: provider.to_string(),
                tracks,
                query: query.to_string(),
                page,
                quality: None,
            },
        );
    }
    pub fn get_pending(&self, key: &str) -> Option<&Pending> {
        self.pending_cache.get(key)
    }
    pub fn clear_pending(&mut self, key: &str) {
        self.pending_cache.remove(key);
    }
    pub fn pick_key(&self, thread_id: &str, user_id: &str) -> String {
        format!("{}:{}", thread_id, user_id)
    }

    pub async fn download_to_file(
        &self,
        stream_url: &str,
        extension: &str,
        fallback_url: &str,
        quality: Option<i64>,
    ) -> Result<String, MusicError> {
        soundcloud::download_to_file(
            &self.client,
            stream_url,
            extension,
            fallback_url,
            quality,
        )
        .await
    }
}
