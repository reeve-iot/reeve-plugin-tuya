use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::Fields;
use crate::frame::{CONTROL, HEARTBEAT, NEW_CONTROL, NEW_QUERY, QUERY, REFRESH, Version};

const ASKED_BY_NUMBER: [std::ops::RangeInclusive<u8>; 2] = [1..=9, 18..=25];

pub(crate) struct Request {
    pub command: u32,
    pub text: Vec<u8>,
}

fn request(command: u32, body: &Value) -> Request {
    Request { command, text: body.to_string().into_bytes() }
}

pub(crate) fn query(id: &str, version: Version) -> Request {
    if version.has_sessions() {
        request(NEW_QUERY, &json!({}))
    } else {
        request(QUERY, &json!({"gwId": id, "devId": id, "uid": id, "t": now().to_string()}))
    }
}

pub(crate) fn query_by_number(id: &str) -> Request {
    let points: Fields = ASKED_BY_NUMBER.into_iter().flatten().map(|point| (point.to_string(), Value::Null)).collect();
    request(NEW_CONTROL, &json!({"devId": id, "uid": id, "t": now().to_string(), "dps": points}))
}

pub(crate) fn control(id: &str, version: Version, points: &Fields) -> Request {
    if version.has_sessions() {
        request(NEW_CONTROL, &json!({"protocol": 5, "t": now(), "data": {"dps": points}}))
    } else {
        request(CONTROL, &json!({"devId": id, "uid": id, "t": now().to_string(), "dps": points}))
    }
}

pub(crate) fn heartbeat(id: &str) -> Request {
    request(HEARTBEAT, &json!({"gwId": id, "devId": id}))
}

pub(crate) fn refresh(points: &[u8]) -> Request {
    request(REFRESH, &json!({"dpId": points}))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}
