//! ArkPet Relay binary/text WebSocket frame codec (`64 KiB` raw chunks, 0 base64).
//! Binary format: `[4-byte u32 BE header_len][UTF-8 JSON header][raw payload bytes]`.

use serde_json::{json, Value};

pub(crate) const RELAY_CHUNK_BYTES: usize = 64 * 1024;
pub(crate) const RELAY_MAX_FRAME_BYTES: usize = 128 * 1024;
pub(crate) const RELAY_MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const RELAY_PING_INTERVAL_SECS: u64 = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RelayInboundFrame {
    Head {
        id: String,
        method: String,
        path: String,
        query: String,
        headers: Vec<(String, String)>,
        has_body: bool,
        initial_chunk: Vec<u8>,
    },
    Chunk {
        id: String,
        done: bool,
        data: Vec<u8>,
    },
    Cancel {
        id: String,
    },
}

pub(crate) fn encode_binary_frame(header: &Value, payload: &[u8]) -> Result<Vec<u8>, String> {
    let hdr_bytes = serde_json::to_vec(header).map_err(|e| format!("header json error: {e}"))?;
    let total = 4usize
        .checked_add(hdr_bytes.len())
        .and_then(|n| n.checked_add(payload.len()))
        .ok_or_else(|| "relay frame size overflow".to_string())?;
    if total > RELAY_MAX_FRAME_BYTES {
        return Err(format!("relay frame too large: {total} > {RELAY_MAX_FRAME_BYTES}"));
    }
    let hdr_len = u32::try_from(hdr_bytes.len())
        .map_err(|_| "relay header length overflow".to_string())?;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&hdr_len.to_be_bytes());
    out.extend_from_slice(&hdr_bytes);
    out.extend_from_slice(payload);
    Ok(out)
}

pub(crate) fn encode_res_head(
    id: &str,
    status: u16,
    headers: &[(String, String)],
    stream: bool,
) -> Result<Vec<u8>, String> {
    let hdr = json!({
        "t": "res_head",
        "id": id,
        "status": status,
        "headers": headers,
        "stream": stream,
    });
    encode_binary_frame(&hdr, &[])
}

pub(crate) fn encode_res_chunk(id: &str, done: bool, data: &[u8]) -> Result<Vec<u8>, String> {
    let hdr = json!({
        "t": "res_chunk",
        "id": id,
        "done": done,
    });
    encode_binary_frame(&hdr, data)
}

pub(crate) fn encode_res_err(id: &str, status: u16, msg: &str) -> String {
    json!({
        "t": "res_err",
        "id": id,
        "status": status,
        "msg": msg,
    })
    .to_string()
}

pub(crate) fn decode_binary_frame(frame: &[u8]) -> Result<RelayInboundFrame, String> {
    if frame.len() < 4 {
        return Err("relay binary frame shorter than 4 bytes".into());
    }
    if frame.len() > RELAY_MAX_FRAME_BYTES {
        return Err(format!(
            "relay binary frame exceeds cap: {} > {}",
            frame.len(),
            RELAY_MAX_FRAME_BYTES
        ));
    }
    let hdr_len = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    if hdr_len == 0 || 4usize.saturating_add(hdr_len) > frame.len() {
        return Err("invalid relay binary frame header length".into());
    }
    let hdr_slice = &frame[4..4 + hdr_len];
    let payload = frame[4 + hdr_len..].to_vec();
    let hdr_val: Value =
        serde_json::from_slice(hdr_slice).map_err(|e| format!("invalid relay header json: {e}"))?;
    let t = hdr_val.get("t").and_then(|v| v.as_str()).unwrap_or("");
    let id = hdr_val
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing relay frame id".to_string())?
        .to_string();

    match t {
        "req_head" => {
            let method = hdr_val
                .get("method")
                .and_then(|v| v.as_str())
                .unwrap_or("GET")
                .to_string();
            let path = hdr_val
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("/")
                .to_string();
            let query = hdr_val
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let has_body = hdr_val
                .get("hasBody")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut headers = Vec::new();
            if let Some(arr) = hdr_val.get("headers").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(pair) = item.as_array() {
                        if let (Some(k), Some(v)) = (
                            pair.first().and_then(|x| x.as_str()),
                            pair.get(1).and_then(|x| x.as_str()),
                        ) {
                            headers.push((k.to_string(), v.to_string()));
                        }
                    }
                }
            }
            Ok(RelayInboundFrame::Head {
                id,
                method,
                path,
                query,
                headers,
                has_body,
                initial_chunk: payload,
            })
        }
        "req_chunk" => {
            let done = hdr_val
                .get("done")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            Ok(RelayInboundFrame::Chunk {
                id,
                done,
                data: payload,
            })
        }
        other => Err(format!("unknown relay binary frame type: {other}")),
    }
}

pub(crate) fn decode_text_frame(text: &str) -> Result<Option<RelayInboundFrame>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "pong" || trimmed == "ping" {
        return Ok(None);
    }
    let val: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("invalid relay text json: {e}"))?;
    match val.get("t").and_then(|v| v.as_str()).unwrap_or("") {
        "req_cancel" => {
            let id = val
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "req_cancel missing id".to_string())?
                .to_string();
            Ok(Some(RelayInboundFrame::Cancel { id }))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_req_head_and_chunk_and_cancel() {
        let head_hdr = json!({
            "t": "req_head",
            "id": "r-1",
            "method": "POST",
            "path": "/mcp",
            "query": "detail=1",
            "headers": [["content-type", "application/json"], ["x-note", "Xin chào"]],
            "hasBody": true
        });
        let raw_head = encode_binary_frame(&head_hdr, b"{\"k\":\"v\"}").expect("encode head");
        let parsed = decode_binary_frame(&raw_head).expect("decode head");
        assert_eq!(
            parsed,
            RelayInboundFrame::Head {
                id: "r-1".into(),
                method: "POST".into(),
                path: "/mcp".into(),
                query: "detail=1".into(),
                headers: vec![
                    ("content-type".into(), "application/json".into()),
                    ("x-note".into(), "Xin chào".into()),
                ],
                has_body: true,
                initial_chunk: b"{\"k\":\"v\"}".to_vec(),
            }
        );

        let big = vec![0xABu8; RELAY_CHUNK_BYTES];
        let chunk_hdr = json!({ "t": "req_chunk", "id": "r-1", "done": true });
        let raw_chunk = encode_binary_frame(&chunk_hdr, &big).expect("encode 64k chunk");
        match decode_binary_frame(&raw_chunk).expect("decode 64k chunk") {
            RelayInboundFrame::Chunk { id, done, data } => {
                assert_eq!(id, "r-1");
                assert!(done);
                assert_eq!(data.len(), RELAY_CHUNK_BYTES);
                assert_eq!(data[0], 0xAB);
            }
            other => panic!("unexpected frame: {other:?}"),
        }

        assert_eq!(
            decode_text_frame("pong").expect("pong"),
            None
        );
        assert_eq!(
            decode_text_frame(r#"{"t":"req_cancel","id":"r-1"}"#).expect("cancel"),
            Some(RelayInboundFrame::Cancel { id: "r-1".into() })
        );
    }

    #[test]
    fn encode_res_frames_and_reject_malformed_or_oversized() {
        let rh = encode_res_head("r-2", 200, &[("content-type".into(), "text/event-stream".into())], true)
            .expect("res_head");
        let hdr_len = u32::from_be_bytes([rh[0], rh[1], rh[2], rh[3]]) as usize;
        let hv: Value = serde_json::from_slice(&rh[4..4 + hdr_len]).expect("hdr json");
        assert_eq!(hv["t"], "res_head");
        assert_eq!(hv["status"], 200);
        assert_eq!(hv["stream"], true);

        let rc = encode_res_chunk("r-2", false, b"data: hi\n\n").expect("res_chunk");
        assert!(rc.len() > 14);
        assert!(encode_res_err("r-2", 502, "boom").contains("\"res_err\""));

        assert!(decode_binary_frame(&[]).is_err());
        assert!(decode_binary_frame(&[0, 0, 0, 0]).is_err());
        assert!(decode_binary_frame(&[0, 0, 0, 99, b'{']).is_err());
        assert!(decode_binary_frame(&[0, 0, 0, 2, b'x', b'y']).is_err());
        assert!(encode_binary_frame(&json!({"t":"res_chunk","id":"x"}), &vec![0u8; RELAY_MAX_FRAME_BYTES]).is_err());
    }
}
