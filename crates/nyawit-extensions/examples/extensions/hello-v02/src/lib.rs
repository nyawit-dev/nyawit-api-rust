//! Starter `api-version = "0.2.0"` Component Model extension using `nyawit-extension-api`.

use nyawit_extension_api::{Extension, Header, SignRequest, SignResult, register_extension};

struct HelloV02;

impl Extension for HelloV02 {
    fn new() -> Self {
        Self
    }

    fn sign_request(&self, request: SignRequest) -> Result<SignResult, String> {
        Ok(SignResult {
            headers: vec![Header::new("X-Hello-Method", request.method)],
        })
    }
}

register_extension!(HelloV02);
