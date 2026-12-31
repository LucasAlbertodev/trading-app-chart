//! The error every API route answers with: `{ "error": message }` and a status.

#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    /// What the Node server answers when an upstream call throws without a status.
    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self::new(502, message)
    }
}
