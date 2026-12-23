//! TLS to the database, as its address asks for it (`sslmode`), checked against the certificates this machine trusts.

use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use aws_lc_rs::digest;
use futures_util::future::BoxFuture;
use rustls::{ClientConfig, pki_types::ServerName};
use rustls_platform_verifier::ConfigVerifierExt;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use tokio_rustls::{TlsConnector, client};

use crate::{Error, Result};

/// Puts TLS around the connections to the database.
#[derive(Clone)]
pub(crate) struct Tls(TlsConnector);

impl Tls {
    pub(crate) fn of_this_machine() -> Result<Self> {
        // An error says only that it has been set before, to the same.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        ClientConfig::with_platform_verifier()
            .map(Self::with)
            .map_err(|e| Error::Wrong(format!("database: the certificates of this machine: {e}")))
    }

    pub(crate) fn with(config: ClientConfig) -> Self {
        Self(TlsConnector::from(Arc::new(config)))
    }
}

/// The same for one machine, by the name its certificate has to have.
pub(crate) struct To(TlsConnector, String);

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> MakeTlsConnect<S> for Tls {
    type Stream = Stream<S>;
    type TlsConnect = To;
    type Error = io::Error;

    fn make_tls_connect(&mut self, name: &str) -> io::Result<To> {
        Ok(To(self.0.clone(), name.to_owned()))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> TlsConnect<S> for To {
    type Stream = Stream<S>;
    type Error = io::Error;
    type Future = BoxFuture<'static, io::Result<Stream<S>>>;

    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move {
            // Looked at only here: where TLS is not asked for, any name does (a socket of this machine has none).
            let name = ServerName::try_from(self.1)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            self.0.connect(name, stream).await.map(Stream)
        })
    }
}

/// A connection within TLS.
pub(crate) struct Stream<S>(client::TlsStream<S>);

impl<S: AsyncRead + AsyncWrite + Unpin> TlsStream for Stream<S> {
    /// What the password is bound to: shown to another server, by one in between, it is worth nothing (RFC 5929,
    /// `tls-server-end-point`).
    fn channel_binding(&self) -> ChannelBinding {
        let (_, session) = self.0.get_ref();
        let print = session.peer_certificates().and_then(|all| all.first());
        match print.and_then(|certificate| print_of(certificate)) {
            Some(print) => ChannelBinding::tls_server_end_point(print),
            None => ChannelBinding::none(),
        }
    }
}

/// The digest of a certificate by the hash it was signed with, SHA-256 for the old ones; none where the signature has no hash of its
/// own (Ed25519), for which nothing is agreed.
fn print_of(certificate: &[u8]) -> Option<Vec<u8>> {
    // By the end of the object id of the algorithm: PKCS #1 for RSA (1.2.840.113549.1.1), X9.62 for ECDSA (1.2.840.10045.4.3).
    const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01];
    const ECDSA: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03];
    let signed = algorithm_of(certificate)?;
    let by = match (signed.strip_prefix(RSA), signed.strip_prefix(ECDSA)) {
        (Some([5 | 11]), _) | (_, Some([2])) => &digest::SHA256,
        (Some([12]), _) | (_, Some([3])) => &digest::SHA384,
        (Some([13]), _) | (_, Some([4])) => &digest::SHA512,
        _ => return None,
    };
    Some(digest::digest(by, certificate).as_ref().to_vec())
}

/// What a certificate says it was signed with: `SEQUENCE { what was signed, SEQUENCE { the algorithm, … }, the signature }`.
fn algorithm_of(certificate: &[u8]) -> Option<&[u8]> {
    const SEQUENCE: u8 = 0x30;
    const OBJECT_ID: u8 = 0x06;
    let (all, _) = part(SEQUENCE, certificate)?;
    let (_, behind) = part(SEQUENCE, all)?;
    let (algorithm, _) = part(SEQUENCE, behind)?;
    Some(part(OBJECT_ID, algorithm)?.0)
}

/// What a value of this kind holds in DER, and what stands behind it.
fn part(kind: u8, der: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&[is, length], rest) = der.split_first_chunk()?;
    if is != kind {
        return None;
    }
    let (length, rest) = if length < 0x80 {
        (usize::from(length), rest)
    } else {
        // So many bytes that say it.
        let (bytes, rest) = rest.split_at_checked(usize::from(length & 0x7f))?;
        if bytes.len() > 4 {
            return None;
        }
        let length = bytes
            .iter()
            .fold(0_usize, |sum, byte| (sum << 8) | usize::from(*byte));
        (length, rest)
    };
    rest.split_at_checked(length)
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Stream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, into)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Stream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        from: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, from)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]
mod tests {
    use rustls::{
        RootCertStore, ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    };
    use tokio::io::DuplexStream;
    use tokio_rustls::TlsAcceptor;

    use super::*;

    /// An authority of this test alone, and what it signed for `db.test`, with its key.
    const CA: &[u8] = include_bytes!("tls/ca.der");
    const DB_TEST: &[u8] = include_bytes!("tls/db_test.der");
    const KEY: &[u8] = include_bytes!("tls/db_test_key.der");

    #[test]
    fn the_password_is_bound_to_the_digest_the_certificate_was_signed_with() {
        // As OpenSSL reckons them.
        for (certificate, print) in [
            (
                include_bytes!("tls/rsa_sha256.der").as_slice(),
                Some("365c7865e7be49f9ad8f0bb5aaef3016d0613deb7bf016d6b61313a11cd9836f"),
            ),
            (
                include_bytes!("tls/rsa_sha512.der"),
                Some(
                    "fb96c12ef87668ec61531b102441f018c00400c8dd8d84eca50cabe0599324ca2ee366d61a1104769232c189689f7d3ac66b07aeb8ecf0024c0aef446fba2c09",
                ),
            ),
            (
                DB_TEST,
                Some(
                    "d0a3537e1409cc07eb80c016733c1a7d430e7cebf7fb2cb9784a1dc2a7e12781b9e571285626b93699d3b64018cb3215",
                ),
            ),
            (include_bytes!("tls/ed25519.der"), None),
            (&DB_TEST[..40], None),
            (b"", None),
        ] {
            assert_eq!(print_of(certificate).map(hex::encode).as_deref(), print);
        }
    }

    /// Connects by this name to a server that shows [`DB_TEST`], and trusts these authorities.
    async fn reached(name: &str, trusted: &[&'static [u8]]) -> bool {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(KEY));
        let server = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(DB_TEST)], key)
            .unwrap();
        let mut roots = RootCertStore::empty();
        for one in trusted {
            roots.add(CertificateDer::from(*one)).unwrap();
        }
        let client = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(TlsAcceptor::from(Arc::new(server)).accept(theirs));
        let mut tls = Tls::with(client);
        let reached = match MakeTlsConnect::<DuplexStream>::make_tls_connect(&mut tls, name) {
            Ok(to) => to.connect(ours).await.is_ok(),
            Err(_) => {
                drop(ours);
                false
            }
        };
        let _ = server.await;
        reached
    }

    #[tokio::test]
    async fn only_the_machine_whose_certificate_is_trusted_and_has_its_name_is_reached() {
        assert!(reached("db.test", &[CA]).await);
        assert!(!reached("other.test", &[CA]).await);
        assert!(!reached("db.test", &[]).await);
        assert!(!reached("db.test", &[include_bytes!("tls/rsa_sha512.der")]).await);
        assert!(!reached("no name", &[CA]).await);
    }
}
