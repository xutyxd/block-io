use crate::crosscutting::http_server::{HTTPMiddleware, HTTPRequest, HTTPResponse};

const MAX_LENGTH: usize = 128;

/// Every request has an id: the one of who sends it, if it has one, joins its logs with ours. Must run first
pub struct RequestId;

impl HTTPMiddleware for RequestId {
    fn handle(&self, request: &mut HTTPRequest) -> Option<HTTPResponse> {
        let received = request.header("x-request-id").filter(|id| is_valid(id));

        if let Some(id) = received {
            request.id = id.to_string();
        }

        None
    }
}

fn is_valid(id: &str) -> bool {
    let is_fine = |letter: char| letter.is_ascii_alphanumeric() || "_.:-".contains(letter);

    !id.is_empty() && id.len() <= MAX_LENGTH && id.chars().all(is_fine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_only_accept_harmless_ids() {
        assert!(is_valid("77142494-f3f5-49fb-b3df-c7a24d2e2f90"));

        for wrong in ["", "with spaces", "\"quotes\"", "ñ", &"a".repeat(129)] {
            assert!(!is_valid(wrong), "{wrong}");
        }
    }
}
