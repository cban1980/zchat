//! SASL SCRAM-SHA-256 (RFC 5802 / RFC 7677), client side, without channel
//! binding (`n,,`). The server's signature is verified before we report
//! success, so a server that doesn't know the password can't pretend to.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// Iteration counts outside this range are refused (a hostile server could
/// otherwise make us burn minutes of CPU, or weaken the exchange).
const MIN_ITERATIONS: u32 = 4096;
const MAX_ITERATIONS: u32 = 1_000_000;

pub struct Scram {
    password: String,
    client_nonce: String,
    client_first_bare: String,
    /// The server signature we expect in server-final, once computed.
    expected: Option<[u8; 32]>,
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut m = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    m.update(data);
    m.finalize().into_bytes().into()
}

/// RFC 5802 `saslname`: `=` and `,` are escaped.
fn saslname(user: &str) -> String {
    user.replace('=', "=3D").replace(',', "=2C")
}

/// A random printable nonce (no commas).
pub fn random_nonce() -> String {
    let mut bytes = [0u8; 18];
    if getrandom::getrandom(&mut bytes).is_err() {
        // No OS randomness: fall back to the clock (still unique per run).
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes[..16].copy_from_slice(&t.to_le_bytes());
    }
    super::codec::base64(&bytes)
}

impl Scram {
    pub fn new(user: &str, password: &str, nonce: &str) -> Scram {
        Scram {
            password: password.to_string(),
            client_nonce: nonce.to_string(),
            client_first_bare: format!("n={},r={nonce}", saslname(user)),
            expected: None,
        }
    }

    /// The client-first message.
    pub fn client_first(&self) -> String {
        format!("n,,{}", self.client_first_bare)
    }

    /// Answer the server-first message with the client-final message.
    pub fn client_final(&mut self, server_first: &str) -> Result<String, String> {
        let mut nonce = None;
        let mut salt = None;
        let mut iters = None;
        for attr in server_first.split(',') {
            match attr.split_once('=') {
                Some(("r", v)) => nonce = Some(v),
                Some(("s", v)) => salt = super::codec::base64_decode(v),
                Some(("i", v)) => iters = v.parse::<u32>().ok(),
                Some(("m", _)) => {
                    return Err("server requires an unsupported SCRAM extension".into())
                }
                _ => {}
            }
        }
        let (Some(nonce), Some(salt), Some(iters)) = (nonce, salt, iters) else {
            return Err("malformed SCRAM server-first message".into());
        };
        if !nonce.starts_with(&self.client_nonce) || nonce.len() <= self.client_nonce.len() {
            return Err("SCRAM server nonce doesn't extend ours".into());
        }
        if !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&iters) {
            return Err(format!("SCRAM iteration count {iters} refused"));
        }
        let mut salted = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(self.password.as_bytes(), &salt, iters, &mut salted);
        let client_key = hmac(&salted, b"Client Key");
        let stored_key: [u8; 32] = Sha256::digest(client_key).into();
        let without_proof = format!("c=biws,r={nonce}");
        let auth_message = format!("{},{server_first},{without_proof}", self.client_first_bare);
        let signature = hmac(&stored_key, auth_message.as_bytes());
        let proof: Vec<u8> = client_key
            .iter()
            .zip(signature.iter())
            .map(|(a, b)| a ^ b)
            .collect();
        let server_key = hmac(&salted, b"Server Key");
        self.expected = Some(hmac(&server_key, auth_message.as_bytes()));
        Ok(format!(
            "{without_proof},p={}",
            super::codec::base64(&proof)
        ))
    }

    /// Check the server-final message (`v=…`, or `e=…` for an error).
    pub fn verify(&self, server_final: &str) -> Result<(), String> {
        if let Some(e) = server_final.strip_prefix("e=") {
            return Err(format!("SCRAM error from server: {e}"));
        }
        let got = server_final
            .split(',')
            .find_map(|a| a.strip_prefix("v="))
            .and_then(super::codec::base64_decode);
        match (got, self.expected) {
            // Not secret-dependent timing worth worrying about: the value is
            // the server's, and a mismatch aborts.
            (Some(g), Some(e)) if g.as_slice() == e.as_slice() => Ok(()),
            _ => Err(
                "the server's SCRAM signature is wrong (not the real server, or a wrong password)"
                    .into(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7677, section 3.
    #[test]
    fn rfc7677_test_vector() {
        let mut s = Scram::new("user", "pencil", "rOprNGfwEbeRWgbNEkqO");
        assert_eq!(s.client_first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let fin = s
            .client_final(
                "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
                 s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096",
            )
            .unwrap();
        assert_eq!(
            fin,
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
             p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        assert!(s
            .verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=")
            .is_ok());
        assert!(s
            .verify("v=AAAATRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=")
            .is_err());
        assert!(s.verify("e=invalid-proof").is_err());
    }

    #[test]
    fn refuses_bad_server_first() {
        let mut s = Scram::new("a,b=c", "pw", "abc");
        assert_eq!(s.client_first(), "n,,n=a=2Cb=3Dc,r=abc");
        // Nonce not extending ours, too few / too many iterations, garbage.
        assert!(s.client_final("r=xyz123,s=QUJD,i=4096").is_err());
        assert!(s.client_final("r=abc123,s=QUJD,i=1").is_err());
        assert!(s.client_final("r=abc123,s=QUJD,i=99999999").is_err());
        assert!(s.client_final("nonsense").is_err());
        // No signature computed yet: nothing verifies.
        assert!(s.verify("v=AAAA").is_err());
        assert!(!random_nonce().contains(','));
        assert_ne!(random_nonce(), random_nonce());
    }
}
