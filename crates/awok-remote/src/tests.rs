use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, client::TlsStream};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message as Frame, client::IntoClientRequest},
};

type Client = WebSocketStream<TlsStream<TcpStream>>;
const LIMIT: Duration = Duration::from_secs(4);

struct Fixture {
    server: Server,
    host: Ipv4Addr,
    port: u16,
    code: String,
}

impl Fixture {
    fn new() -> Self {
        let server = Server::start(Ipv4Addr::LOCALHOST).unwrap();
        Self::for_host(server, Ipv4Addr::LOCALHOST)
    }

    fn for_host(server: Server, host: Ipv4Addr) -> Self {
        let uri = server.pair_uri().unwrap();
        let field = |key: &str| uri.split_once(key).unwrap().1.split('&').next().unwrap();
        assert!(uri.starts_with(&format!("awok://pair?host={host}&port=")));
        let port = field("port=").parse().unwrap();
        let code = field("code=").to_owned();
        assert!(code.len() >= 32);
        assert_eq!(field("pin="), hex(digest(&SHA256, &server.cert).as_ref()));
        Self {
            server,
            host,
            port,
            code,
        }
    }

    async fn connect(&self, origin: bool) -> Result<Client, tokio_tungstenite::tungstenite::Error> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.server.cert.clone()).unwrap();
        let config = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tcp = TcpStream::connect((self.host, self.port)).await.unwrap();
        let tls = TlsConnector::from(Arc::new(config))
            .connect(self.host.into(), tcp)
            .await
            .unwrap();
        let url = format!("wss://{}:{}/v1/events", self.host, self.port);
        let mut req = url.into_client_request().unwrap();
        if origin {
            req.headers_mut()
                .insert(header::ORIGIN, "https://example.invalid".parse().unwrap());
        }
        let (ws, _) = timeout(LIMIT, client_async(req, tls)).await.unwrap()?;
        Ok(ws)
    }

    async fn pair(&self) -> (Client, String) {
        let mut ws = self.connect(false).await.unwrap();
        write(&mut ws, json!({"type":"pair","code":self.code})).await;
        let pending = read(&mut ws).await;
        assert_eq!(pending["type"], "pending");
        let digits = self.server.pending().unwrap();
        assert_eq!(digits.len(), 6);
        assert!(pending["digits"] == digits && self.server.pair_uri().is_none());
        self.server.confirm("not-the-code", true);
        assert!(!self.server.paired() && self.server.pending().is_some());
        self.server.confirm(&digits, true);
        let paired = read(&mut ws).await;
        assert_eq!(paired["type"], "paired");
        let token = paired["token"].as_str().unwrap().to_owned();
        assert!(token.len() >= 32 && self.server.paired() && self.server.connected());
        (ws, token)
    }

    async fn request(&self) -> Request {
        timeout(LIMIT, async {
            loop {
                if let Some(req) = self.server.try_recv() {
                    return req;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }
}

async fn write(ws: &mut Client, json: Value) {
    ws.send(Frame::Text(json.to_string().into())).await.unwrap();
}

async fn read(ws: &mut Client) -> Value {
    let frame = timeout(LIMIT, ws.next()).await.unwrap().unwrap().unwrap();
    serde_json::from_slice(&frame.into_data()).unwrap()
}

async fn disconnected(ws: &mut Client) {
    let item = timeout(LIMIT, ws.next()).await.unwrap();
    assert!(matches!(
        item,
        None | Some(Err(_)) | Some(Ok(Frame::Close(_)))
    ));
}

#[test]
fn public_wildcard_and_link_local_are_not_bindable() {
    for ip in [
        "0.0.0.0",
        "169.254.0.1",
        "100.63.255.255",
        "100.128.1.1",
        "203.0.113.1",
    ] {
        let ip = ip.parse().unwrap();
        assert!(!private(ip) && Server::start(ip).is_err());
    }
    for ip in [
        "127.0.0.1",
        "10.0.0.1",
        "172.16.1.1",
        "192.168.1.1",
        "100.64.0.1",
        "100.127.1.1",
    ] {
        assert!(private(ip.parse().unwrap()));
    }
}

#[tokio::test]
async fn one_time_pairing_wakes_dispatches_reconnects_and_revokes() {
    run_pairing(Fixture::new()).await;
}

#[test]
fn tailnet_listener_refuses_lan_and_proxy_addresses() {
    for ip in [
        "127.0.0.1",
        "10.0.0.1",
        "192.168.1.6",
        "172.18.0.1",
        "100.63.255.255",
        "100.128.0.1",
    ] {
        let ip = ip.parse().unwrap();
        assert!(!tailnet_ipv4(ip));
        assert!(Server::start_tailscale(ip).is_err());
    }
}

#[tokio::test]
#[ignore = "requires AWOK_TEST_LAN_IP on a local adapter, uses no real sessions"]
async fn tls_pairing_on_selected_lan_interface() {
    let ip: Ipv4Addr = std::env::var("AWOK_TEST_LAN_IP").unwrap().parse().unwrap();
    assert!(ip.is_private(), "expected a private LAN address");
    let server = Server::start(ip).unwrap();
    run_pairing(Fixture::for_host(server, ip)).await;
}

#[tokio::test]
#[ignore = "requires a connected Tailscale network, only test traffic and no real sessions"]
async fn tls_pairing_on_local_tailscale_interface() {
    let tailscale::Status::Ready(ip) = tailscale::inspect() else {
        panic!("Tailscale is not ready");
    };
    let server = Server::start_tailscale(ip).unwrap();
    run_pairing(Fixture::for_host(server, ip)).await;
}

async fn run_pairing(f: Fixture) {
    let (wake, mut event) = mpsc::unbounded_channel();
    f.server.set_waker(Arc::new(move || {
        let _ = wake.send(());
    }));
    let (mut ws, token) = f.pair().await;
    assert!(event.try_recv().is_ok());
    while event.try_recv().is_ok() {}
    let body = json!({"type":"watch","id":"17"});
    write(&mut ws, body.clone()).await;
    timeout(LIMIT, event.recv()).await.unwrap().unwrap();
    let req = f.request().await;
    assert!(req.active() && req.body == body);
    req.reply(json!({"type":"snapshot","text":"测试 📱"}));
    assert_eq!(read(&mut ws).await["text"], "测试 📱");

    let mut replay = f.connect(false).await.unwrap();
    write(&mut replay, json!({"type":"pair","code":f.code})).await;
    assert_eq!(read(&mut replay).await["type"], "error");
    let mut other = f.connect(false).await.unwrap();
    write(&mut other, json!({"type":"auth","token":"invalid"})).await;
    assert_eq!(read(&mut other).await["type"], "error");
    assert!(f.server.connected());

    write(&mut ws, body.clone()).await;
    let stale = f.request().await;
    let mut next = f.connect(false).await.unwrap();
    write(&mut next, json!({"type":"auth","token":token})).await;
    assert_eq!(read(&mut next).await["type"], "ready");
    assert!(!stale.active());
    disconnected(&mut ws).await;
    write(&mut next, body).await;
    let pending = f.request().await;
    drop(f.server);
    assert!(!pending.active());
    disconnected(&mut next).await;
    assert!(TcpStream::connect((f.host, f.port)).await.is_err());
}

#[tokio::test]
async fn blocks_web_origins_bad_offers_and_rejected_devices() {
    let f = Fixture::new();
    let Err(tokio_tungstenite::tungstenite::Error::Http(response)) = f.connect(true).await else {
        panic!("expected origin rejection");
    };
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    for msg in [
        json!({"type":"pair","code":"bad"}),
        json!({"type":"message"}),
    ] {
        let mut ws = f.connect(false).await.unwrap();
        write(&mut ws, msg).await;
        assert_eq!(read(&mut ws).await["type"], "error");
    }
    let mut ws = f.connect(false).await.unwrap();
    write(&mut ws, json!({"type":"pair","code":f.code})).await;
    assert_eq!(read(&mut ws).await["type"], "pending");
    f.server.confirm(&f.server.pending().unwrap(), false);
    assert_eq!(read(&mut ws).await["type"], "error");
    assert!(f.server.pair_uri().is_none() && f.server.pending().is_none());
    assert!(!f.server.paired() && !f.server.connected() && f.server.try_recv().is_none());
}

#[tokio::test]
async fn refuses_expired_offers_and_oversized_frames() {
    let f = Fixture::new();
    if let Pairing::Offer { expires, .. } = &mut f.server.shared.gate.lock().unwrap().pairing {
        *expires = Instant::now();
    }
    assert!(f.server.pair_uri().is_none());
    let mut ws = f.connect(false).await.unwrap();
    write(&mut ws, json!({"type":"pair","code":f.code})).await;
    assert_eq!(read(&mut ws).await["type"], "error");
    let f = Fixture::new();
    let (mut ws, _) = f.pair().await;
    write(
        &mut ws,
        json!({"type":"message","text":"x".repeat(MAX_REQUEST)}),
    )
    .await;
    disconnected(&mut ws).await;
    assert!(f.server.try_recv().is_none());
}
