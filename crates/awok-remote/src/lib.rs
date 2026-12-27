//! Private, ephemeral AWok mobile endpoint.
//!
//! Each server owns one short-lived pairing offer, one device authorization and
//! one live connection. Dropping it invalidates all three. The network thread
//! never reads terminal state or injects keystrokes directly.

pub mod tailscale;

use std::{
    io,
    net::{Ipv4Addr, TcpListener as StdListener},
    sync::{Arc, Mutex, OnceLock, Weak},
    thread,
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    time::{sleep, timeout},
};
use tokio_rustls::{TlsAcceptor, rustls};

const OFFER_LIFETIME: Duration = Duration::from_secs(300);
const AUTH_TIMEOUT: Duration = Duration::from_secs(8);
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REQUEST: usize = 24 * 1024;

/// Only authenticated requests cross the boundary into the desktop event loop.
pub struct Request {
    pub body: Value,
    lease: Weak<oneshot::Sender<()>>,
    expires: Instant,
    response: oneshot::Sender<Value>,
}

impl Request {
    pub fn active(&self) -> bool {
        self.lease.strong_count() != 0
            && Instant::now() < self.expires
            && !self.response.is_closed()
    }

    pub fn reply(self, value: Value) {
        let _ = self.response.send(value);
    }
}

enum Pairing {
    Offer {
        uri: String,
        code: String,
        expires: Instant,
    },
    Pending {
        digits: String,
        confirm: Option<oneshot::Sender<bool>>,
    },
    Authorized {
        token: String,
    },
    Spent,
}

struct Gate {
    pairing: Pairing,
    // Replacing this sender ends the previous socket even after a network
    // handoff where neither peer observed a TCP close.
    live: Option<Arc<oneshot::Sender<()>>>,
}

struct Shared {
    gate: Mutex<Gate>,
    requests: mpsc::Sender<Request>,
    waker: OnceLock<Arc<dyn Fn() + Send + Sync>>,
}

impl Shared {
    fn wake(&self) {
        if let Some(wake) = self.waker.get() {
            wake();
        }
    }
}

pub struct Server {
    shared: Arc<Shared>,
    requests: Mutex<mpsc::Receiver<Request>>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
    #[cfg(test)]
    cert: rustls::pki_types::CertificateDer<'static>,
}

impl Server {
    /// Limit an explicitly selected tailnet endpoint to tailnet IPv4 peers.
    pub fn start_tailscale(ip: Ipv4Addr) -> Result<Self, String> {
        if !tailnet_ipv4(ip) {
            return Err("需要 Tailscale IPv4 地址".into());
        }
        Self::bind(ip, true).map_err(|err| format!("Tailscale 连接启动失败：{err}"))
    }

    pub fn start(ip: Ipv4Addr) -> Result<Self, String> {
        if !private(ip) {
            return Err("请选择本机的局域网或私有组网地址".into());
        }
        Self::bind(ip, false).map_err(|err| format!("远程连接启动失败：{err}"))
    }

    fn bind(ip: Ipv4Addr, tailnet_only: bool) -> io::Result<Self> {
        let listener = StdListener::bind((ip, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (tls, cert) = identity(ip)?;
        let pin = hex(digest(&SHA256, &cert).as_ref());
        let code = hex(&random::<16>()?);
        let uri = format!("awok://pair?host={ip}&port={port}&pin={pin}&code={code}");
        let expires = Instant::now() + OFFER_LIFETIME;
        let (tx, requests) = mpsc::channel(2);
        let shared = Arc::new(Shared {
            gate: Mutex::new(Gate {
                pairing: Pairing::Offer { uri, code, expires },
                live: None,
            }),
            requests: tx,
            waker: OnceLock::new(),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let listener = {
            let _guard = runtime.enter();
            TcpListener::from_std(listener)?
        };
        let (stop, stopped) = oneshot::channel();
        let state = shared.clone();
        let thread = thread::Builder::new()
            .name("awok-mobile".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let expiry_state = state.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep_until(expires.into()).await;
                        if let Ok(mut gate) = expiry_state.gate.lock()
                            && matches!(gate.pairing, Pairing::Offer { .. })
                        {
                            gate.pairing = Pairing::Spent;
                            drop(gate);
                            expiry_state.wake();
                        }
                    });
                    tokio::select! {
                        biased;
                        _ = stopped => {}
                        _ = listen(listener, tls, state, tailnet_only) => {}
                    }
                });
                // This runtime only owns this endpoint; dropping it cancels all
                // pending handshakes, open sockets and unanswered requests.
            })?;
        Ok(Self {
            shared,
            requests: Mutex::new(requests),
            stop: Some(stop),
            thread: Some(thread),
            #[cfg(test)]
            cert,
        })
    }

    /// Install one non-blocking event-loop wakeup immediately after starting.
    pub fn set_waker(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.shared.waker.set(wake);
    }

    /// Contains a secret. Render privately, never write to a log or a file.
    pub fn pair_uri(&self) -> Option<String> {
        let gate = self.shared.gate.lock().ok()?;
        match &gate.pairing {
            Pairing::Offer { uri, expires, .. } if Instant::now() < *expires => Some(uri.clone()),
            _ => None,
        }
    }

    pub fn pending(&self) -> Option<String> {
        let gate = self.shared.gate.lock().ok()?;
        match &gate.pairing {
            Pairing::Pending {
                digits,
                confirm: Some(_),
            } => Some(digits.clone()),
            _ => None,
        }
    }

    pub fn confirm(&self, digits: &str, allow: bool) {
        if let Ok(mut gate) = self.shared.gate.lock()
            && let Pairing::Pending {
                digits: current,
                confirm,
            } = &mut gate.pairing
            && current == digits
            && let Some(tx) = confirm.take()
        {
            let _ = tx.send(allow);
        }
    }

    pub fn paired(&self) -> bool {
        self.shared
            .gate
            .lock()
            .is_ok_and(|gate| matches!(gate.pairing, Pairing::Authorized { .. }))
    }

    pub fn connected(&self) -> bool {
        self.shared
            .gate
            .lock()
            .is_ok_and(|gate| gate.live.as_ref().is_some_and(|tx| !tx.is_closed()))
    }

    pub fn try_recv(&self) -> Option<Request> {
        let mut rx = self.requests.lock().ok()?;
        while let Ok(request) = rx.try_recv() {
            if request.active() {
                return Some(request);
            }
        }
        None
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn private(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || tailnet_ipv4(ip)
}

fn tailnet_ipv4(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [100, 64..=127, _, _])
}

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("随机数生成失败"))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[expect(
    deprecated,
    reason = "rustls 0.23 flags ring for lacking post-quantum support; use the existing MSVC-compatible provider for short-lived mobile connections"
)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    rustls::crypto::ring::default_provider().into()
}

fn identity(ip: Ipv4Addr) -> io::Result<(TlsAcceptor, rustls::pki_types::CertificateDer<'static>)> {
    let mut params =
        rcgen::CertificateParams::new(vec![ip.to_string()]).map_err(io::Error::other)?;
    let now = OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::minutes(5);
    params.not_after = now + time::Duration::days(1);
    let key = rcgen::KeyPair::generate().map_err(io::Error::other)?;
    let cert = params.self_signed(&key).map_err(io::Error::other)?;
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
    let config = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key.into())
        .map_err(io::Error::other)?;
    Ok((TlsAcceptor::from(Arc::new(config)), cert.der().clone()))
}

struct Connection {
    shared: Arc<Shared>,
    _permit: OwnedSemaphorePermit,
}

async fn listen(listener: TcpListener, tls: TlsAcceptor, shared: Arc<Shared>, tailnet_only: bool) {
    let permits = Arc::new(Semaphore::new(8));
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            sleep(Duration::from_millis(200)).await;
            continue;
        };
        let std::net::IpAddr::V4(ip) = peer.ip() else {
            continue;
        };
        if !private(ip) || (tailnet_only && !tailnet_ipv4(ip)) {
            continue;
        }
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            continue;
        };
        let conn = Arc::new(Connection {
            shared: shared.clone(),
            _permit: permit,
        });
        let tls = tls.clone();
        tokio::spawn(async move {
            let handshake = async move {
                let Ok(stream) = tls.accept(stream).await else {
                    return;
                };
                let app = Router::new()
                    .route("/v1/events", get(upgrade))
                    .with_state(conn);
                let _ = hyper::server::conn::http1::Builder::new()
                    .max_buf_size(16 * 1024)
                    .keep_alive(false)
                    .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
                    .with_upgrades()
                    .await;
            };
            let _ = timeout(AUTH_TIMEOUT, handshake).await;
        });
        sleep(Duration::from_millis(50)).await;
    }
}

async fn upgrade(
    State(conn): State<Arc<Connection>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.max_frame_size(MAX_REQUEST)
        .max_message_size(MAX_REQUEST)
        .read_buffer_size(4096)
        .on_upgrade(move |socket| session(socket, conn))
}

async fn send(ws: &mut WebSocket, body: Value) -> bool {
    matches!(
        timeout(
            AUTH_TIMEOUT,
            ws.send(Message::Text(body.to_string().into()))
        )
        .await,
        Ok(Ok(()))
    )
}

async fn receive(ws: &mut WebSocket) -> Option<Value> {
    loop {
        match ws.recv().await?.ok()? {
            Message::Text(text) => return serde_json::from_str(&text).ok(),
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return None,
        }
    }
}

async fn session(mut ws: WebSocket, conn: Arc<Connection>) {
    let shared = &conn.shared;
    let Some(reply) = authorize(&mut ws, shared).await else {
        send(&mut ws, json!({"type":"error","message":"配对已过期、被拒绝或设备未授权，请在电脑上重新开启连接"})).await;
        return;
    };
    let (sender, canceled) = oneshot::channel();
    let live = Arc::new(sender);
    let lease = Arc::downgrade(&live);
    // The gate alone owns the lease: on reconnect even a request already
    // queued on the desktop is stale before the new 'ready' response.
    if let Ok(mut gate) = shared.gate.lock() {
        gate.live = Some(live);
    } else {
        return;
    }
    shared.wake();
    tokio::select! {
        biased;
        _ = canceled => {}
        _ = async {
            if send(&mut ws, reply).await {
                dispatch(&mut ws, shared, lease).await;
            }
        } => {}
    }
    shared.wake();
}

async fn authorize(ws: &mut WebSocket, shared: &Shared) -> Option<Value> {
    let first = timeout(AUTH_TIMEOUT, receive(ws)).await.ok()??;
    let reply = match first.get("type")?.as_str()? {
        "auth" => {
            let token = first.get("token")?.as_str()?;
            let gate = shared.gate.lock().ok()?;
            let Pairing::Authorized { token: expected } = &gate.pairing else {
                return None;
            };
            if !bool::from(expected.as_bytes().ct_eq(token.as_bytes())) {
                return None;
            }
            json!({"type":"ready"})
        }
        "pair" => {
            let code = first.get("code")?.as_str()?;
            let digits = format!("{:06}", u32::from_be_bytes(random().ok()?) % 1_000_000);
            let (tx, rx) = oneshot::channel();
            let expires = {
                let mut gate = shared.gate.lock().ok()?;
                let Pairing::Offer {
                    code: expected,
                    expires,
                    ..
                } = &gate.pairing
                else {
                    return None;
                };
                if Instant::now() >= *expires
                    || !bool::from(expected.as_bytes().ct_eq(code.as_bytes()))
                {
                    return None;
                }
                let expires = *expires;
                gate.pairing = Pairing::Pending {
                    digits: digits.clone(),
                    confirm: Some(tx),
                };
                expires
            };
            shared.wake();
            let remaining = expires
                .saturating_duration_since(Instant::now())
                .min(IDLE_TIMEOUT);
            let approved = timeout(remaining, async {
                if !send(ws, json!({"type":"pending","digits":digits})).await {
                    return false;
                }
                tokio::select! {
                    allow = rx => allow.unwrap_or(false),
                    _ = receive(ws) => false,
                }
            })
            .await
            .unwrap_or(false);
            let mut gate = shared.gate.lock().ok()?;
            gate.pairing = Pairing::Spent;
            if !approved || Instant::now() >= expires {
                drop(gate);
                shared.wake();
                return None;
            }
            let token = hex(&random::<32>().ok()?);
            gate.pairing = Pairing::Authorized {
                token: token.clone(),
            };
            json!({"type":"paired","token":token})
        }
        _ => return None,
    };
    Some(reply)
}

async fn dispatch(ws: &mut WebSocket, shared: &Shared, lease: Weak<oneshot::Sender<()>>) {
    while let Ok(Some(body)) = timeout(IDLE_TIMEOUT, receive(ws)).await {
        let (response, rx) = oneshot::channel();
        let request = Request {
            body,
            lease: lease.clone(),
            expires: Instant::now() + REPLY_TIMEOUT,
            response,
        };
        if shared.requests.try_send(request).is_err() {
            break;
        }
        shared.wake();
        let value = tokio::select! {
            biased;
            // Early disconnect or pipelining cancels the unhandled request.
            _ = receive(ws) => break,
            reply = timeout(REPLY_TIMEOUT, rx) => match reply {
                Ok(Ok(value)) => value,
                _ => break,
            }
        };
        if !send(ws, value).await {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests;
