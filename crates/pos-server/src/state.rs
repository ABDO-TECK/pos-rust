use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use pos_db::{generate_random_hex, PgPool};

use crate::middleware::rate_limit::RateLimiter;

const PERM_CACHE_TTL: Duration = Duration::from_secs(300);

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

/// Shared application state injected into Axum route handlers and middleware.
#[derive(Clone)]
pub struct AppState {
    pub db: Option<PgPool>,
    pub config: Arc<ServerConfig>,
    pub rate_limiter: Arc<RateLimiter>,
    pub perm_cache: Arc<PermissionCache>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            db: None,
            config: Arc::new(ServerConfig::default()),
            rate_limiter: Arc::new(RateLimiter::new()),
            perm_cache: Arc::new(PermissionCache::default()),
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
        Self {
            db: Some(db),
            config: Arc::new(config),
            rate_limiter: Arc::new(RateLimiter::new()),
            perm_cache: Arc::new(PermissionCache::default()),
        }
    }
}
