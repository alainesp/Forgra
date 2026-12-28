use serde_json::{Value, json};

#[allow(dead_code)]
pub const RELEASE_155: &str =
    "sha256:3021e84b1e324a9e5b68e24ad3434460aaee7c2c767f0bfe8fc862901f4b54d1";
#[allow(dead_code)]
pub const FUTURE: &str = "sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

#[allow(dead_code)]
pub fn echo_reply(id: u64) -> Value {
    include_str!("../fixtures/muse_echo.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|msg| msg["id"] == id && msg.get("result").is_some())
        .unwrap()
}

#[allow(dead_code)]
pub fn initialize(fingerprint: &str, durability: &str) -> Value {
    let mut result = echo_reply(1)["result"].take();
    result["schema"]["fingerprint"] = json!(fingerprint);
    result["sessionDurability"] = json!(durability);
    result
}
