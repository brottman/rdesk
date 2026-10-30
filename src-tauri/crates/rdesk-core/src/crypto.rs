use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use sha2::Sha256;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use x25519_dalek::{EphemeralSecret, PublicKey};

use crate::util;

type HmacSha256 = Hmac<Sha256>;

pub const MAGIC: &[u8; 8] = b"RTMNDESK";
pub const VERSION: u16 = 1;
pub const MODE_PASSWORD: u8 = 0;
pub const MODE_APPROVAL: u8 = 1;
pub const KIND_JSON: u8 = 1;
pub const KIND_FRAME: u8 = 2;
pub const KIND_VIDEO: u8 = 3;
pub const MAX_RECORD: usize = 32 * 1024 * 1024;
const PBKDF2_ROUNDS: u32 = 120_000;
// Wire constants, not branding: these labels are part of the key derivation and
// changing them breaks compatibility with builds that use a different protocol
// version. They match `VERSION`.
const AUTH_CONTEXT: &[u8] = b"rottmandesk-password-v1";
const APPROVAL_INFO: &[u8] = b"rottmandesk-approval-v1";
const CONFIRM_CONTEXT: &[u8] = b"rottmandesk-confirm-v1";
const SAS_CONTEXT: &[u8] = b"rottmandesk-sas-v1";

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("network I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("authentication failed")]
    Authentication,
    #[error("record encryption failed")]
    Encryption,
}

#[derive(Clone)]
pub struct ChannelCrypto {
    cipher: Aes256Gcm,
}

impl ChannelCrypto {
    pub fn new(key: &[u8; 32]) -> Self {
        Self {
            cipher: Aes256Gcm::new_from_slice(key).expect("AES-256 key length is fixed"),
        }
    }

    pub fn seal(&self, kind: u8, plaintext: &[u8]) -> Result<(Vec<u8>, [u8; 12]), CryptoError> {
        let nonce_bytes: [u8; 12] = util::random_bytes();
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = self
            .cipher
            .encrypt(
                nonce,
                Payload {
                    msg: plaintext,
                    aad: &[kind],
                },
            )
            .map_err(|_| CryptoError::Encryption)?;
        Ok((ciphertext, nonce_bytes))
    }

    pub fn open(
        &self,
        kind: u8,
        nonce_bytes: &[u8; 12],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        self.cipher
            .decrypt(
                Nonce::from_slice(nonce_bytes),
                Payload {
                    msg: ciphertext,
                    aad: &[kind],
                },
            )
            .map_err(|_| CryptoError::Authentication)
    }
}

pub fn derive_key(password: &str, salt: &[u8; 16]) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, PBKDF2_ROUNDS, &mut key);
    key
}

fn auth_proof(key: &[u8; 32], challenge: &[u8; 32]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(AUTH_CONTEXT);
    mac.update(challenge);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

fn verify_proof(key: &[u8; 32], challenge: &[u8; 32], proof: &[u8; 32]) -> bool {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(AUTH_CONTEXT);
    mac.update(challenge);
    mac.verify_slice(proof).is_ok()
}

#[derive(Clone, Copy)]
pub struct Intro {
    pub salt: [u8; 16],
    pub host_public: [u8; 32],
}

pub struct HostIntro {
    pub intro: Intro,
    secret: EphemeralSecret,
}

/// Host writes the unauthenticated protocol intro. Reading it is how a viewer
/// confirms contact without knowing a password.
pub async fn write_intro<W>(writer: &mut W) -> Result<HostIntro, CryptoError>
where
    W: AsyncWrite + Unpin,
{
    let salt: [u8; 16] = util::random_bytes();
    let secret = EphemeralSecret::random_from_rng(OsRng);
    let host_public = PublicKey::from(&secret).to_bytes();

    let mut hello = Vec::with_capacity(58);
    hello.extend_from_slice(MAGIC);
    hello.extend_from_slice(&VERSION.to_be_bytes());
    hello.extend_from_slice(&salt);
    hello.extend_from_slice(&host_public);
    writer.write_all(&hello).await?;
    writer.flush().await?;
    Ok(HostIntro {
        intro: Intro { salt, host_public },
        secret,
    })
}

pub async fn read_intro<R>(reader: &mut R) -> Result<Intro, CryptoError>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0u8; 58];
    reader.read_exact(&mut header).await?;
    if &header[0..8] != MAGIC {
        return Err(CryptoError::Protocol("not an rDesk host".to_string()));
    }
    let version = u16::from_be_bytes([header[8], header[9]]);
    if version != VERSION {
        return Err(CryptoError::Protocol(format!(
            "unsupported protocol version {version}"
        )));
    }
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&header[10..26]);
    let mut host_public = [0u8; 32];
    host_public.copy_from_slice(&header[26..58]);
    Ok(Intro { salt, host_public })
}

pub async fn read_mode<R>(reader: &mut R) -> Result<u8, CryptoError>
where
    R: AsyncRead + Unpin,
{
    let mut mode = [0u8; 1];
    reader.read_exact(&mut mode).await?;
    match mode[0] {
        MODE_PASSWORD | MODE_APPROVAL => Ok(mode[0]),
        other => Err(CryptoError::Protocol(format!(
            "unsupported authentication mode {other}"
        ))),
    }
}

async fn write_mode<W>(writer: &mut W, mode: u8) -> Result<(), CryptoError>
where
    W: AsyncWrite + Unpin,
{
    writer.write_all(&[mode]).await?;
    Ok(())
}

/// Host side of password mode: read and verify the viewer's password proof.
pub async fn password_host_finish<R>(
    reader: &mut R,
    password: &str,
    intro: &Intro,
) -> Result<[u8; 32], CryptoError>
where
    R: AsyncRead + Unpin,
{
    let key = derive_key(password, &intro.salt);
    let mut proof = [0u8; 32];
    reader.read_exact(&mut proof).await?;
    if !verify_proof(&key, &intro.host_public, &proof) {
        return Err(CryptoError::Authentication);
    }
    Ok(key)
}

/// Viewer side of password mode: send the proof for the derived key.
pub async fn password_viewer_finish<W>(
    writer: &mut W,
    password: &str,
    intro: &Intro,
) -> Result<[u8; 32], CryptoError>
where
    W: AsyncWrite + Unpin,
{
    write_mode(writer, MODE_PASSWORD).await?;
    let key = derive_key(password, &intro.salt);
    let proof = auth_proof(&key, &intro.host_public);
    writer.write_all(&proof).await?;
    writer.flush().await?;
    Ok(key)
}

/// Password proof sent inside the authenticated approval channel. A viewer that
/// knows the host password can be accepted without an on-device prompt.
pub fn password_proof(password: &str, intro: &Intro) -> [u8; 32] {
    let key = derive_key(password, &intro.salt);
    auth_proof(&key, &intro.host_public)
}

pub fn verify_password_proof(password: &str, intro: &Intro, proof: &[u8]) -> bool {
    let Ok(proof) = <&[u8; 32]>::try_from(proof) else {
        return false;
    };
    let key = derive_key(password, &intro.salt);
    verify_proof(&key, &intro.host_public, proof)
}

pub struct ApprovalKeys {
    pub key: [u8; 32],
    pub code: String,
}

fn derive_approval_key(shared: &[u8; 32], salt: &[u8; 16]) -> Result<[u8; 32], CryptoError> {
    let hkdf = Hkdf::<Sha256>::new(Some(salt), shared);
    let mut key = [0u8; 32];
    hkdf.expand(APPROVAL_INFO, &mut key)
        .map_err(|_| CryptoError::Protocol("could not derive approval key".to_string()))?;
    Ok(key)
}

fn confirmation(
    key: &[u8; 32],
    role: &[u8],
    host_public: &[u8; 32],
    viewer_public: &[u8; 32],
) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(CONFIRM_CONTEXT);
    mac.update(role);
    mac.update(host_public);
    mac.update(viewer_public);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

fn verify_confirmation(
    key: &[u8; 32],
    role: &[u8],
    host_public: &[u8; 32],
    viewer_public: &[u8; 32],
    proof: &[u8; 32],
) -> bool {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(CONFIRM_CONTEXT);
    mac.update(role);
    mac.update(host_public);
    mac.update(viewer_public);
    mac.verify_slice(proof).is_ok()
}

pub fn sas_code(key: &[u8; 32], host_public: &[u8; 32], viewer_public: &[u8; 32]) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(SAS_CONTEXT);
    mac.update(host_public);
    mac.update(viewer_public);
    let bytes = mac.finalize().into_bytes();
    let value = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) % 1_000_000;
    format!("{value:06}")
}

/// Host side of approval mode: key agreement plus mutual key confirmation.
pub async fn approval_host_finish<R, W>(
    reader: &mut R,
    writer: &mut W,
    host: HostIntro,
) -> Result<ApprovalKeys, CryptoError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut guest = [0u8; 64];
    reader.read_exact(&mut guest).await?;
    let mut viewer_public = [0u8; 32];
    viewer_public.copy_from_slice(&guest[..32]);
    let mut viewer_confirm = [0u8; 32];
    viewer_confirm.copy_from_slice(&guest[32..]);

    let shared = host
        .secret
        .diffie_hellman(&PublicKey::from(viewer_public));
    let key = derive_approval_key(shared.as_bytes(), &host.intro.salt)?;
    if !verify_confirmation(
        &key,
        b"viewer",
        &host.intro.host_public,
        &viewer_public,
        &viewer_confirm,
    ) {
        return Err(CryptoError::Authentication);
    }

    let host_confirm = confirmation(
        &key,
        b"host",
        &host.intro.host_public,
        &viewer_public,
    );
    writer.write_all(&host_confirm).await?;
    writer.flush().await?;
    let code = sas_code(&key, &host.intro.host_public, &viewer_public);
    Ok(ApprovalKeys { key, code })
}

/// Viewer side of approval mode: generate an ephemeral key, prove the shared
/// key to the host, and verify the host's confirmation.
pub async fn approval_viewer_finish<R, W>(
    reader: &mut R,
    writer: &mut W,
    intro: &Intro,
) -> Result<ApprovalKeys, CryptoError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    write_mode(writer, MODE_APPROVAL).await?;
    let secret = EphemeralSecret::random_from_rng(OsRng);
    let viewer_public = PublicKey::from(&secret).to_bytes();
    let shared = secret.diffie_hellman(&PublicKey::from(intro.host_public));
    let key = derive_approval_key(shared.as_bytes(), &intro.salt)?;
    let viewer_confirm = confirmation(
        &key,
        b"viewer",
        &intro.host_public,
        &viewer_public,
    );
    writer.write_all(&viewer_public).await?;
    writer.write_all(&viewer_confirm).await?;
    writer.flush().await?;

    let mut host_confirm = [0u8; 32];
    reader.read_exact(&mut host_confirm).await?;
    if !verify_confirmation(
        &key,
        b"host",
        &intro.host_public,
        &viewer_public,
        &host_confirm,
    ) {
        return Err(CryptoError::Authentication);
    }
    let code = sas_code(&key, &intro.host_public, &viewer_public);
    Ok(ApprovalKeys { key, code })
}

pub async fn write_record<W>(
    writer: &mut W,
    crypto: &ChannelCrypto,
    kind: u8,
    plaintext: &[u8],
) -> Result<(), CryptoError>
where
    W: AsyncWrite + Unpin,
{
    let (ciphertext, nonce) = crypto.seal(kind, plaintext)?;
    let length = 1 + nonce.len() + ciphertext.len();
    if length > MAX_RECORD {
        return Err(CryptoError::Protocol("record too large".to_string()));
    }
    let mut header = [0u8; 5];
    header[0..4].copy_from_slice(&(length as u32).to_be_bytes());
    header[4] = kind;
    writer.write_all(&header).await?;
    writer.write_all(&nonce).await?;
    writer.write_all(&ciphertext).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_record<R>(
    reader: &mut R,
    crypto: &ChannelCrypto,
) -> Result<(u8, Vec<u8>), CryptoError>
where
    R: AsyncRead + Unpin,
{
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let length = u32::from_be_bytes(len_buf) as usize;
    if !(17..=MAX_RECORD).contains(&length) {
        return Err(CryptoError::Protocol("invalid record length".to_string()));
    }
    let mut kind = [0u8; 1];
    reader.read_exact(&mut kind).await?;
    let mut nonce = [0u8; 12];
    reader.read_exact(&mut nonce).await?;
    let ciphertext_len = length - 13;
    let mut ciphertext = vec![0u8; ciphertext_len];
    reader.read_exact(&mut ciphertext).await?;
    let plaintext = crypto.open(kind[0], &nonce, &ciphertext)?;
    Ok((kind[0], plaintext))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[test]
    fn key_derivation_is_stable() {
        let salt = [7u8; 16];
        assert_eq!(derive_key("secret", &salt), derive_key("secret", &salt));
        assert_ne!(derive_key("secret", &salt), derive_key("secret", &[8u8; 16]));
    }

    #[tokio::test]
    async fn password_handshake_and_records_roundtrip() {
        let (mut client, server) = duplex(4096);
        let server_task = tokio::spawn(async move {
            let (mut r, mut w) = tokio::io::split(server);
            let host = write_intro(&mut w).await.unwrap();
            assert_eq!(read_mode(&mut r).await.unwrap(), MODE_PASSWORD);
            let key = password_host_finish(&mut r, "correct horse", &host.intro)
                .await
                .unwrap();
            let crypto = ChannelCrypto::new(&key);
            let (kind, data) = read_record(&mut r, &crypto).await.unwrap();
            assert_eq!(kind, KIND_JSON);
            assert_eq!(data, b"hello");
            write_record(&mut w, &crypto, KIND_FRAME, b"frame").await.unwrap();
        });
        let (mut r, mut w) = tokio::io::split(&mut client);
        let intro = read_intro(&mut r).await.unwrap();
        let key = password_viewer_finish(&mut w, "correct horse", &intro)
            .await
            .unwrap();
        let crypto = ChannelCrypto::new(&key);
        write_record(&mut w, &crypto, KIND_JSON, b"hello").await.unwrap();
        let (kind, data) = read_record(&mut r, &crypto).await.unwrap();
        assert_eq!(kind, KIND_FRAME);
        assert_eq!(data, b"frame");
        server_task.await.unwrap();
    }

    #[test]
    fn password_proof_is_bound_to_the_intro() {
        let secret = EphemeralSecret::random_from_rng(OsRng);
        let host_public = PublicKey::from(&secret).to_bytes();
        let intro = Intro {
            salt: [9u8; 16],
            host_public,
        };
        let proof = password_proof("correct horse battery", &intro);
        assert!(verify_password_proof(
            "correct horse battery",
            &intro,
            &proof
        ));
        assert!(!verify_password_proof("wrong password", &intro, &proof));
        assert!(!verify_password_proof(
            "correct horse battery",
            &Intro {
                salt: [10u8; 16],
                host_public,
            },
            &proof
        ));
        assert!(!verify_password_proof(
            "correct horse battery",
            &intro,
            &proof[..31]
        ));
    }

    #[tokio::test]
    async fn wrong_password_fails() {
        let (mut client, server) = duplex(4096);
        let server_task = tokio::spawn(async move {
            let (mut r, mut w) = tokio::io::split(server);
            let host = write_intro(&mut w).await.unwrap();
            assert_eq!(read_mode(&mut r).await.unwrap(), MODE_PASSWORD);
            password_host_finish(&mut r, "right", &host.intro).await
        });
        let (mut r, mut w) = tokio::io::split(&mut client);
        let intro = read_intro(&mut r).await.unwrap();
        password_viewer_finish(&mut w, "wrong", &intro).await.unwrap();
        assert!(matches!(
            server_task.await.unwrap(),
            Err(CryptoError::Authentication)
        ));
    }

    #[tokio::test]
    async fn approval_handshake_derives_same_key_and_code() {
        let (mut client, server) = duplex(4096);
        let server_task = tokio::spawn(async move {
            let (mut r, mut w) = tokio::io::split(server);
            let host = write_intro(&mut w).await.unwrap();
            assert_eq!(read_mode(&mut r).await.unwrap(), MODE_APPROVAL);
            let keys = approval_host_finish(&mut r, &mut w, host).await.unwrap();
            (keys.key, keys.code)
        });
        let (mut r, mut w) = tokio::io::split(&mut client);
        let intro = read_intro(&mut r).await.unwrap();
        let keys = approval_viewer_finish(&mut r, &mut w, &intro)
            .await
            .unwrap();
        let (host_key, host_code) = server_task.await.unwrap();
        assert_eq!(keys.key, host_key);
        assert_eq!(keys.code, host_code);
        assert_eq!(keys.code.len(), 6);
    }

    #[test]
    fn tampering_is_rejected() {
        let crypto = ChannelCrypto::new(&[3u8; 32]);
        let (mut ciphertext, nonce) = crypto.seal(KIND_JSON, b"payload").unwrap();
        ciphertext[0] ^= 0x55;
        assert!(crypto.open(KIND_JSON, &nonce, &ciphertext).is_err());
        assert!(crypto.open(KIND_FRAME, &nonce, &ciphertext).is_err());
    }
}
