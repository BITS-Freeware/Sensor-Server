// SPDX-License-Identifier: MIT OR Apache-2.0
//! The whole server over a real connection.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, NamedGroup, SignatureScheme, StreamOwned};
use sensor_server::devices;
use sensor_server::network::{Identity, listen, lock, serve, serve_devices};
use sensor_server::store::{Store, sha256};
use sensor_server::when;

/// Trusts one certificate by its hash, as an app does.
#[derive(Debug)]
struct Pinned([u8; 32], CryptoProvider);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        given: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if sha256(given) == self.0 { Ok(ServerCertVerified::assertion()) } else { Err(rustls::Error::General("another server".into())) }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        unreachable!("TLS 1.3 only")
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificate, signature, &self.1.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

struct Running {
    address: SocketAddr,
    certificate: [u8; 32],
    store: Arc<Mutex<Store>>,
}

/// A server on a port of its own, until the test ends.
fn start() -> Running {
    let mut store = Store::in_memory().unwrap();
    let certificate = Identity::of(&mut store).unwrap().sha256();
    let store = Arc::new(Mutex::new(store));
    let (tell, told) = std::sync::mpsc::channel();
    let its = store.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let listener = listen(0).unwrap();
            tell.send(listener.local_addr().unwrap().port()).unwrap();
            serve(listener, its).await.unwrap()
        })
    });
    Running { address: (Ipv4Addr::LOCALHOST, told.recv().unwrap()).into(), certificate, store }
}

impl Running {
    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(self.address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        stream
    }

    fn tls(&self, trusts: [u8; 32], groups: Vec<&'static dyn SupportedKxGroup>) -> StreamOwned<ClientConnection, TcpStream> {
        let provider = CryptoProvider { kx_groups: groups, ..aws_lc_rs::default_provider() };
        let config = ClientConfig::builder_with_provider(Arc::new(provider.clone()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned(trusts, provider)))
            .with_no_client_auth();
        let client = ClientConnection::new(Arc::new(config), "home-sensors".try_into().unwrap()).unwrap();
        StreamOwned::new(client, self.connect())
    }

    /// The whole answer to one request, as text.
    fn ask(&self, request: &str) -> String {
        let mut stream = self.tls(self.certificate, vec![aws_lc_rs::kx_group::X25519MLKEM768]);
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }
}

fn post(path: &str, body: &str) -> String {
    format!("POST {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len())
}

#[test]
fn an_app_pairs_reads_and_leaves() {
    let server = start();
    lock(&server.store).show_secret("7KQ2M9XA", when::now()).unwrap();
    let paired = server.ask(&post("/v1/pair", r#"{"format":"pair","version":"0.1","secret":"7KQ2M9XA","client":"Kitchen tablet"}"#));
    assert!(paired.starts_with("HTTP/1.1 200 OK\r\n"), "{paired}");
    let token = paired.split(r#""token":""#).nth(1).unwrap().split('"').next().unwrap();
    let with_token = |method, path| {
        server.ask(&format!("{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\r\n"))
    };
    let sensors = with_token("GET", "/v1/sensors");
    let (head, body) = sensors.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("cache-control: no-store") && head.contains("content-type: application/json"), "{head}");
    assert!(!head.to_lowercase().contains("access-control"), "no web page may read an answer: {head}");
    assert!(body.contains(r#""sensors":{}"#), "{body}");
    assert!(with_token("DELETE", "/v1/pair").starts_with("HTTP/1.1 204 No Content\r\n"));
    assert!(with_token("GET", "/v1/sensors").starts_with("HTTP/1.1 401 Unauthorized\r\n"));
}

#[test]
fn the_hybrid_key_exchange_comes_first_and_a_plain_one_works() {
    let server = start();
    use aws_lc_rs::kx_group::{X25519, X25519MLKEM768};
    for (offered, chosen) in [(vec![X25519, X25519MLKEM768], NamedGroup::X25519MLKEM768), (vec![X25519], NamedGroup::X25519)] {
        let mut stream = server.tls(server.certificate, offered);
        stream.write_all(b"GET /about HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
        stream.read_to_end(&mut Vec::new()).unwrap();
        assert_eq!(stream.conn.negotiated_key_exchange_group().unwrap().name(), chosen);
    }
}

#[test]
fn an_app_that_expects_another_server_sends_nothing() {
    let server = start();
    let mut stream = server.tls([7; 32], vec![aws_lc_rs::kx_group::X25519MLKEM768]);
    assert!(stream.write_all(b"GET /about HTTP/1.1\r\nHost: x\r\n\r\n").is_err());
}

#[test]
fn a_long_body_is_refused() {
    let server = start();
    let answer = server.ask(&post("/v1/pair", &"x".repeat(5000)));
    assert!(answer.starts_with("HTTP/1.1 400 Bad Request\r\n") && answer.contains("bad_request"), "{answer}");
}

#[test]
fn plain_http_gets_no_answer() {
    let mut stream = start().connect();
    stream.write_all(b"GET /about HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    assert!(!answer.starts_with(b"HTTP"));
}

/// Quiet peers go at the deadline, and while they wait, one address can't take every connection.
#[test]
fn quiet_connections_are_dropped() {
    let server = start();
    let mut quiet = server.connect();
    let more: Vec<TcpStream> = (0..40).map(|_| server.connect()).collect();
    let mut last = more.last().unwrap();
    let began = std::time::Instant::now();
    assert!(matches!(last.read(&mut [0; 1]), Ok(0) | Err(_)), "one too many is closed at once");
    assert!(began.elapsed() < Duration::from_secs(5));
    assert!(matches!(quiet.read(&mut [0; 1]), Ok(0)));
    assert!((8..15).contains(&began.elapsed().as_secs()), "{:?}", began.elapsed());
    assert!(server.ask("GET /about HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").starts_with("HTTP/1.1 200 OK\r\n"));
}

/// As a gateway does it: no encryption, and one line of a form.
#[test]
fn a_device_sends_without_encryption() {
    let store = Arc::new(Mutex::new(Store::in_memory().unwrap()));
    let path = devices::path(&lock(&store).add_device("Balcony").unwrap());
    let (tell, told) = std::sync::mpsc::channel();
    let its = store.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let listener = listen(0).unwrap();
            tell.send(listener.local_addr().unwrap().port()).unwrap();
            serve_devices(listener, its).await.unwrap()
        })
    });
    let port = told.recv().unwrap();
    let ask = |request: String| {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    };
    let given = ask(post(&path, "PASSKEY=0&stationtype=x&dateutc=2027-04-10+09:00:00&tempinf=70.7"));
    assert!(given.starts_with("HTTP/1.1 200 OK\r\n") && given.ends_with(r#"{"dropped":0,"kept":1}"#), "{given}");
    assert!(ask(post("/v1/pair", "{}")).starts_with("HTTP/1.1 404 Not Found\r\n"), "apps have their own door");
    assert_eq!(lock(&store).sensors().unwrap()[0].name, "Indoors");
}
