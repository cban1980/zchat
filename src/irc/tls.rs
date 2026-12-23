//! TLS configuration and certificate trust.
//!
//! One verifier ([`ZVerifier`]) implements every trust mode in
//! [`TlsVerify`], and always records the leaf certificate's SHA-256
//! fingerprint so a rejection can tell the user exactly what to pin.

use std::fs::File;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::client::WebPkiServerVerifier;
use tokio_rustls::rustls::crypto::{
    verify_tls12_signature, verify_tls13_signature, CryptoProvider,
};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use tokio_rustls::rustls::{
    self, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use tokio_rustls::TlsConnector;

use crate::config::{Network, TlsVerify, TlsVersion};

/// What the verifier saw during the last handshake.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// Lowercase hex SHA-256 of the leaf certificate.
    pub fingerprint: String,
    /// How it was trusted (for the status line), or why it was rejected.
    pub verdict: String,
}

pub type SeenSlot = Arc<Mutex<Seen>>;

/// Normalise a fingerprint: lowercase hex, no separators.
pub fn normalize_fp(fp: &str) -> String {
    fp.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_lowercase()
}

/// Pretty form: AA:BB:CC…
pub fn pretty_fp(fp: &str) -> String {
    let n = normalize_fp(fp).to_uppercase();
    n.as_bytes()
        .chunks(2)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(":")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[allow(deprecated)] // ring provider: aws-lc-rs would add a cmake/nasm build dependency
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug)]
struct ZVerifier {
    mode: TlsVerify,
    pins: Vec<String>,
    webpki: Option<Arc<WebPkiServerVerifier>>,
    provider: Arc<CryptoProvider>,
    seen: SeenSlot,
}

impl ZVerifier {
    fn record(&self, fp: &str, verdict: impl Into<String>) {
        if let Ok(mut s) = self.seen.lock() {
            s.fingerprint = fp.to_string();
            s.verdict = verdict.into();
        }
    }
}

impl ServerCertVerifier for ZVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = sha256_hex(end_entity.as_ref());
        let pinned = self.pins.contains(&fp);
        let fail = |why: String| {
            self.record(&fp, why.clone());
            Err(rustls::Error::General(why))
        };
        match self.mode {
            TlsVerify::Insecure => {
                self.record(&fp, "NOT verified (insecure mode)");
                Ok(ServerCertVerified::assertion())
            }
            TlsVerify::Pinned => {
                if pinned {
                    self.record(&fp, "pinned fingerprint");
                    Ok(ServerCertVerified::assertion())
                } else {
                    fail("certificate fingerprint is not pinned".into())
                }
            }
            TlsVerify::Tofu => {
                if self.pins.is_empty() {
                    self.record(&fp, "trusted on first use (now pinned)");
                    Ok(ServerCertVerified::assertion())
                } else if pinned {
                    self.record(&fp, "matches remembered certificate");
                    Ok(ServerCertVerified::assertion())
                } else {
                    fail(
                        "certificate CHANGED since it was first trusted — possible interception"
                            .into(),
                    )
                }
            }
            TlsVerify::System => {
                let Some(v) = &self.webpki else {
                    return fail("no CA store available".into());
                };
                match v.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
                    Ok(ok) => {
                        self.record(&fp, "verified by CA");
                        Ok(ok)
                    }
                    Err(_) if pinned => {
                        self.record(&fp, "pinned fingerprint (CA check failed)");
                        Ok(ServerCertVerified::assertion())
                    }
                    Err(e) => fail(format!("certificate verification failed: {e}")),
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn expand(p: &str) -> String {
    crate::util::expand_tilde(p.trim())
}

fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let path = expand(path);
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&path)
        .with_context(|| format!("opening {path}"))?
        .collect::<std::result::Result<_, _>>()
        .with_context(|| format!("parsing {path}"))?;
    if certs.is_empty() {
        bail!("no certificates found in {path}");
    }
    Ok(certs)
}

fn load_key(path: &str) -> Result<PrivateKeyDer<'static>> {
    let path = expand(path);
    if std::fs::metadata(&path).is_ok_and(|m| crate::platform::readable_by_others(&m)) {
        log::warn!("{path}: private key is readable by other users (chmod 600 it)");
    }
    File::open(&path).with_context(|| format!("opening {path}"))?;
    match PrivateKeyDer::from_pem_file(&path) {
        Ok(k) => Ok(k),
        Err(tokio_rustls::rustls::pki_types::pem::Error::NoItemsFound) => {
            Err(anyhow!("no private key found in {path}"))
        }
        Err(e) => Err(anyhow::Error::new(e).context(format!("parsing {path}"))),
    }
}

/// Build a connector for `net`. `seen` receives the leaf fingerprint/verdict.
pub fn connector(net: &Network, seen: SeenSlot) -> Result<TlsConnector> {
    let provider = provider();
    let versions: &[&'static rustls::SupportedProtocolVersion] = match net.tls_min_version {
        TlsVersion::Tls12 => &[&rustls::version::TLS13, &rustls::version::TLS12],
        TlsVersion::Tls13 => &[&rustls::version::TLS13],
    };

    let webpki = if net.tls_verify == TlsVerify::System {
        let mut roots = RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        if !net.tls_ca_file.trim().is_empty() {
            for cert in load_certs(&net.tls_ca_file)? {
                roots.add(cert).context("adding CA certificate")?;
            }
        }
        if roots.is_empty() {
            bail!("no CA certificates available (install ca-certificates or set a CA file)");
        }
        Some(
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .context("building certificate verifier")?,
        )
    } else {
        None
    };

    let verifier = ZVerifier {
        mode: net.tls_verify,
        pins: net
            .tls_fingerprints
            .iter()
            .map(|f| normalize_fp(f))
            .filter(|f| !f.is_empty())
            .collect(),
        webpki,
        provider: provider.clone(),
        seen,
    };

    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .context("TLS protocol setup")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));

    let mut config = if net.tls_client_cert.trim().is_empty() {
        builder.with_no_client_auth()
    } else {
        let certs = load_certs(&net.tls_client_cert)?;
        let key_path = if net.tls_client_key.trim().is_empty() {
            &net.tls_client_cert
        } else {
            &net.tls_client_key
        };
        let key = load_key(key_path)?;
        builder
            .with_client_auth_cert(certs, key)
            .context("loading client certificate")?
    };
    config.enable_sni = net.tls_sni;
    Ok(TlsConnector::from(Arc::new(config)))
}

/// Fingerprint of a client certificate file (what services see as CertFP).
#[cfg(feature = "gui")]
pub fn client_cert_fingerprint(path: &str) -> Result<String> {
    let certs = load_certs(path)?;
    Ok(sha256_hex(certs[0].as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tofu_accepts_first_cert_then_only_the_pin() {
        let cert = CertificateDer::from(vec![1u8, 2, 3]);
        let other = CertificateDer::from(vec![9u8]);
        let name = ServerName::try_from("irc.example").unwrap();
        let v = |pins: Vec<String>| ZVerifier {
            mode: TlsVerify::Tofu,
            pins,
            webpki: None,
            provider: provider(),
            seen: Default::default(),
        };
        let first = v(vec![]);
        assert!(first
            .verify_server_cert(&cert, &[], &name, &[], UnixTime::now())
            .is_ok());
        let pinned = v(vec![sha256_hex(cert.as_ref())]);
        assert!(pinned
            .verify_server_cert(&cert, &[], &name, &[], UnixTime::now())
            .is_ok());
        assert!(pinned
            .verify_server_cert(&other, &[], &name, &[], UnixTime::now())
            .is_err());
    }

    const TEST_CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBdjCCARugAwIBAgIUE5v63CZq0kEgYDNuQB2CmnfpQygwCgYIKoZIzj0EAwIw
DzENMAsGA1UEAwwEdGVzdDAgFw0yNjEyMjMwMjM1NTBaGA8yMTI2MTEyOTAyMzU1
MFowDzENMAsGA1UEAwwEdGVzdDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABCmv
1D8AK8XyOJThKcR2zegyyP3Cn69ood1XLq/ZpVzmkmWluOS+rjmJC6EJPIYMVlbf
pYVquDA9gdKwe7/8+jCjUzBRMB0GA1UdDgQWBBS7Yi3YUcxolaMxvYMzLitYv4pN
QTAfBgNVHSMEGDAWgBS7Yi3YUcxolaMxvYMzLitYv4pNQTAPBgNVHRMBAf8EBTAD
AQH/MAoGCCqGSM49BAMCA0kAMEYCIQCkSi1Xn5zrU1gu5dU1If2lAeMGKNpfYUcc
i2/yXsF8DgIhALjYl7mRjKY6eLNMPjK8b9NGiAIaTN/3jrpRnA02weVk
-----END CERTIFICATE-----
";
    const TEST_KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgvGEY4tyo/jGkIuPG
V0t6F/YXVjpaB5yD2Dxz7wT467uhRANCAAQpr9Q/ACvF8jiU4SnEds3oMsj9wp+v
aKHdVy6v2aVc5pJlpbjkvq45iQuhCTyGDFZW36WFargwPYHSsHu//Pow
-----END PRIVATE KEY-----
";

    fn tmp(name: &str, body: &str) -> String {
        let p = std::env::temp_dir().join(format!("zchat-tls-{}-{name}", std::process::id()));
        std::fs::write(&p, body).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn pem_loading() {
        let both = format!("{TEST_CERT}{TEST_KEY}");
        let f = tmp("both.pem", &both);
        assert_eq!(load_certs(&f).unwrap().len(), 1);
        assert!(load_key(&f).is_ok());

        let empty = tmp("empty.pem", "nothing here\n");
        let e = load_certs(&empty).unwrap_err().to_string();
        assert!(e.contains("no certificates found in"), "{e}");
        let e = load_key(&empty).unwrap_err().to_string();
        assert!(e.contains("no private key found in"), "{e}");

        let e = load_certs("/nonexistent/zchat.pem")
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("opening "), "{e}");
        let e = load_key("/nonexistent/zchat.pem").unwrap_err().to_string();
        assert!(e.starts_with("opening "), "{e}");

        let bad = tmp(
            "bad.pem",
            "-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n",
        );
        let e = load_certs(&bad).unwrap_err().to_string();
        assert!(e.starts_with("parsing "), "{e}");
        for p in [f, empty, bad] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn fingerprint_normalisation() {
        assert_eq!(normalize_fp("AB:cd:01"), "abcd01");
        assert_eq!(pretty_fp("abcd01"), "AB:CD:01");
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
