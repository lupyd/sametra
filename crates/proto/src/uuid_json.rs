//! Event ids in JSON as UUID strings (`0190a3b2-6c1e-7a4f-9d2e-1c3b5a7f9e01`), so
//! people and agents can read and paste them. Only the JSON edge (CLI, MCP) uses
//! this; the network and the API carry the 16 bytes themselves. Decoding also
//! accepts 32 hex characters without dashes, and "" for none.

use crate::event::Id;
use serde::{Deserialize, Deserializer, Serializer};

fn text(b: &[u8]) -> String {
    match <[u8; 16]>::try_from(b) {
        Ok(a) => Id(a).hex(),
        Err(_) => crate::b64::encode(b), // not an id: keep it readable rather than fail
    }
}
fn parse<E: serde::de::Error>(s: &str) -> Result<Vec<u8>, E> {
    if s.is_empty() {
        return Ok(vec![]);
    }
    Id::from_hex(s).map(|id| id.0.to_vec()).ok_or_else(|| {
        E::custom(format!(
            "'{s}' is not an id (a UUID such as 0190a3b2-6c1e-7a4f-9d2e-1c3b5a7f9e01)"
        ))
    })
}

pub fn serialize<S: Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
    if b.is_empty() {
        return s.serialize_str("");
    }
    s.serialize_str(&text(b))
}
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    parse(&String::deserialize(d)?)
}

pub mod many {
    use super::*;
    use serde::ser::SerializeSeq;
    pub fn serialize<S: Serializer>(v: &[Vec<u8>], s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(v.len()))?;
        for b in v {
            seq.serialize_element(&text(b))?;
        }
        seq.end()
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Vec<u8>>, D::Error> {
        Vec::<String>::deserialize(d)?
            .iter()
            .map(|s| parse(s))
            .collect()
    }
}
