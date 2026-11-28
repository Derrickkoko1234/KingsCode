//! Per-launch 256-bit random token generation and constant-time comparison.

use std::fmt::Write;

use subtle::ConstantTimeEq;

use crate::DaemonError;

/// Per-launch secret token protecting local HTTP and WebSocket endpoints.
#[derive(Clone)]
pub struct LaunchToken {
    token: String,
}

impl LaunchToken {
    /// Generates a fresh 256-bit cryptographically random hex token.
    pub fn generate() -> Result<Self, DaemonError> {
        let mut bytes = [0u8; 32];
        if let Err(err) = getrandom::fill(&mut bytes) {
            return Err(DaemonError::Internal(format!(
                "failed to generate random launch token: {err}"
            )));
        }
        let mut hex = String::with_capacity(64);
        for byte in bytes {
            if let Err(err) = write!(hex, "{byte:02x}") {
                return Err(DaemonError::Internal(format!(
                    "failed to encode launch token: {err}"
                )));
            }
        }
        Ok(Self { token: hex })
    }

    /// Creates a `LaunchToken` from an explicit string (primarily for tests).
    pub fn from_string(token: String) -> Self {
        Self { token }
    }

    pub fn as_str(&self) -> &str {
        &self.token
    }

    /// Compares `candidate` against this token in constant time.
    pub fn verify_constant_time(&self, candidate: &str) -> bool {
        let expected = self.token.as_bytes();
        let actual = candidate.as_bytes();
        if expected.len() != actual.len() {
            return false;
        }
        bool::from(expected.ct_eq(actual))
    }

    /// Verifies an HTTP `Authorization: Bearer <token>` header value in constant time.
    pub fn verify_bearer_header(&self, header_value: &str) -> bool {
        let Some(token_part) = header_value.strip_prefix("Bearer ") else {
            return false;
        };
        self.verify_constant_time(token_part.trim())
    }
}
