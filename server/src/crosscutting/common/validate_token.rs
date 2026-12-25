use crate::crosscutting::http_server::{HTTPMiddleware, HTTPRequest, HTTPResponse};

/// Only who knows the token can continue. It is optional: the network should already be closed to the rest
pub struct ValidateToken {
    token: String,
}

impl ValidateToken {
    pub fn new(token: String) -> ValidateToken {
        ValidateToken { token }
    }
}

impl HTTPMiddleware for ValidateToken {
    fn handle(&self, request: &mut HTTPRequest) -> Option<HTTPResponse> {
        let header = request.header("authorization").unwrap_or_default();
        let received = header.strip_prefix("Bearer ").unwrap_or_default();

        if !is_same(received.as_bytes(), self.token.as_bytes()) {
            return Some(HTTPResponse::unauthorized());
        }

        None
    }
}

/// Always takes the same time, so nobody can guess the token letter by letter
fn is_same(left: &[u8], right: &[u8]) -> bool {
    let different = left.iter().zip(right).fold(0, |result, (a, b)| result | (a ^ b));

    left.len() == right.len() && different == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_compare_all_of_it() {
        assert!(is_same(b"secret", b"secret"));

        for wrong in ["", "secre", "secret1", "Secret"] {
            assert!(!is_same(wrong.as_bytes(), b"secret"), "{wrong}");
        }
    }
}
