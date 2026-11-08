//! Minimal MQTT 3.1.1 codec (the subset mqtt.js was used for): CONNECT,
//! PUBLISH (QoS 0/1, retain), PUBACK, SUBSCRIBE, UNSUBSCRIBE, PING,
//! DISCONNECT. The transport (WebSocket, sub-protocol "mqtt") lives in the UI.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    ConnAck { session_present: bool, code: u8 },
    Publish { topic: String, payload: Vec<u8>, qos: u8, retain: bool, dup: bool, packet_id: Option<u16> },
    PubAck { packet_id: u16 },
    SubAck { packet_id: u16, granted: Vec<u8> },
    UnsubAck { packet_id: u16 },
    PingResp,
    Other(u8),
}

fn push_len(out: &mut Vec<u8>, mut len: usize) {
    loop {
        let mut byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if len == 0 {
            break;
        }
    }
}

fn push_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    out.extend_from_slice(b);
}

fn frame(header: u8, body: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(header);
    push_len(&mut out, body.len());
    out.extend_from_slice(&body);
    out
}

pub fn connect(client_id: &str, keepalive_secs: u16, clean: bool) -> Vec<u8> {
    let mut body = Vec::new();
    push_str(&mut body, "MQTT");
    body.push(4); // protocol level 3.1.1
    body.push(if clean { 0x02 } else { 0x00 });
    body.extend_from_slice(&keepalive_secs.to_be_bytes());
    push_str(&mut body, client_id);
    frame(0x10, body)
}

pub fn publish(topic: &str, payload: &[u8], qos: u8, retain: bool, packet_id: u16) -> Vec<u8> {
    let mut body = Vec::with_capacity(topic.len() + payload.len() + 4);
    push_str(&mut body, topic);
    if qos > 0 {
        body.extend_from_slice(&packet_id.to_be_bytes());
    }
    body.extend_from_slice(payload);
    frame(0x30 | ((qos.min(1)) << 1) | u8::from(retain), body)
}

pub fn puback(packet_id: u16) -> Vec<u8> {
    frame(0x40, packet_id.to_be_bytes().to_vec())
}

pub fn subscribe(packet_id: u16, topics: &[(&str, u8)]) -> Vec<u8> {
    let mut body = packet_id.to_be_bytes().to_vec();
    for (t, q) in topics {
        push_str(&mut body, t);
        body.push((*q).min(1));
    }
    frame(0x82, body)
}

pub fn unsubscribe(packet_id: u16, topics: &[&str]) -> Vec<u8> {
    let mut body = packet_id.to_be_bytes().to_vec();
    for t in topics {
        push_str(&mut body, t);
    }
    frame(0xA2, body)
}

pub fn pingreq() -> Vec<u8> {
    vec![0xC0, 0x00]
}

pub fn disconnect() -> Vec<u8> {
    vec![0xE0, 0x00]
}

/// Incremental decoder: feed WebSocket frames, take complete packets.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Self {
        Decoder { buf: Vec::new() }
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Returns the next complete packet, `Ok(None)` if more data is needed,
    /// `Err` on a malformed stream.
    pub fn next(&mut self) -> Result<Option<Packet>, &'static str> {
        if self.buf.len() < 2 {
            return Ok(None);
        }
        let mut len: usize = 0;
        let mut mult: usize = 1;
        let mut i = 1;
        loop {
            if i >= self.buf.len() {
                return Ok(None);
            }
            if i > 4 {
                return Err("malformed remaining length");
            }
            let b = self.buf[i];
            len += (b & 0x7F) as usize * mult;
            mult *= 128;
            i += 1;
            if b & 0x80 == 0 {
                break;
            }
        }
        if self.buf.len() < i + len {
            return Ok(None);
        }
        let header = self.buf[0];
        let body: Vec<u8> = self.buf[i..i + len].to_vec();
        self.buf.drain(..i + len);
        let kind = header >> 4;
        let u16_at = |b: &[u8], at: usize| -> Result<u16, &'static str> {
            b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]])).ok_or("truncated")
        };
        Ok(Some(match kind {
            2 => Packet::ConnAck { session_present: body.first().is_some_and(|b| b & 1 == 1), code: *body.get(1).unwrap_or(&0) },
            3 => {
                let qos = (header >> 1) & 0x03;
                let tlen = u16_at(&body, 0)? as usize;
                let topic_bytes = body.get(2..2 + tlen).ok_or("truncated topic")?;
                let topic = String::from_utf8_lossy(topic_bytes).to_string();
                let mut at = 2 + tlen;
                let packet_id = if qos > 0 {
                    let id = u16_at(&body, at)?;
                    at += 2;
                    Some(id)
                } else {
                    None
                };
                Packet::Publish {
                    topic,
                    payload: body.get(at..).unwrap_or(&[]).to_vec(),
                    qos,
                    retain: header & 1 == 1,
                    dup: header & 0x08 != 0,
                    packet_id,
                }
            }
            4 => Packet::PubAck { packet_id: u16_at(&body, 0)? },
            9 => Packet::SubAck { packet_id: u16_at(&body, 0)?, granted: body.get(2..).unwrap_or(&[]).to_vec() },
            11 => Packet::UnsubAck { packet_id: u16_at(&body, 0)? },
            13 => Packet::PingResp,
            k => Packet::Other(k),
        }))
    }
}

/// MQTT topic filter matching with `+` and `#` wildcards.
pub fn topic_matches(filter: &str, topic: &str) -> bool {
    let mut f = filter.split('/');
    let mut t = topic.split('/');
    loop {
        match (f.next(), t.next()) {
            (Some("#"), _) => return true,
            (Some("+"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// FNV-1a over topic + payload, as the old multi-broker client used to
/// de-duplicate the copies of a message arriving from several brokers.
pub fn dedupe_key(topic: &str, payload: &[u8]) -> String {
    let mut h: u32 = 2_166_136_261;
    // JS iterated UTF-16 code units of the topic.
    for unit in topic.encode_utf16() {
        h ^= unit as u32;
        h = h.wrapping_mul(16_777_619);
    }
    for b in payload {
        h ^= *b as u32;
        h = h.wrapping_mul(16_777_619);
    }
    format!("{}:{}:{}", topic.encode_utf16().count(), payload.len(), h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_publish() {
        let mut d = Decoder::new();
        let p = publish("teamsync/room/x/y", b"{\"a\":1}", 1, false, 7);
        d.feed(&p[..3]);
        assert_eq!(d.next().unwrap(), None);
        d.feed(&p[3..]);
        match d.next().unwrap().unwrap() {
            Packet::Publish { topic, payload, qos, packet_id, .. } => {
                assert_eq!(topic, "teamsync/room/x/y");
                assert_eq!(payload, b"{\"a\":1}");
                assert_eq!(qos, 1);
                assert_eq!(packet_id, Some(7));
            }
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn large_lengths_and_acks() {
        let big = vec![b'x'; 70_000];
        let p = publish("t", &big, 0, true, 0);
        let mut d = Decoder::new();
        d.feed(&p);
        d.feed(&[0x20, 0x02, 0x00, 0x00, 0xD0, 0x00]);
        assert!(matches!(d.next().unwrap(), Some(Packet::Publish { retain: true, .. })));
        assert_eq!(d.next().unwrap(), Some(Packet::ConnAck { session_present: false, code: 0 }));
        assert_eq!(d.next().unwrap(), Some(Packet::PingResp));
        assert_eq!(d.next().unwrap(), None);
    }

    #[test]
    fn topics() {
        assert!(topic_matches("teamsync/room/r1/#", "teamsync/room/r1/abc/file"));
        assert!(topic_matches("teamsync/dir/v1/+", "teamsync/dir/v1/hash"));
        assert!(!topic_matches("teamsync/dir/v1/+", "teamsync/dir/v1/a/b"));
        assert!(!topic_matches("a/b", "a/c"));
    }
}
