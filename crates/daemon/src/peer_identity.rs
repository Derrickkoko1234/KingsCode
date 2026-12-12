//! Persistent daemon identity and the signed message used in peer descriptor probes.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use kingscode_core::CoreStore;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::DaemonError;

const CHALLENGE_BYTES: usize = 32;
const CHALLENGE_ENCODED_BYTES: usize = 43;
const PROOF_DOMAIN: &[u8] = b"kingscode-peer-identity-v1\0";

pub(crate) type PeerChallenge = [u8; CHALLENGE_BYTES];

/// A daemon's signing key. Deliberately has no debug or serialization implementation.
pub(crate) struct PeerIdentity(Ed25519KeyPair);

impl PeerIdentity {
    /// Loads the persisted key, generating it only for an environment with no identity yet.
    /// Returns a startup error if the key cannot be stored or parsed.
    pub(crate) async fn load_or_create(store: &CoreStore) -> Result<Self, DaemonError> {
        let pkcs8 = match store.load_peer_identity_pkcs8().await {
            Ok(Some(pkcs8)) => pkcs8,
            Ok(None) => {
                let generated = match Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()) {
                    Ok(generated) => generated,
                    Err(_) => {
                        return Err(DaemonError::Internal(
                            "could not generate peer identity".to_string(),
                        ));
                    }
                };
                match store
                    .initialize_peer_identity_pkcs8(generated.as_ref())
                    .await
                {
                    Ok(pkcs8) => pkcs8,
                    Err(err) => return Err(DaemonError::Core(err)),
                }
            }
            Err(err) => return Err(DaemonError::Core(err)),
        };
        match Ed25519KeyPair::from_pkcs8(&pkcs8) {
            Ok(key_pair) => Ok(Self(key_pair)),
            Err(_) => Err(DaemonError::Internal(
                "invalid persisted peer identity".to_string(),
            )),
        }
    }

    /// Returns the raw Ed25519 public key encoded as unpadded base64url.
    pub(crate) fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0.public_key().as_ref())
    }

    /// Signs a challenge for this environment ID and the Host received by the daemon.
    pub(crate) fn sign(
        &self,
        environment_id: &str,
        host: &[u8],
        challenge: &PeerChallenge,
    ) -> String {
        let message = proof_message(environment_id, host, challenge);
        URL_SAFE_NO_PAD.encode(self.0.sign(&message).as_ref())
    }

    /// Signs the versioned canonical bytes of an outbound push request.
    pub(crate) fn sign_push_request(&self, message: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(self.0.sign(message).as_ref())
    }
}

/// Generates an independent challenge or returns an error if the system RNG is unavailable.
pub(crate) fn generate_challenge() -> Result<PeerChallenge, ring::error::Unspecified> {
    let mut challenge = [0; CHALLENGE_BYTES];
    SystemRandom::new().fill(&mut challenge).map(|()| challenge)
}

/// Accepts only the canonical unpadded base64url encoding of exactly 32 bytes.
pub(crate) fn decode_challenge(encoded: &str) -> Option<PeerChallenge> {
    if encoded.len() != CHALLENGE_ENCODED_BYTES {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(encoded).ok();
    bytes.and_then(|bytes| bytes.try_into().ok())
}

/// Verifies an encoded proof against the supplied public key and exact request binding.
pub(crate) fn verify_proof(
    public_key: &str,
    proof: &str,
    environment_id: &str,
    host: &[u8],
    challenge: &PeerChallenge,
) -> bool {
    let (Ok(public_key), Ok(proof)) = (
        URL_SAFE_NO_PAD.decode(public_key),
        URL_SAFE_NO_PAD.decode(proof),
    ) else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&proof_message(environment_id, host, challenge), &proof)
        .is_ok()
}

fn proof_message(environment_id: &str, host: &[u8], challenge: &PeerChallenge) -> Vec<u8> {
    [
        PROOF_DOMAIN,
        environment_id.as_bytes(),
        b"\0",
        host,
        b"\0",
        challenge,
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_identity() -> PeerIdentity {
        let Ok(pkcs8) = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()) else {
            panic!("generate test key");
        };
        let Ok(key_pair) = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()) else {
            panic!("parse test key");
        };
        PeerIdentity(key_pair)
    }

    #[test]
    fn signs_push_request_with_the_documented_ed25519_vector() {
        let Ok(seed) = URL_SAFE_NO_PAD.decode("nWGxne_9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A") else {
            panic!("decode example test seed");
        };
        let Ok(key_pair) = Ed25519KeyPair::from_seed_unchecked(&seed) else {
            panic!("parse example test key");
        };
        let identity = PeerIdentity(key_pair);
        assert_eq!(
            identity.public_key(),
            "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"
        );
        assert_eq!(
            identity.sign_push_request(
                b"kingscode-push-v1\nPOST\n/v1/push\nhttps://push.example.org\n1797000000\n33333333-3333-4333-8333-333333333333\n-_wUJci83Tp8ABbe57bKOlg5XUfxMdgRKv7Skb4YFj4",
            ),
            "o2Fh1t29CW_vUERQfEzvGc50qOlNcC1eg5d8OHQPb-aSSDqhvCLb5gb7luYaD7JVu04u8t9y-VqIqjnT8uwZBw",
        );
    }

    #[test]
    fn proof_binds_key_environment_host_and_nonce() {
        let identity = test_identity();
        let key = identity.public_key();
        let environment = "environment-id";
        let host = b"[::1]:3773";
        let challenge = [7; CHALLENGE_BYTES];
        let proof = identity.sign(environment, host, &challenge);

        let message = [
            b"kingscode-peer-identity-v1\0environment-id\0[::1]:3773\0".as_slice(),
            &challenge,
        ]
        .concat();
        let (Ok(raw_key), Ok(raw_proof)) =
            (URL_SAFE_NO_PAD.decode(&key), URL_SAFE_NO_PAD.decode(&proof))
        else {
            panic!("decode test proof");
        };
        assert!(
            UnparsedPublicKey::new(&ED25519, raw_key)
                .verify(&message, &raw_proof)
                .is_ok()
        );
        assert!(verify_proof(&key, &proof, environment, host, &challenge));
        assert!(!verify_proof(
            &test_identity().public_key(),
            &proof,
            environment,
            host,
            &challenge
        ));
        assert!(!verify_proof(
            &key,
            &proof,
            "other-environment",
            host,
            &challenge
        ));
        assert!(!verify_proof(
            &key,
            &proof,
            environment,
            b"[::1]:3774",
            &challenge
        ));
        assert!(!verify_proof(
            &key,
            &proof,
            environment,
            host,
            &[8; CHALLENGE_BYTES]
        ));
    }

    #[test]
    fn rejects_malformed_challenges() {
        let challenge = [7; CHALLENGE_BYTES];
        let encoded = URL_SAFE_NO_PAD.encode(challenge);
        assert_eq!(decode_challenge(&encoded), Some(challenge));
        for invalid in [
            String::new(),
            URL_SAFE_NO_PAD.encode([7; CHALLENGE_BYTES - 1]),
            URL_SAFE_NO_PAD.encode([7; CHALLENGE_BYTES + 1]),
            format!("{encoded}="),
            "+".repeat(CHALLENGE_ENCODED_BYTES),
        ] {
            assert_eq!(decode_challenge(&invalid), None);
        }
    }
}
