use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use pos_core::{detect_channel, APP_VERSION};
use pos_db::{generate_random_hex, PgPool};
use pos_runtime::{load_or_create_server_secret, QzSigner, RuntimePaths};
use serde::Serialize;
use serde_json::Value;

use crate::middleware::rate_limit::RateLimiter;

const PERM_CACHE_TTL: Duration = Duration::from_secs(300);
const LOG_STORE_CAPACITY: usize = 500;

/// Server security and session configuration.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub csrf_secret: String,
    pub token_lifetime_secs: i64,
    pub refresh_token_lifetime_secs: i64,
    pub secure_cookies: bool,
    pub rate_limit_enabled: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            csrf_secret: generate_random_hex(32),
            token_lifetime_secs: 3600,
            refresh_token_lifetime_secs: 2_592_000,
            secure_cookies: false,
            rate_limit_enabled: true,
        }
    }
}

impl ServerConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(secret) = std::env::var("CSRF_SECRET") {
            let trimmed = secret.trim();
            if trimmed.len() >= 32 {
                cfg.csrf_secret = trimmed.to_string();
            }
        }
        if let Ok(val) = std::env::var("TOKEN_LIFETIME") {
            if let Ok(secs) = val.trim().parse::<i64>() {
                if secs >= 60 {
                    cfg.token_lifetime_secs = secs;
                }
            }
        }
        if let Ok(val) = std::env::var("REFRESH_TOKEN_LIFETIME") {
            if let Ok(secs) = val.trim().parse::<i64>() {
                if secs >= 300 {
                    cfg.refresh_token_lifetime_secs = secs;
                }
            }
        }
        if let Ok(val) = std::env::var("SECURE_COOKIES") {
            cfg.secure_cookies = matches!(val.trim().to_ascii_lowercase().as_str(), "1" | "true");
        }
        cfg
    }

    /// Loads server configuration using a persistent per-device secret stored in `config_dir`
    /// (unless `CSRF_SECRET` is explicitly overridden in the environment).
    pub fn from_runtime(config_dir: &Path) -> Self {
        let mut cfg = Self::from_env();
        let has_env_secret = std::env::var("CSRF_SECRET")
            .map(|s| s.trim().len() >= 32)
            .unwrap_or(false);
        if !has_env_secret {
            match load_or_create_server_secret(config_dir) {
                Ok(secret) => cfg.csrf_secret = secret,
                Err(err) => {
                    tracing::warn!("Falling back to ephemeral server secret: {err}");
                }
            }
        }
        cfg
    }
}

/// Thread-safe in-memory RBAC permission cache with 5-minute TTL.
#[derive(Debug, Default)]
pub struct PermissionCache {
    entries: RwLock<HashMap<(String, String), (bool, Instant)>>,
}

impl PermissionCache {
    pub fn get(&self, role: &str, permission: &str) -> Option<bool> {
        let guard = self.entries.read().ok()?;
        let (allowed, expires_at) = guard.get(&(role.to_string(), permission.to_string()))?;
        if Instant::now() < *expires_at {
            Some(*allowed)
        } else {
            None
        }
    }

    pub fn set(&self, role: &str, permission: &str, allowed: bool) {
        if let Ok(mut guard) = self.entries.write() {
            guard.insert(
                (role.to_string(), permission.to_string()),
                (allowed, Instant::now() + PERM_CACHE_TTL),
            );
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.entries.write() {
            guard.clear();
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StoredLogEntry {
    pub id: u64,
    pub source: String,
    pub level: String,
    pub message: String,
    pub context: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Default)]
struct LogStoreInner {
    next_id: u64,
    entries: VecDeque<StoredLogEntry>,
}

/// Bounded in-memory ring buffer storing recent client & server logs.
#[derive(Debug, Clone, Default)]
pub struct LogStore {
    inner: Arc<RwLock<LogStoreInner>>,
}

impl LogStore {
    pub fn push(&self, source: &str, level: &str, message: &str, context: Value) {
        if let Ok(mut guard) = self.inner.write() {
            guard.next_id += 1;
            let entry = StoredLogEntry {
                id: guard.next_id,
                source: source.to_string(),
                level: level.to_string(),
                message: message.to_string(),
                context,
                created_at: Utc::now(),
            };
            guard.entries.push_back(entry);
            while guard.entries.len() > LOG_STORE_CAPACITY {
                guard.entries.pop_front();
            }
        }
    }

    pub fn query(
        &self,
        level_filter: Option<&str>,
        limit: usize,
        cursor: Option<u64>,
        include_all_sources: bool,
    ) -> (Vec<StoredLogEntry>, Option<u64>, bool) {
        let Ok(guard) = self.inner.read() else {
            return (Vec::new(), None, false);
        };
        let clamped_limit = limit.clamp(1, 200);
        let filtered: Vec<StoredLogEntry> = guard
            .entries
            .iter()
            .rev()
            .filter(|entry| {
                if !include_all_sources && entry.source != "client" {
                    return false;
                }
                if let Some(lvl) = level_filter {
                    if entry.level != lvl {
                        return false;
                    }
                }
                if let Some(cur) = cursor {
                    if entry.id >= cur {
                        return false;
                    }
                }
                true
            })
            .take(clamped_limit + 1)
            .cloned()
            .collect();

        let has_more = filtered.len() > clamped_limit;
        let mut items = filtered;
        if has_more {
            items.truncate(clamped_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|e| e.id)
        } else {
            None
        };
        (items, next_cursor, has_more)
    }
}

/// Shared application state injected into Axum route handlers and middleware.
#[derive(Clone)]
pub struct AppState {
    pub db: Option<PgPool>,
    pub config: Arc<ServerConfig>,
    pub rate_limiter: Arc<RateLimiter>,
    pub perm_cache: Arc<PermissionCache>,
    pub log_store: LogStore,
    pub runtime_paths: RuntimePaths,
    pub database_url: Option<String>,
    pub qz_signer: Option<Arc<QzSigner>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            db: None,
            config: Arc::new(ServerConfig::default()),
            rate_limiter: Arc::new(RateLimiter::new()),
            perm_cache: Arc::new(PermissionCache::default()),
            log_store: LogStore::default(),
            runtime_paths: RuntimePaths::resolve_default(),
            database_url: None,
            qz_signer: None,
        }
    }
}

impl AppState {
    pub fn new(db: Option<PgPool>) -> Self {
        Self {
            db,
            ..Self::default()
        }
    }

    pub fn with_db(db: PgPool, config: ServerConfig) -> Self {
        let log_store = LogStore::default();
        log_store.push(
            "server",
            "info",
            "تم تشغيل النظام وتجهيز قاعدة البيانات بنجاح",
            serde_json::json!({
                "version": APP_VERSION,
                "channel": detect_channel(APP_VERSION).as_str(),
            }),
        );
        Self {
            db: Some(db),
            config: Arc::new(config),
            log_store,
            ..Self::default()
        }
    }

    pub fn with_runtime(
        db: PgPool,
        config: ServerConfig,
        runtime_paths: RuntimePaths,
        database_url: Option<String>,
        qz_signer: Option<Arc<QzSigner>>,
    ) -> Self {
        let log_store = LogStore::default();
        log_store.push(
            "server",
            "info",
            "تم تشغيل النظام وتجهيز قاعدة البيانات بنجاح",
            serde_json::json!({
                "version": APP_VERSION,
                "channel": detect_channel(APP_VERSION).as_str(),
            }),
        );
        Self {
            db: Some(db),
            config: Arc::new(config),
            rate_limiter: Arc::new(RateLimiter::new()),
            perm_cache: Arc::new(PermissionCache::default()),
            log_store,
            runtime_paths,
            database_url,
            qz_signer,
        }
    }
}
