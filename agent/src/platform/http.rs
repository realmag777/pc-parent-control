//! HTTP transport on ureq: no redirects (a 301 turns POST into GET), no proxy,
//! 10 s timeout, bounded response size. Lessons from vigil bugs #132 and the
//! redirect issue.

use std::io::Read;
use std::time::Duration;

use crate::core::agent::{HttpResponse, Transport};

pub struct UreqTransport {
    agent: ureq::Agent,
}

impl Default for UreqTransport {
    fn default() -> Self {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(10))
            .try_proxy_from_env(false)
            .build();
        UreqTransport { agent }
    }
}

fn to_response(r: ureq::Response) -> Result<HttpResponse, String> {
    let status = r.status();
    let headers = r
        .headers_names()
        .into_iter()
        .filter_map(|n| r.header(&n).map(|v| (n.clone(), v.to_string())))
        .collect();
    let mut body = Vec::new();
    r.into_reader().take(64 * 1024 + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
    Ok(HttpResponse { status, headers, body })
}

impl Transport for UreqTransport {
    fn post(&mut self, url: &str, headers: &[(&str, String)], body: &[u8]) -> Result<HttpResponse, String> {
        let mut req = self.agent.post(url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        match req.send_bytes(body) {
            Ok(r) => to_response(r),
            Err(ureq::Error::Status(_, r)) => to_response(r),
            Err(e) => Err(e.to_string()),
        }
    }
}
