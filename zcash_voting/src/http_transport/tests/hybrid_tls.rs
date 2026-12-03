//! Hybrid TLS on sensitive routes, against a local rustls server that offers
//! only the key exchange groups each test names.

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener},
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

use hyper_util::client::legacy::connect::HttpConnector;
use rustls::{
    crypto::{aws_lc_rs, CryptoProvider, SupportedKxGroup},
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    NamedGroup, PeerIncompatible, RootCertStore, ServerConfig, ServerConnection,
};
use tonic::transport::{Certificate, ClientTlsConfig};

use crate::chain_submission::{ChainHttpRequest, ChainTransport, ChainTransportFailureKind};
use crate::helper::transport::{HelperTransport, HelperTransportError};

use super::super::{
    sensitive_tls::sensitive_route_tls_config_with_roots, DirectRoute, HyperTransport,
};

/// Self-signed certificate for `127.0.0.1` and `localhost`, valid until 2126.
const SERVER_CERT_PEM: &[u8] = include_bytes!("hybrid_tls/server.crt.pem");
const SERVER_KEY_PEM: &[u8] = include_bytes!("hybrid_tls/server.key.pem");

/// What the server saw on its one connection.
struct ServerSeen {
    /// Key exchange group of a completed handshake.
    group: Option<NamedGroup>,
    /// Why the handshake failed, if it did.
    error: Option<rustls::Error>,
    /// Plaintext bytes the server received from the client.
    application_bytes: usize,
}

/// Starts a TLS 1.3 server on a random local port that offers only `groups`
/// and handles one connection.
///
/// Over HTTP/1.1 it reports after answering one request with `200 {}`, or
/// after the handshake fails. Over HTTP/2 it reports once the handshake
/// completes, then holds the connection until the client closes it.
fn serve_once(
    groups: &[&'static dyn SupportedKxGroup],
) -> (SocketAddr, mpsc::Receiver<ServerSeen>) {
    let provider = CryptoProvider {
        kx_groups: groups.to_vec(),
        ..aws_lc_rs::default_provider()
    };
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from_pem_slice(SERVER_CERT_PEM).unwrap()],
            PrivateKeyDer::from_pem_slice(SERVER_KEY_PEM).unwrap(),
        )
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec(), b"h2".to_vec()];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (report, seen) = mpsc::channel();
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut tls = ServerConnection::new(Arc::new(config)).unwrap();
        let mut request = Vec::new();
        let mut reported = false;
        loop {
            while tls.wants_write() && tls.write_tls(&mut socket).is_ok() {}
            if !matches!(tls.read_tls(&mut socket), Ok(read) if read > 0) {
                break;
            }
            if let Err(error) = tls.process_new_packets() {
                let _ = tls.write_tls(&mut socket);
                let _ = report.send(ServerSeen {
                    group: None,
                    error: Some(error),
                    application_bytes: request.len(),
                });
                return;
            }
            let _ = tls.reader().read_to_end(&mut request);
            if tls.is_handshaking() || reported {
                continue;
            }
            let http2 = tls.alpn_protocol() == Some(b"h2");
            if !http2 && !is_complete_request(&request) {
                continue;
            }
            if !http2 {
                tls.writer()
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .unwrap();
                tls.send_close_notify();
                while tls.wants_write() && tls.write_tls(&mut socket).is_ok() {}
            }
            let _ = report.send(ServerSeen {
                group: tls
                    .negotiated_key_exchange_group()
                    .map(|group| group.name()),
                error: None,
                application_bytes: request.len(),
            });
            reported = true;
            if !http2 {
                return;
            }
        }
    });
    (address, seen)
}

/// Whether `request` holds complete HTTP/1.1 headers and the body they
/// announce.
fn is_complete_request(request: &[u8]) -> bool {
    let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
        return false;
    };
    let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
    let body_len = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map_or(0, |value| value.trim().parse().unwrap());
    request.len() >= end + 4 + body_len
}

/// The direct transport under the sensitive-route policy, trusting only the
/// test certificate.
fn sensitive_transport() -> HyperTransport {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(SERVER_CERT_PEM).unwrap())
        .unwrap();
    let mut connector = HttpConnector::new();
    connector.enforce_http(false);
    HyperTransport::with_route(DirectRoute::with_tls_config(
        connector,
        sensitive_route_tls_config_with_roots(roots),
    ))
}

/// Waits for the server's report on its connection.
fn server_report(receiver: mpsc::Receiver<ServerSeen>) -> ServerSeen {
    receiver.recv_timeout(Duration::from_secs(10)).unwrap()
}

#[tokio::test]
async fn sensitive_request_to_a_hybrid_only_server_succeeds() {
    let (address, server) = serve_once(&[
        aws_lc_rs::kx_group::X25519MLKEM768,
        aws_lc_rs::kx_group::SECP256R1MLKEM768,
    ]);

    let response = sensitive_transport()
        .post_json(
            &format!("https://{address}/shares"),
            b"{}".to_vec(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), 200);
    assert_eq!(response.body(), b"{}");
    let seen = server_report(server);
    assert_eq!(seen.group, Some(NamedGroup::X25519MLKEM768));
    assert!(seen.application_bytes > 0);
}

/// A classical-only helper or chain node fails during the handshake, before
/// any request byte leaves, so the POST is a definite failure the caller can
/// retry elsewhere rather than an ambiguous one.
#[tokio::test]
async fn sensitive_post_to_a_classical_only_server_fails_before_dispatch() {
    let transport = sensitive_transport();

    let (address, helper) = serve_once(&[aws_lc_rs::kx_group::X25519]);
    let helper_result = transport
        .post_json(
            &format!("https://{address}/shares"),
            br#"{"share_index":0}"#.to_vec(),
            Duration::from_secs(5),
        )
        .await;
    assert!(
        matches!(helper_result, Err(HelperTransportError::Transport(_))),
        "{helper_result:?}"
    );

    let (address, chain) = serve_once(&[aws_lc_rs::kx_group::X25519]);
    let chain_error = transport
        .chain_post_json(
            ChainHttpRequest::new(
                format!("https://{address}/shielded-vote/v1/cast-vote"),
                Vec::new(),
                Duration::from_secs(5),
                1024,
            ),
            br#"{"vote":"yes"}"#.to_vec(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        chain_error.kind(),
        ChainTransportFailureKind::DefinitelyUnsent
    );

    for server in [helper, chain] {
        let seen = server_report(server);
        assert_eq!(
            seen.error,
            Some(rustls::Error::PeerIncompatible(
                PeerIncompatible::NoKxGroupsInCommon
            ))
        );
        assert_eq!(seen.application_bytes, 0);
    }
}

#[tokio::test]
async fn lightwalletd_falls_back_to_a_classical_only_server() {
    let (address, server) = serve_once(&[aws_lc_rs::kx_group::X25519]);

    crate::lwd::connect_channel(
        &format!("https://{address}"),
        ClientTlsConfig::new().ca_certificate(Certificate::from_pem(SERVER_CERT_PEM)),
    )
    .await
    .unwrap();

    assert_eq!(server_report(server).group, Some(NamedGroup::X25519));
}
