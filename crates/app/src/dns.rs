//! A single uncached name lookup through the DNS provider chosen in the
//! settings (DNS over HTTPS, RFC 8484), for Settings > Connections.

use crate::settings;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const HOST: &str = "broker.emqx.io";
const TIMEOUT: Duration = Duration::from_secs(5);

/// Wire format of "A record of `host`".
fn query(host: &str) -> Vec<u8> {
    let mut q = vec![0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in host.split('.').filter(|l| !l.is_empty() && l.len() < 64) {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    q
}

/// Number of answer records, or the server's error code.
fn answers(resp: &[u8]) -> Result<u16, String> {
    if resp.len() < 12 || resp[2] & 0x80 == 0 {
        return Err("invalid response".into());
    }
    match resp[3] & 0x0f {
        0 => Ok(u16::from_be_bytes([resp[6], resp[7]])),
        3 => Err("ERR_NAME_NOT_RESOLVED".into()),
        code => Err(format!("DNS error {code}")),
    }
}

async fn over_https(servers: &[&str]) -> Result<u16, String> {
    let client = reqwest::Client::builder().timeout(TIMEOUT).build().map_err(|e| e.to_string())?;
    let mut last = String::from("no server");
    for url in servers {
        let sent = client
            .post(*url)
            .header("content-type", "application/dns-message")
            .header("accept", "application/dns-message")
            .body(query(HOST))
            .send()
            .await
            .and_then(|r| r.error_for_status());
        match sent {
            Ok(r) => match r.bytes().await {
                Ok(b) => return answers(&b),
                Err(e) => last = e.without_url().to_string(),
            },
            Err(e) => last = e.without_url().to_string(),
        }
    }
    Err(last)
}

async fn system() -> Result<u16, String> {
    let list = tokio::net::lookup_host((HOST, 443)).await.map_err(|e| e.to_string())?;
    Ok(list.count().min(u16::MAX as usize) as u16)
}

pub async fn check() -> Value {
    let provider = settings::dns_provider();
    let servers = settings::dns_servers(&provider);
    let start = Instant::now();
    let work = async {
        if servers.is_empty() {
            system().await
        } else {
            over_https(servers).await
        }
    };
    let result = tokio::time::timeout(TIMEOUT, work).await.unwrap_or_else(|_| Err("timeout".into()));
    let (ok, error) = match result {
        Ok(0) => (false, json!("empty")),
        Ok(_) => (true, Value::Null),
        Err(e) => (false, json!(e.chars().take(120).collect::<String>())),
    };
    json!({ "provider": provider, "ok": ok, "ms": start.elapsed().as_millis() as u64, "error": error })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format() {
        assert_eq!(query("a.io"), [0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'i', b'o', 0, 0, 1, 0, 1]);
        assert_eq!(answers(&[0, 0, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0]), Ok(2));
        assert!(answers(&[0, 0, 0x81, 0x83, 0, 1, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(answers(b"<html>").is_err());
    }
}
