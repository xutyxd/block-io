use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct HealthCheck {
    pub code: u16,
    pub timestamp: String,
    /// Seconds
    pub uptime: f64,
    /// Left out when the server does not run from an image
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}
