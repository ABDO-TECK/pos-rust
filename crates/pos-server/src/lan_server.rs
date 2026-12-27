use std::net::SocketAddr;
use std::path::Path;

use axum::body::Body;
use axum::Router;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::Request;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use pos_runtime::LanTlsMaterial;
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tower::ServiceExt;

/// Status returned to the Tauri frontend when enabling/disabling LAN HTTPS.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanAccessStatus {
    pub enabled: bool,
    pub port: u16,
    pub protocol: &'static str,
    pub firewall_configured: bool,
    pub firewall_required: bool,
    pub error: Option<String>,
}

/// Manages an opt-in HTTPS listener serving the Axum router over `rustls`.
pub struct LanHttpsServer {
    port: u16,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl LanHttpsServer {
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Starts the LAN HTTPS server on `bind_addr` using certificates from `config_dir`.
    pub async fn start(
        bind_addr: SocketAddr,
        config_dir: &Path,
        router: Router,
    ) -> Result<Self, String> {
        let tls = LanTlsMaterial::load_or_generate(config_dir)?;
        let acceptor = tls.build_acceptor()?;
        let listener = TcpListener::bind(bind_addr)
            .await
            .map_err(|err| format!("تعذر ربط منفذ الشبكة المحلية {bind_addr}: {err}"))?;
        let port = listener
            .local_addr()
            .map_err(|err| format!("تعذر قراءة المنفذ المحلي: {err}"))?
            .port();

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else {
                            continue;
                        };
                        let acceptor = acceptor.clone();
                        let router = router.clone();
                        tokio::spawn(async move {
                            let Ok(tls_stream) = acceptor.accept(stream).await else {
                                return;
                            };
                            let io = TokioIo::new(tls_stream);
                            let service = service_fn(move |req: Request<Incoming>| {
                                let router = router.clone();
                                let axum_req = req.map(Body::new);
                                async move { router.oneshot(axum_req).await }
                            });
                            let _ = Builder::new(TokioExecutor::new())
                                .serve_connection(io, service)
                                .await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            port,
            shutdown_tx,
            task,
        })
    }

    /// Signals the listener to stop and waits briefly for cleanup.
    pub async fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_router, AppState};
    use pos_db::generate_random_hex;

    #[tokio::test]
    async fn starts_and_stops_lan_https_listener_cleanly() {
        let dir = std::env::temp_dir().join(format!("pos_lan_test_{}", generate_random_hex(6)));
        let addr: SocketAddr = "127.0.0.1:0".parse().expect("addr");
        let server = LanHttpsServer::start(addr, &dir, build_router(AppState::default()))
            .await
            .expect("start lan https");
        assert!(server.port() > 0);
        server.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
