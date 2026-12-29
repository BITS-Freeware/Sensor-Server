// SPDX-License-Identifier: MIT OR Apache-2.0
//! Carries requests and answers: HTTP/1.1 inside TLS 1.3 for apps, and without it for devices that lack it.
//!
//! A server that anyone on the network can reach has to survive them. A peer that goes quiet is dropped at a deadline,
//! whether it stalls in the handshake, in a request, or in reading the answer, and one peer can't hold every connection.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use socket2::{Domain, Socket, Type};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;

use crate::api::{self, Answer, Request};
use crate::devices;
use crate::home;
use crate::store::{self, Store};
use crate::when;

/// For the handshake, for each request with its body, and for a connection that asks nothing.
const PATIENCE: Duration = Duration::from_secs(10);
/// The longest that one connection lasts. An app opens another.
const CONNECTION_LIFE: Duration = Duration::from_secs(300);
const MOST_CONNECTIONS: usize = 256;
const MOST_FROM_ONE: usize = 32;

/// The server's own certificate and its key. An app trusts it by its hash alone.
pub struct Identity {
    certificate: Vec<u8>,
    key: Vec<u8>,
}

impl Identity {
    /// The one in the store, made when it is first asked for. Losing it means that every app pairs again.
    pub fn of(store: &mut Store) -> store::Result<Identity> {
        // Kept as one value, so that a certificate can never stand beside another one's key.
        let both: Vec<u8> = store.made_once("certificate_and_key", || {
            let Identity { certificate, key } = Identity::new();
            [&(certificate.len() as u32).to_be_bytes()[..], &certificate, &key].concat()
        })?;
        let (length, rest) = both.split_at(4);
        let length = u32::from_be_bytes(length.try_into().expect("4 bytes")) as usize;
        Ok(Identity { certificate: rest[..length].to_vec(), key: rest[length..].to_vec() })
    }

    fn new() -> Identity {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a new key");
        let mut details = rcgen::CertificateParams::default();
        details.distinguished_name = rcgen::DistinguishedName::new();
        details.distinguished_name.push(rcgen::DnType::CommonName, "home-sensors"); // the machine's name stays private
        let certificate = details.self_signed(&key).expect("a certificate for it");
        Identity { certificate: certificate.der().to_vec(), key: key.serialize_der() }
    }

    pub fn sha256(&self) -> [u8; 32] {
        store::sha256(&self.certificate)
    }

    fn tls(self) -> Result<TlsAcceptor, rustls::Error> {
        let mut provider = default_provider();
        // The hybrid first: what is recorded today stays closed to a future quantum computer.
        provider.kx_groups = vec![kx_group::X25519MLKEM768, kx_group::X25519];
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(self.certificate)], PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.key)))?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

/// Listen on every address of this machine. `serve` decides whom to answer.
pub fn listen(port: u16) -> io::Result<TcpListener> {
    let bind = |domain, address: IpAddr| {
        let socket = Socket::new(domain, Type::STREAM, None)?;
        if domain == Domain::IPV6 {
            socket.set_only_v6(false)?;
        }
        socket.set_reuse_address(true)?;
        socket.bind(&SocketAddr::new(address, port).into())?;
        socket.listen(128)?;
        socket.set_nonblocking(true)?;
        TcpListener::from_std(socket.into())
    };
    // A machine without IPv6 has only the second.
    bind(Domain::IPV6, Ipv6Addr::UNSPECIFIED.into()).or_else(|error| match error.kind() {
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied => Err(error),
        _ => bind(Domain::IPV4, Ipv4Addr::UNSPECIFIED.into()),
    })
}

/// Who comes in where.
#[derive(Clone)]
enum Door {
    Apps(TlsAcceptor),
    /// Most sensors for the home know nothing of TLS. They can only add readings, and learn nothing here.
    Devices,
}

/// Answer apps until the program ends.
pub async fn serve(listener: TcpListener, store: Arc<Mutex<Store>>) -> Result<Infallible, Box<dyn std::error::Error>> {
    let tls = Identity::of(&mut lock(&store))?.tls()?;
    welcome(listener, store, Door::Apps(tls)).await
}

/// Take readings from devices until the program ends.
pub async fn serve_devices(listener: TcpListener, store: Arc<Mutex<Store>>) -> Result<Infallible, Box<dyn std::error::Error>> {
    welcome(listener, store, Door::Devices).await
}

async fn welcome(listener: TcpListener, store: Arc<Mutex<Store>>, door: Door) -> Result<Infallible, Box<dyn std::error::Error>> {
    let slots = Arc::new(Semaphore::new(MOST_CONNECTIONS));
    let peers = Peers::default();
    loop {
        let slot = slots.clone().acquire_owned().await?;
        let (stream, from) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                eprintln!("sensor-server: a connection failed: {error}");
                tokio::time::sleep(Duration::from_millis(200)).await; // out of files, most likely, until some close
                continue;
            }
        };
        let address = from.ip().to_canonical();
        // Dropping the stream closes it, and nothing has been sent.
        let Some(place) = peers.take(address) else { continue };
        let (door, store) = (door.clone(), store.clone());
        tokio::spawn(async move {
            let _held = (slot, place);
            if is_welcome(address, &door, store.clone()).await {
                let _ = tokio::time::timeout(CONNECTION_LIFE, converse(stream, door, store)).await;
            }
        });
    }
}

async fn is_welcome(address: IpAddr, door: &Door, store: Arc<Mutex<Store>>) -> bool {
    let for_apps = matches!(door, Door::Apps(_)); // no setting opens the other door to strangers
    let asked =
        move || address.is_ipv6() && home::at_home(address, &home::own_networks()) || for_apps && lock(&store).outside().unwrap_or(false);
    home::at_home(address, &[]) || tokio::task::spawn_blocking(asked).await.unwrap_or(false)
}

/// A panic elsewhere leaves the store whole, because SQLite rolls back what wasn't finished.
pub fn lock(store: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn converse(stream: TcpStream, door: Door, store: Arc<Mutex<Store>>) {
    match door {
        Door::Apps(tls) => {
            if let Ok(Ok(stream)) = tokio::time::timeout(PATIENCE, tls.accept(stream)).await {
                talk(stream, api::answer, api::MOST_BODY, store).await;
            }
        }
        Door::Devices => talk(stream, devices::answer, devices::MOST_BODY, store).await,
    }
}

type Answering = fn(&mut Store, &Request<'_>, when::Millis) -> Answer;

async fn talk(stream: impl AsyncRead + AsyncWrite + Unpin, answering: Answering, most: usize, store: Arc<Mutex<Store>>) {
    let service = service_fn(move |request| respond(request, answering, most, store.clone()));
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(PATIENCE)
        .max_buf_size(16 * 1024)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

async fn respond(
    request: hyper::Request<Incoming>,
    answering: Answering,
    most: usize,
    store: Arc<Mutex<Store>>,
) -> Result<hyper::Response<Full<Bytes>>, io::Error> {
    let (head, body) = request.into_parts();
    let body = tokio::time::timeout(PATIENCE, Limited::new(body, most).collect()).await?;
    let body = match body {
        Ok(body) => Some(body.to_bytes()),
        Err(error) if error.is::<http_body_util::LengthLimitError>() => None,
        Err(error) => return Err(io::Error::other(error)),
    };
    let too_long = body.is_none();
    // The database may wait for the disk, so it has threads of its own.
    let answer = tokio::task::spawn_blocking(move || {
        let token = head.headers.get(AUTHORIZATION).and_then(|value| value.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
        let request = Request {
            method: head.method.as_str(),
            path: head.uri.path(),
            query: head.uri.query().unwrap_or_default(),
            token,
            body: body.as_deref(),
        };
        answering(&mut lock(&store), &request, when::now())
    })
    .await
    .map_err(io::Error::other)?;
    let text = answer.message.map(|message| message.to_string()).unwrap_or_default();
    let has_text = !text.is_empty();
    let mut response = hyper::Response::new(Full::new(Bytes::from(text)));
    *response.status_mut() = hyper::StatusCode::from_u16(answer.status).map_err(io::Error::other)?;
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if has_text {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    if answer.status == 503 {
        headers.insert(RETRY_AFTER, HeaderValue::from_static("10"));
    }
    if too_long {
        headers.insert(CONNECTION, HeaderValue::from_static("close"));
    }
    Ok(response)
}

/// How many connections each peer holds.
#[derive(Clone, Default)]
struct Peers(Arc<Mutex<HashMap<IpAddr, usize>>>);

struct Place(Peers, IpAddr);

impl Peers {
    /// A place for one more, or `None` if this peer has its share.
    fn take(&self, address: IpAddr) -> Option<Place> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = held.entry(address).or_insert(0);
        (*count < MOST_FROM_ONE).then(|| {
            *count += 1;
            Place(self.clone(), address)
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut held = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = held.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                held.remove(&self.1);
            }
        }
    }
}
