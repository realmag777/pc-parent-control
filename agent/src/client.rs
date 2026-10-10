//! Talks to the parent's control server over HTTPS (HTTP for the local Docker
//! test). The agent only ever polls; it never opens a listening port.

use crate::state::Directive;

pub struct ServerClient {
    base: String,
    device_id: String,
    token: String,
    agent: ureq::Agent,
}

impl ServerClient {
    pub fn new(server_url: &str, device_id: &str, token: &str) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(15))
            .build();
        ServerClient {
            base: server_url.trim_end_matches('/').to_string(),
            device_id: device_id.to_string(),
            token: token.to_string(),
            agent,
        }
    }

    /// GET the current directive. Returns Err on any network/parse failure so
    /// the caller can fall back to the local schedule + emergency code.
    pub fn fetch_directive(&self) -> Result<Directive, String> {
        let url = format!("{}/api/v1/device/{}/directive", self.base, self.device_id);
        let resp = self
            .agent
            .get(&url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .call()
            .map_err(|e| format!("request failed: {e}"))?;
        let d: Directive = resp
            .into_json()
            .map_err(|e| format!("bad json: {e}"))?;
        Ok(d)
    }

    /// Report current state back to the server (best effort).
    pub fn heartbeat(&self, locked: bool, version: u64) {
        let url = format!("{}/api/v1/device/{}/heartbeat", self.base, self.device_id);
        let _ = self
            .agent
            .post(&url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .send_json(ureq::json!({
                "locked": locked,
                "agent_version": env!("CARGO_PKG_VERSION"),
                "config_version": version,
            }));
    }
}
