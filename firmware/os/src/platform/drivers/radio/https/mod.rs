//! HTTPS transport; update policy, staging and activation remain in the task.
use crate::formats::http::{connect_request, HttpProxy, Response, TunnelHead, Url};
use alloc::{boxed::Box, format, sync::Arc, vec, vec::Vec};
use core::cell::Cell;
use embassy_net::{tcp::TcpSocket, Stack};
use embassy_time::{with_timeout, Duration, Instant};
use embedded_io::ErrorType;
use embedded_io_async::Read;
use rustls::{
    client::UnbufferedClientConnection,
    pki_types::{ServerName, UnixTime},
    time_provider::TimeProvider,
    ClientConfig, RootCertStore,
};

static TIME: critical_section::Mutex<Cell<Option<(u64, u64)>>> =
    critical_section::Mutex::new(Cell::new(None));
const TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_HEAD_TIMEOUT: Duration = Duration::from_secs(45);
#[derive(Debug)]
struct Clock;
impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        critical_section::with(|cs| TIME.borrow(cs).get()).map(|(base, mono)| {
            UnixTime::since_unix_epoch(core::time::Duration::from_secs(
                base + Instant::now().as_secs().saturating_sub(mono),
            ))
        })
    }
}
fn entropy(out: &mut [u8]) -> Result<(), getrandom::Error> {
    let rng = esp_hal::rng::Rng::new();
    for chunk in out.chunks_mut(4) {
        chunk.copy_from_slice(&rng.random().to_le_bytes()[..chunk.len()]);
    }
    Ok(())
}
getrandom::register_custom_getrandom!(entropy);

/// Obtain wall time before certificate validation. NTP originate timestamps
/// bind replies to this request; certificate chain/name/time checks stay on.
pub async fn sync_clock(stack: Stack<'_>) -> Result<(), &'static str> {
    if critical_section::with(|cs| TIME.borrow(cs).get().is_some()) {
        return Ok(());
    }
    for host in ["time.cloudflare.com", "pool.ntp.org"] {
        let result = with_timeout(Duration::from_secs(5), async {
            let addresses = stack
                .dns_query(host, embassy_net::dns::DnsQueryType::A)
                .await
                .map_err(|_| "time DNS")?;
            let address = *addresses.first().ok_or("time address")?;
            let mut rx = [0; 512];
            let mut tx = [0; 64];
            let mut rx_meta = [embassy_net::udp::PacketMetadata::EMPTY; 1];
            let mut tx_meta = [embassy_net::udp::PacketMetadata::EMPTY; 1];
            let mut socket = embassy_net::udp::UdpSocket::new(
                stack,
                &mut rx_meta,
                &mut rx,
                &mut tx_meta,
                &mut tx,
            );
            socket.bind(0).map_err(|_| "time socket")?;
            let mut query = [0; 48];
            query[0] = 0x23;
            entropy(&mut query[40..48]).map_err(|_| "time nonce")?;
            socket
                .send_to(&query, (address, 123))
                .await
                .map_err(|_| "time send")?;
            let mut reply = [0; 512];
            let (n, peer) = socket
                .recv_from(&mut reply)
                .await
                .map_err(|_| "time receive")?;
            if n < 48
                || peer.endpoint.addr != address
                || peer.endpoint.port != 123
                || reply[0] & 7 != 4
                || reply[0] >> 6 == 3
                || !(1..=15).contains(&reply[1])
                || reply[24..32] != query[40..48]
            {
                return Err("time response");
            }
            let ntp = u32::from_be_bytes(reply[40..44].try_into().unwrap()) as u64;
            let unix = ntp.checked_sub(2_208_988_800).ok_or("time epoch")?;
            let build = env!("DANGO_BUILD_UNIX")
                .parse::<u64>()
                .map_err(|_| "build time")?;
            if unix < build.saturating_sub(86400) {
                return Err("time predates build");
            }
            critical_section::with(|cs| {
                TIME.borrow(cs).set(Some((unix, Instant::now().as_secs())))
            });
            Ok(())
        })
        .await;
        if matches!(result, Ok(Ok(()))) {
            log::info!("update: SNTP clock synchronized");
            return Ok(());
        }
    }
    Err("无法同步时间，请稍后重试")
}

pub(crate) struct Tls<'a> {
    socket: TcpSocket<'a>,
    // Each TLS step moves ownership across executors. Keep the record engine
    // at one address so the services stack carries only its pointer.
    engine: Option<Box<Engine>>,
    handshake_started: Option<Instant>,
}
mod engine;
mod session;
pub(crate) use session::TurnTls;
use {
    crate::platform::drivers::radio::https::engine::Action,
    crate::platform::drivers::radio::https::engine::Engine,
};
fn client_config(
    resumption: rustls::client::Resumption,
) -> Result<Arc<ClientConfig>, &'static str> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut config =
        ClientConfig::builder_with_details(Arc::new(engine::provider()), Arc::new(Clock))
            .with_safe_default_protocol_versions()
            .map_err(|_| "TLS versions")?
            .with_root_certificates(roots)
            .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config.resumption = resumption;
    Ok(Arc::new(config))
}
fn get_request(url: &Url) -> Vec<u8> {
    format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: dangoOS/{}\r\nAccept: application/octet-stream\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        url.path,
        url.authority(),
        env!("CARGO_PKG_VERSION")
    ).into_bytes()
}
impl<'a> Tls<'a> {
    pub(crate) fn set_idle_timeout(&mut self, timeout: Duration) {
        self.socket.set_timeout(Some(timeout));
    }

    async fn with_request(
        socket: TcpSocket<'a>,
        url: &Url,
        request: Vec<u8>,
        turn: Option<&mut TurnTls>,
    ) -> Result<Self, &'static str> {
        let setup = Instant::now();
        let name = ServerName::try_from(url.host.clone()).map_err(|_| "TLS hostname")?;
        let cached = turn.as_ref().and_then(|t| t.get(&url.host, url.port));
        let reused = cached.is_some();
        let keep = turn.is_some();
        let (engine, config) = crate::platform::runtime::executors::services::run_tls(move || {
            let config = match cached {
                Some(config) => config,
                None => client_config(if keep {
                    session::resumption(name.clone())
                } else {
                    rustls::client::Resumption::disabled()
                })?,
            };
            let connection = UnbufferedClientConnection::new(Arc::clone(&config), name)
                .map_err(|_| "TLS configuration")?;
            Ok::<_, &'static str>((Box::new(Engine::new(connection, request)), config))
        })
        .await?;
        if let Some(turn) = turn.filter(|_| !reused) {
            turn.remember(url.host.clone(), url.port, config);
        }
        log::info!("tls: setup ms={}", setup.elapsed().as_millis());
        Ok(Self {
            socket,
            engine: Some(engine),
            handshake_started: Some(Instant::now()),
        })
    }
    fn measure_handshake(&mut self) {
        if self.handshake_started.is_some() && !self.engine.as_ref().unwrap().is_handshaking() {
            let started = self.handshake_started.take().unwrap();
            log::info!(
                "tls: handshake ms={} resumed={}",
                started.elapsed().as_millis(),
                self.engine.as_ref().unwrap().resumed()
            );
        }
    }
    async fn send(socket: &mut TcpSocket<'_>, mut bytes: &[u8]) -> Result<(), &'static str> {
        while !bytes.is_empty() {
            let n = socket.write(bytes).await.map_err(|_| "HTTPS send")?;
            if n == 0 {
                return Err("HTTPS send stalled");
            }
            bytes = &bytes[n..];
        }
        Ok(())
    }
    async fn receive(&mut self) -> Result<bool, &'static str> {
        loop {
            match self.receive_poll(None).await? {
                Some(open) => return Ok(open),
                None => (),
            }
        }
    }
    // A timed poll cancels only TcpSocket::read, while all TLS state is back
    // inside self. Never select away a service-thread Engine operation and then
    // reuse the connection: that would strand its owned crypto state.
    async fn receive_poll(&mut self, wait: Option<Duration>) -> Result<Option<bool>, &'static str> {
        loop {
            let engine = self.engine.as_mut().expect("one TLS step in flight");
            let action = if engine.is_handshaking() {
                let mut engine = self.engine.take().unwrap();
                let (engine, action) =
                    crate::platform::runtime::executors::services::run_tls(move || {
                        let action = engine.step();
                        (engine, action)
                    })
                    .await;
                self.engine = Some(engine);
                action
            } else {
                // Handshake verification runs on the services thread. Once
                // established, process the bounded record buffer with the
                // socket so partial TCP arrivals do not each wait for a job.
                let _performance = crate::platform::runtime::frequency::device::performance();
                engine.step()
            };
            self.measure_handshake();
            let engine = self.engine.as_mut().unwrap();
            match action? {
                Action::Send(n) => Self::send(&mut self.socket, &engine.outgoing[..n]).await?,
                Action::Receive => {
                    if engine.used == engine.incoming.len() {
                        return Err("TLS record too large");
                    }
                    let read = self.socket.read(&mut engine.incoming[engine.used..]);
                    let n = match wait {
                        Some(wait) => match with_timeout(wait, read).await {
                            Ok(n) => n,
                            Err(_) => return Ok(None),
                        },
                        None => read.await,
                    }
                    .map_err(|error| {
                        log::debug!("https: read error={error:?} tcp={:?}", self.socket.state());
                        "HTTPS receive"
                    })?;
                    if n == 0 {
                        return Ok(Some(false));
                    }
                    engine.used += n;
                }
                Action::Continue => (),
                Action::Plain => return Ok(Some(true)),
                Action::Closed => return Ok(Some(false)),
            }
        }
    }
    pub(crate) async fn write_plain(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        // connect() retains the HTTP head until the TLS handshake can send it.
        // Finish that write before queuing the first streamed body segment.
        self.flush_pending().await?;
        self.engine.as_mut().unwrap().queue(bytes)?;
        self.flush_pending().await
    }
    async fn flush_pending(&mut self) -> Result<(), &'static str> {
        while self.engine.as_ref().unwrap().pending() {
            let mut engine = self.engine.take().unwrap();
            let (engine, action) =
                crate::platform::runtime::executors::services::run_tls(move || {
                    let action = engine.step();
                    (engine, action)
                })
                .await;
            self.engine = Some(engine);
            self.measure_handshake();
            let engine = self.engine.as_mut().unwrap();
            match action? {
                Action::Send(n) => Self::send(&mut self.socket, &engine.outgoing[..n]).await?,
                Action::Receive => {
                    if engine.used == engine.incoming.len() {
                        return Err("TLS record too large");
                    }
                    let n = self
                        .socket
                        .read(&mut engine.incoming[engine.used..])
                        .await
                        .map_err(|_| "HTTPS receive")?;
                    if n == 0 {
                        return Err("TLS closed during write");
                    }
                    engine.used += n;
                }
                Action::Closed => return Err("TLS closed during write"),
                Action::Plain | Action::Continue => (),
            }
        }
        Ok(())
    }
}
#[derive(Debug)]
pub(crate) struct Io;
impl core::fmt::Display for Io {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("HTTPS I/O")
    }
}
impl core::error::Error for Io {}
impl embedded_io::Error for Io {
    fn kind(&self) -> embedded_io::ErrorKind {
        embedded_io::ErrorKind::Other
    }
}
impl ErrorType for Tls<'_> {
    type Error = Io;
}
impl Read for Tls<'_> {
    async fn read(&mut self, out: &mut [u8]) -> Result<usize, Io> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.engine.as_ref().unwrap().position == self.engine.as_ref().unwrap().plain.len() {
            let engine = self.engine.as_mut().unwrap();
            engine.plain.clear();
            engine.position = 0;
            if !self.receive().await.map_err(|error| {
                log::warn!("update HTTPS: {error}");
                Io
            })? {
                return Ok(0);
            }
        }
        let engine = self.engine.as_mut().unwrap();
        let n = out.len().min(engine.plain.len() - engine.position);
        out[..n].copy_from_slice(&engine.plain[engine.position..engine.position + n]);
        engine.position += n;
        Ok(n)
    }
}

/// Authenticated HTTP/1.1 stream. The caller retains socket buffers for the
/// connection's lifetime. Redirect policy belongs to that caller.
pub(crate) async fn connect<'a>(
    stack: Stack<'a>,
    url: &Url,
    proxy: Option<HttpProxy>,
    rx: &'a mut [u8],
    tx: &'a mut [u8],
    request: Vec<u8>,
    turn: Option<&mut TurnTls>,
) -> Result<Tls<'a>, &'static str> {
    let (address, port) = if let Some(proxy) = proxy {
        (
            embassy_net::IpAddress::Ipv4(embassy_net::Ipv4Address::from(proxy.ip)),
            proxy.port,
        )
    } else {
        let addresses = with_timeout(
            Duration::from_secs(10),
            stack.dns_query(&url.host, embassy_net::dns::DnsQueryType::A),
        )
        .await
        .map_err(|_| "DNS timeout")?
        .map_err(|_| "DNS failed")?;
        (*addresses.first().ok_or("no IPv4 address")?, url.port)
    };
    let mut socket = TcpSocket::new(stack, rx, tx);
    socket.set_timeout(Some(TCP_IDLE_TIMEOUT));
    with_timeout(Duration::from_secs(15), socket.connect((address, port)))
        .await
        .map_err(|_| {
            if proxy.is_some() {
                "连接代理超时，请检查地址、端口和局域网访问"
            } else {
                "TCP timeout"
            }
        })?
        .map_err(|_| {
            if proxy.is_some() {
                "无法连接代理，请检查地址、端口和局域网访问"
            } else {
                "TCP connect"
            }
        })?;
    if proxy.is_some() {
        with_timeout(Duration::from_secs(20), async {
            Tls::send(&mut socket, connect_request(url).as_bytes()).await?;
            let mut head = TunnelHead::default();
            let mut byte = [0];
            loop {
                if socket
                    .read(&mut byte)
                    .await
                    .map_err(|_| "代理连接读取失败")?
                    == 0
                {
                    return Err("代理提前关闭连接");
                }
                if head.push(byte[0])? {
                    return Ok(());
                }
            }
        })
        .await
        .map_err(|_| "代理响应超时")??;
    }
    Tls::with_request(socket, url, request, turn).await
}

pub async fn get(
    stack: Stack<'_>,
    url: &Url,
    proxy: Option<HttpProxy>,
    limit: u32,
    expected: Option<u32>,
    mut consume: impl AsyncFnMut(Vec<u8>, usize) -> Result<Vec<u8>, &'static str>,
) -> Result<u32, &'static str> {
    let mut url = url.clone();
    for _ in 0..6 {
        let mut rx = vec![0; 4096];
        let mut tx = vec![0; 2048];
        let mut tls = connect(
            stack,
            &url,
            proxy,
            &mut rx,
            &mut tx,
            get_request(&url),
            None,
        )
        .await?;
        // The first read also drives certificate verification. During A2DP this
        // can exceed the ordinary socket idle timeout before we send the GET.
        tls.set_idle_timeout(UPDATE_HEAD_TIMEOUT);
        let mut response = Response::new(tls);
        let head = with_timeout(UPDATE_HEAD_TIMEOUT, response.head())
            .await
            .map_err(|_| "HTTPS header timeout")??;
        response.reader_mut().set_idle_timeout(TCP_IDLE_TIMEOUT);
        if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
            url = url.redirect(head.location.as_deref().ok_or("missing HTTPS redirect")?)?;
            continue;
        }
        if head.status != 200 {
            return Err("更新源暂时不可用，请稍后重试");
        }
        if head.length.is_some_and(|n| n > u64::from(limit))
            || expected
                .zip(head.length)
                .is_some_and(|(a, b)| u64::from(a) != b)
        {
            return Err("download length mismatch");
        }
        let mut buffer = vec![0; 4096];
        let mut total = 0u32;
        loop {
            let n = with_timeout(Duration::from_secs(20), response.read(&mut buffer))
                .await
                .map_err(|_| "download stalled")??;
            if n == 0 {
                break;
            }
            total = total
                .checked_add(n as u32)
                .filter(|n| *n <= limit)
                .ok_or("download too large")?;
            buffer = consume(buffer, n).await?;
            embassy_futures::yield_now().await;
        }
        if expected.is_some_and(|n| n != total) {
            return Err("download truncated");
        }
        return Ok(total);
    }
    Err("too many HTTPS redirects")
}
