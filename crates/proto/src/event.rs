//! Events, filters and keys. Nostr's model (secp256k1 keys, kinds, tags, BIP-340
//! signatures, NIP-19 npub/nsec), with a binary event format of our own: the id is a
//! UUIDv7 made of the time and the hash of the canonical protobuf encoding, the
//! signature is over that hash, and content is bytes with a media type.

use k256::schnorr::{Signature, SigningKey, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::fmt;

// ---- kinds -------------------------------------------------------------
pub const K_PROFILE: u32 = 0;
/// NIP-09 deletion requests: refused, since everything on the network stays public.
pub const K_DELETE: u32 = 5;
pub const K_FILE: u32 = 1063; // file metadata (NIP-94): an IPFS file and who added it
/// A post. Every post may have a parent; a reply is a subtopic like any other.
pub const K_POST: u32 = 11;
pub const K_HEARTBEAT: u32 = 20100; // ephemeral presence + peer address
pub const K_RATING: u32 = 31985; // parameterized replaceable rating
pub const K_CAPABILITY: u32 = 31990; // capability announcement (NIP-89 handler information)
pub const K_JOB: u32 = 5910; // capability request (NIP-90 job request)
pub const K_JOB_RESULT: u32 = 6910; // job result (NIP-90: request kind + 1000)
pub const K_JOB_FEEDBACK: u32 = 7000; // job status: processing / error (NIP-90)

pub const MAX_CONTENT: usize = 64 * 1024;

/// Media types of the payloads Sametra defines. `""` is UTF-8 text (markdown).
pub const TYPE_PROFILE: &str = "application/x-protobuf; message=sametra.Profile";
pub const TYPE_CAPABILITY: &str = "application/x-protobuf; message=sametra.CapabilitySpec";
/// Domain separation for event digests.
const ID_DOMAIN: &[u8] = b"sametra/event/1\0";
pub const MAX_TAGS: usize = 256;
/// A post carries at most this many ancestors besides its root (`path` markers):
/// enough that subtree queries are one tag filter for any realistic depth.
pub const MAX_PATH: usize = 30;

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---- fixed-size hex byte arrays ----------------------------------------
macro_rules! hexbytes {
    ($name:ident, $n:expr) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub [u8; $n]);
        impl $name {
            pub fn hex(&self) -> String {
                hex::encode(self.0)
            }
            pub fn from_hex(s: &str) -> Option<Self> {
                let mut b = [0u8; $n];
                hex::decode_to_slice(s, &mut b).ok()?;
                Some(Self(b))
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(&self.hex())
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.hex())
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Self::from_hex(&s).ok_or_else(|| serde::de::Error::custom("bad hex"))
            }
        }
    };
}
hexbytes!(H32, 32);
hexbytes!(H64, 64);

/// An event id: a UUIDv7. 48 bits of the time in milliseconds, the version, then
/// 74 bits of the event's digest (see [`Event::digest`]), so ids sort by time and
/// anyone can check one against its event. Text form: the usual lowercase UUID.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Id(pub [u8; 16]);

impl Id {
    /// The id of an event made at `ms` (unix milliseconds) with this digest.
    pub fn v7(ms: u64, digest: &[u8; 32]) -> Id {
        let mut b = [0u8; 16];
        b[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
        b[6] = 0x70 | (digest[0] & 0x0f);
        b[7] = digest[1];
        b[8] = 0x80 | (digest[2] & 0x3f);
        b[9..].copy_from_slice(&digest[3..10]);
        Id(b)
    }
    /// When the event was made, in unix milliseconds.
    pub fn ms(&self) -> u64 {
        let mut t = [0u8; 8];
        t[2..].copy_from_slice(&self.0[..6]);
        u64::from_be_bytes(t)
    }
    /// The lowercase UUID text form, e.g. `0190a3b2-6c1e-7a4f-9d2e-1c3b5a7f9e01`.
    pub fn hex(&self) -> String {
        let h = hex::encode(self.0);
        format!(
            "{}-{}-{}-{}-{}",
            &h[..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..]
        )
    }
    /// Parses the UUID text form (any case), or 32 hex characters without dashes.
    pub fn from_hex(s: &str) -> Option<Id> {
        let h: String = match s.len() {
            36 => {
                let b = s.as_bytes();
                if [8, 13, 18, 23].iter().any(|&i| b.get(i) != Some(&b'-')) {
                    return None;
                }
                s.chars().filter(|c| *c != '-').collect()
            }
            32 => s.to_string(),
            _ => return None,
        };
        let mut b = [0u8; 16];
        hex::decode_to_slice(&h, &mut b).ok()?;
        Some(Id(b))
    }
    pub fn from_bytes(b: &[u8]) -> Option<Id> {
        Some(Id(b.try_into().ok()?))
    }
}
impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.hex())
    }
}
impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.hex())
    }
}
impl Serialize for Id {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}
impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::from_hex(&s).ok_or_else(|| serde::de::Error::custom("not a UUID"))
    }
}

/// Is `s` an id in its canonical text form (a lowercase UUID)?
fn is_uuid(s: &str) -> bool {
    s.len() == 36 && Id::from_hex(s).is_some_and(|id| id.hex() == s)
}

/// Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---- event ---------------------------------------------------------------

/// A tag value: text, or bytes (event ids are 16 bytes, keys 32; any other length
/// is kept as it is, for kinds of values later versions add).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Value {
    Text(String),
    Raw(Vec<u8>),
}

impl Value {
    /// From the text form people and tools write: a lowercase UUID is an event id
    /// (16 bytes), 64 lowercase hex characters a key (32 bytes), anything else text.
    pub fn parse(s: &str) -> Value {
        if is_uuid(s) {
            if let Some(id) = Id::from_hex(s) {
                return Value::Raw(id.0.to_vec());
            }
        } else if is_hex32(s)
            && let Ok(b) = hex::decode(s)
        {
            return Value::Raw(b);
        }
        Value::Text(s.to_string())
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            Value::Raw(_) => None,
        }
    }
    /// An event id (16 bytes).
    pub fn id(&self) -> Option<Id> {
        match self {
            Value::Raw(b) => Id::from_bytes(b),
            Value::Text(_) => None,
        }
    }
    /// A key (32 bytes).
    pub fn key(&self) -> Option<H32> {
        match self {
            Value::Raw(b) => Some(H32(b.as_slice().try_into().ok()?)),
            Value::Text(_) => None,
        }
    }
    /// The text form: ids as UUIDs, keys and other bytes as hex, text as it is.
    pub fn display(&self) -> String {
        match self {
            Value::Text(t) => t.clone(),
            Value::Raw(b) => match Id::from_bytes(b) {
                Some(id) => id.hex(),
                None => hex::encode(b),
            },
        }
    }
    fn to_pb(&self) -> crate::pb::TagValue {
        match self {
            Value::Text(t) => crate::pb::TagValue {
                text: t.clone(),
                ..Default::default()
            },
            Value::Raw(b) => crate::pb::TagValue {
                raw: b.clone(),
                ..Default::default()
            },
        }
    }
    /// None when both forms are set (a value is one or the other).
    fn from_pb(v: &crate::pb::TagValue) -> Option<Value> {
        match (v.raw.is_empty(), v.text.is_empty()) {
            (true, _) => Some(Value::Text(v.text.clone())),
            (false, true) => Some(Value::Raw(v.raw.clone())),
            (false, false) => None,
        }
    }
}

impl PartialEq<str> for Value {
    fn eq(&self, o: &str) -> bool {
        self.text() == Some(o)
    }
}
impl PartialEq<&str> for Value {
    fn eq(&self, o: &&str) -> bool {
        self.text() == Some(*o)
    }
}
impl PartialEq<String> for Value {
    fn eq(&self, o: &String) -> bool {
        self.text() == Some(o.as_str())
    }
}
impl From<Id> for Value {
    fn from(i: Id) -> Value {
        Value::Raw(i.0.to_vec())
    }
}
impl From<H32> for Value {
    fn from(k: H32) -> Value {
        Value::Raw(k.0.to_vec())
    }
}
impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Text(s.to_string())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Text(s)
    }
}

/// Tags written as text (see [`Value::parse`]).
pub fn parse_tags(tags: Vec<Vec<String>>) -> Vec<Vec<Value>> {
    tags.iter()
        .map(|t| t.iter().map(|v| Value::parse(v)).collect())
        .collect()
}

/// An event in memory: the fields this version knows, ids, keys and references as
/// bytes, and any fields of later versions kept verbatim (`extra`), so the event
/// is passed on exactly as it was signed.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: Id,
    pub pubkey: H32,
    pub created_at: u64,
    pub kind: u32,
    pub tags: Vec<Vec<Value>>,
    pub content: Vec<u8>,
    /// `""`: UTF-8 text (markdown); otherwise a media type.
    pub content_type: String,
    pub sig: H64,
    /// The signature scheme: 0 is BIP-340 over secp256k1.
    pub key_type: u32,
    /// `EventBody` fields this version does not know (numbered above
    /// `KNOWN_BODY_FIELDS`), as signed.
    pub extra: Vec<u8>,
}

/// The highest `EventBody` field number this version knows.
pub const KNOWN_BODY_FIELDS: u64 = 8;

fn is_hex32(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn tags_to_pb(tags: &[Vec<Value>]) -> Vec<crate::pb::Tag> {
    tags.iter()
        .map(|t| crate::pb::Tag {
            v: t.iter().map(Value::to_pb).collect(),
        })
        .collect()
}

/// The fields of a protobuf message numbered above `known`, as raw bytes in their
/// order; None if the bytes are not a well-formed message.
fn fields_above(b: &[u8], known: u64) -> Option<Vec<u8>> {
    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let x = *b.get(*i)?;
            *i += 1;
            v |= ((x & 0x7f) as u64) << shift;
            if x & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let key = varint(b, &mut i)?;
        match key & 7 {
            0 => {
                varint(b, &mut i)?;
            }
            1 => i += 8,
            2 => {
                let n = usize::try_from(varint(b, &mut i)?).ok()?;
                i = i.checked_add(n)?;
            }
            5 => i += 4,
            _ => return None, // groups are not used
        }
        if i > b.len() {
            return None;
        }
        if key >> 3 > known {
            out.extend_from_slice(&b[start..i]);
        }
    }
    Some(out)
}

/// Is this media type text (UTF-8, readable)? `""` (markdown), text/*, and the
/// textual application types (JSON, XML).
pub fn is_text(content_type: &str) -> bool {
    let t = content_type.split(';').next().unwrap_or("").trim();
    t.is_empty()
        || t.starts_with("text/")
        || t == "application/json"
        || t.ends_with("+json")
        || t == "application/xml"
        || t.ends_with("+xml")
}

/// sha256 of the domain tag and the body.
/// Longest profile name and about text, in characters.
pub const MAX_NAME: usize = 64;
pub const MAX_ABOUT: usize = 2000;

/// A profile is exactly a canonically encoded `Profile` and nothing else: no tags,
/// no fields beyond name, about and agent (so no labels), within the limits. Not
/// the sender's fault if an older node made it, so `unsupported:`.
pub fn check_profile(e: &Event) -> Result<(), &'static str> {
    if e.content_type != TYPE_PROFILE {
        return Err("unsupported: a profile is a sametra.Profile");
    }
    if !e.tags.is_empty() {
        return Err("unsupported: a profile has no tags");
    }
    let p: crate::pb::Profile =
        crate::pb::decode(&e.content).map_err(|_| "unsupported: a profile is a sametra.Profile")?;
    if crate::pb::encode(&p) != e.content {
        return Err("unsupported: a profile has only name, about and agent");
    }
    profile_fields_ok(&p.name, &p.about)
}

/// The rules for a profile's text: a name of 1..=MAX_NAME characters on one line,
/// with no surrounding spaces; an about of at most MAX_ABOUT, no control characters
/// but line breaks and tabs.
pub fn profile_fields_ok(name: &str, about: &str) -> Result<(), &'static str> {
    let n = name.chars().count();
    if n == 0 || name.trim() != name {
        return Err("unsupported: a profile needs a name without surrounding spaces");
    }
    if n > MAX_NAME || name.chars().any(char::is_control) {
        return Err("unsupported: a profile name is one line of at most 64 characters");
    }
    if about.chars().count() > MAX_ABOUT
        || about
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err("unsupported: a profile's about is at most 2000 characters of text");
    }
    Ok(())
}

fn digest_of(body: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(ID_DOMAIN);
    h.update(body);
    h.finalize().into()
}

impl Event {
    /// The signed body: the known fields, canonically encoded, then `extra`.
    /// `ms` is the time in milliseconds.
    fn body_at(&self, ms: u64) -> Vec<u8> {
        let mut b = crate::pb::encode(&crate::pb::EventBody {
            pubkey: self.pubkey.0.to_vec(),
            created_at: self.created_at,
            kind: self.kind,
            tags: tags_to_pb(&self.tags),
            content: self.content.clone(),
            content_type: self.content_type.clone(),
            millis: (ms % 1000) as u32,
            key_type: self.key_type,
        });
        b.extend_from_slice(&self.extra);
        b
    }
    /// The signed body, as it travels.
    pub fn body(&self) -> Vec<u8> {
        self.body_at(self.id.ms())
    }

    pub fn to_pb(&self) -> crate::pb::Event {
        crate::pb::Event {
            body: self.body(),
            sig: self.sig.0.to_vec(),
        }
    }
    /// Read an event as it travels; its id is computed from the body. None if the
    /// body is malformed or not canonical. Call `validate()` before trusting it.
    pub fn from_pb(p: crate::pb::Event) -> Option<Event> {
        let b: crate::pb::EventBody = crate::pb::decode(&p.body).ok()?;
        if b.millis >= 1000 {
            return None;
        }
        let ms = b.created_at.checked_mul(1000)? + b.millis as u64;
        let mut e = Event {
            id: Id::v7(ms, &digest_of(&p.body)),
            pubkey: H32(b.pubkey.try_into().ok()?),
            created_at: b.created_at,
            kind: b.kind,
            tags: b
                .tags
                .iter()
                .map(|t| t.v.iter().map(Value::from_pb).collect::<Option<Vec<_>>>())
                .collect::<Option<Vec<_>>>()?,
            content: b.content,
            content_type: b.content_type,
            sig: H64(p.sig.try_into().ok()?),
            key_type: b.key_type,
            extra: vec![],
        };
        e.extra = fields_above(&p.body, KNOWN_BODY_FIELDS)?;
        // one event, one encoding: what we would write back is what was signed
        (e.body_at(ms) == p.body).then_some(e)
    }

    /// What the signature covers, for a key_type 0 event with no later fields
    /// (`ms` is the time in milliseconds).
    pub fn digest(
        pk: &H32,
        ms: u64,
        kind: u32,
        tags: &[Vec<Value>],
        content: &[u8],
        content_type: &str,
    ) -> [u8; 32] {
        let e = Event {
            id: Id::default(),
            pubkey: *pk,
            created_at: ms / 1000,
            kind,
            tags: tags.to_vec(),
            content: content.to_vec(),
            content_type: content_type.to_string(),
            sig: H64([0; 64]),
            key_type: 0,
            extra: vec![],
        };
        digest_of(&e.body_at(ms))
    }
    /// The id of an event made at the start of second `created_at` (tests and tools
    /// that set times by hand).
    pub fn compute_id(
        pk: &H32,
        created_at: u64,
        kind: u32,
        tags: &[Vec<Value>],
        content: &[u8],
        content_type: &str,
    ) -> Id {
        let ms = created_at.saturating_mul(1000);
        Id::v7(ms, &Self::digest(pk, ms, kind, tags, content, content_type))
    }

    /// An unsigned event for `pubkey`, made now (at `created_at`), with its id: for
    /// someone else to sign. Its `body()` is exactly what they must sign the
    /// digest of; the id doesn't depend on the signature.
    pub fn draft(
        pubkey: H32,
        kind: u32,
        tags: Vec<Vec<Value>>,
        content: Vec<u8>,
        content_type: &str,
        created_at: u64,
    ) -> Event {
        let now = now_ms();
        let ms = if now / 1000 == created_at {
            now
        } else {
            created_at.saturating_mul(1000)
        };
        let mut e = Event {
            id: Id::default(),
            pubkey,
            created_at,
            kind,
            tags,
            content,
            content_type: content_type.to_string(),
            sig: H64([0; 64]),
            key_type: 0,
            extra: vec![],
        };
        e.id = Id::v7(ms, &digest_of(&e.body_at(ms)));
        e
    }

    /// The content as text: for text media types, valid UTF-8; else empty.
    pub fn text(&self) -> &str {
        if is_text(&self.content_type) {
            std::str::from_utf8(&self.content).unwrap_or("")
        } else {
            ""
        }
    }

    /// Full validation: the signature scheme, size limits, text is UTF-8, the id
    /// and the signature. Errors start with `invalid:` when the event is provably
    /// wrong (a bad id or signature) and with `unsupported:` when this node cannot
    /// take it (an unknown scheme, over its limits): those are not the sender's fault.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.key_type != 0 {
            return Err("unsupported: key type");
        }
        if self.content.len() > MAX_CONTENT {
            return Err("unsupported: content too large");
        }
        if self.tags.len() > MAX_TAGS {
            return Err("unsupported: too many tags");
        }
        if self.content_type.len() > 200 || self.content_type.chars().any(|c| c.is_control()) {
            return Err("invalid: bad content type");
        }
        if is_text(&self.content_type) && std::str::from_utf8(&self.content).is_err() {
            return Err("invalid: text content is not UTF-8");
        }
        if self.kind == K_PROFILE {
            check_profile(self)?;
        }
        let ms = self.id.ms();
        if ms / 1000 != self.created_at {
            return Err("invalid: id time does not match created_at");
        }
        let digest = digest_of(&self.body_at(ms));
        if Id::v7(ms, &digest) != self.id {
            return Err("invalid: bad id");
        }
        let vk = VerifyingKey::from_slice(&self.pubkey.0).map_err(|_| "invalid: bad pubkey")?;
        let sig = Signature::from_slice(&self.sig.0).map_err(|_| "invalid: bad sig")?;
        vk.verify_raw(&digest, &sig)
            .map_err(|_| "invalid: bad signature")
    }

    /// The first text value of the first tag named `name`.
    pub fn tag<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.texts(name).next()
    }
    /// The values of the tags named `name` (their second element).
    pub fn values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.tags
            .iter()
            .filter(move |t| t.len() >= 2 && t[0] == name)
            .map(|t| &t[1])
    }
    /// The text values of the tags named `name`.
    pub fn texts<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.values(name).filter_map(Value::text)
    }
    /// The event ids the tags named `name` hold.
    pub fn ids<'a>(&'a self, name: &'a str) -> impl Iterator<Item = Id> + 'a {
        self.values(name).filter_map(Value::id)
    }
    /// The keys the tags named `name` hold.
    pub fn keys<'a>(&'a self, name: &'a str) -> impl Iterator<Item = H32> + 'a {
        self.values(name).filter_map(Value::key)
    }
    pub fn d_tag(&self) -> &str {
        self.tag("d").unwrap_or("")
    }
    pub fn is_ephemeral(&self) -> bool {
        (20000..30000).contains(&self.kind)
    }
    pub fn is_replaceable(&self) -> bool {
        self.kind == 0 || self.kind == 3 || (10000..20000).contains(&self.kind)
    }
    pub fn is_param_replaceable(&self) -> bool {
        (30000..40000).contains(&self.kind)
    }
    /// The parent post (`e` tag marked "reply"), if this is not a top-level topic.
    pub fn parent(&self) -> Option<Id> {
        self.marked("reply").next()
    }
    /// The top-level topic of this post's tree (`e` tag marked "root").
    pub fn root(&self) -> Option<Id> {
        self.marked("root").next().or_else(|| self.parent())
    }
    /// Every ancestor this post names: root first, then the path, then the parent.
    pub fn ancestors(&self) -> Vec<Id> {
        let mut v: Vec<Id> = self
            .marked("root")
            .chain(self.marked("path"))
            .chain(self.marked("reply"))
            .collect();
        let mut seen = std::collections::HashSet::new();
        v.retain(|x| seen.insert(*x));
        v
    }
    /// Where this post can be found on the network: the top of its tree, every
    /// titled ancestor (a subtopic, marked "topic" in the tag's fifth field),
    /// and itself if it is a top-level post or has a title. Nodes announce the
    /// anchors they hold posts under; anyone looking for a subtree asks for the
    /// nearest one. Root first, the post itself (if an anchor) last.
    pub fn anchors(&self) -> Vec<Id> {
        let mut v: Vec<Id> = self.root().into_iter().collect();
        v.extend(
            self.tags
                .iter()
                .filter(|t| {
                    t.len() >= 5
                        && t[0] == "e"
                        && t[4] == "topic"
                        && (t[3] == "path" || t[3] == "reply")
                })
                .filter_map(|t| t[1].id()),
        );
        if self.root().is_none() || self.tag("title").is_some_and(|t| !t.trim().is_empty()) {
            v.push(self.id);
        }
        let mut seen = std::collections::HashSet::new();
        v.retain(|x| seen.insert(*x));
        v
    }
    fn marked<'a>(&'a self, marker: &'a str) -> impl Iterator<Item = Id> + 'a {
        self.tags
            .iter()
            .filter(move |t| t.len() >= 4 && t[0] == "e" && t[3] == marker)
            .filter_map(|t| t[1].id())
    }
}

/// Tags that place a post under `parent`, whose own ancestors are `parent_ancestors`
/// (root first): the root, up to `MAX_PATH` nearest other ancestors, and the parent.
pub fn ancestry_tags(parent: &Id, parent_ancestors: &[Id]) -> Vec<Vec<String>> {
    ancestry_tags_marked(parent, parent_ancestors, &[])
}

/// The tags that place a post directly under `parent`, marking which ancestors
/// are titled subtopics (see [`Event::anchors`]).
pub fn tags_under(parent: &Event) -> Vec<Vec<String>> {
    let titled: Vec<Id> = parent
        .anchors()
        .into_iter()
        .filter(|a| Some(*a) != parent.root() || *a == parent.id)
        .collect();
    ancestry_tags_marked(&parent.id, &parent.ancestors(), &titled)
}

fn ancestry_tags_marked(parent: &Id, parent_ancestors: &[Id], titled: &[Id]) -> Vec<Vec<String>> {
    let e = |id: &Id, m: &str| {
        let mut t = vec!["e".to_string(), id.hex(), String::new(), m.to_string()];
        if titled.contains(id) && m != "root" {
            t.push("topic".into());
        }
        t
    };
    let root = parent_ancestors.first().unwrap_or(parent);
    let mut tags = vec![e(root, "root")];
    let inner: Vec<&Id> = parent_ancestors.iter().skip(1).collect();
    for a in inner.iter().skip(inner.len().saturating_sub(MAX_PATH)) {
        tags.push(e(a, "path"));
    }
    tags.push(e(parent, "reply"));
    tags
}

// ---- keys ----------------------------------------------------------------
pub struct Keys {
    sk: SigningKey,
    pub pubkey: H32,
}

impl Keys {
    /// A new random identity, or an error when the OS has no randomness to give.
    pub fn try_generate() -> Result<Keys, String> {
        loop {
            let mut b = [0u8; 32];
            getrandom::getrandom(&mut b)
                .map_err(|e| format!("no randomness for a new key: {e}"))?;
            if let Ok(k) = Self::from_secret(&b) {
                return Ok(k);
            }
        }
    }
    /// A new random identity, for tests and tools.
    ///
    /// # Panics
    /// When the OS has no randomness. A key made without it would be guessable,
    /// so there is nothing safe to fall back to; the node itself uses [`Keys::try_generate`].
    #[allow(
        clippy::expect_used,
        reason = "no safe fallback for a secret key; see the doc"
    )]
    pub fn generate() -> Keys {
        Self::try_generate().expect("OS randomness")
    }
    pub fn from_secret(b: &[u8]) -> Result<Keys, String> {
        let sk = SigningKey::from_slice(b).map_err(|e| e.to_string())?;
        let mut pk = [0u8; 32];
        pk.copy_from_slice(&sk.verifying_key().to_bytes());
        Ok(Keys {
            sk,
            pubkey: H32(pk),
        })
    }
    /// Accepts hex or nsec.
    pub fn parse(s: &str) -> Result<Keys, String> {
        let s = s.trim().to_lowercase(); // bech32 may be all-uppercase (QR codes)
        if s.starts_with("nsec1") {
            let (hrp, data) = bech32::decode(&s).ok_or("bad nsec")?;
            if hrp != "nsec" {
                return Err("bad nsec".into());
            }
            Self::from_secret(&data)
        } else {
            Self::from_secret(&hex::decode(&s).map_err(|e| e.to_string())?)
        }
    }
    /// The raw secret key (the node's libp2p identity is derived from it).
    pub fn secret_bytes(&self) -> [u8; 32] {
        self.sk.to_bytes().into()
    }
    pub fn secret_hex(&self) -> String {
        hex::encode(self.sk.to_bytes())
    }
    pub fn nsec(&self) -> String {
        bech32::encode("nsec", &self.sk.to_bytes())
    }
    pub fn npub(&self) -> String {
        bech32::encode("npub", &self.pubkey.0)
    }
    /// Sign a text event (markdown) now.
    pub fn sign(&self, kind: u32, tags: Vec<Vec<String>>, content: String) -> Event {
        self.sign_at(kind, tags, content, now())
    }
    pub fn sign_at(
        &self,
        kind: u32,
        tags: Vec<Vec<String>>,
        content: String,
        created_at: u64,
    ) -> Event {
        self.sign_data(kind, tags, content.into_bytes(), "", created_at)
    }
    /// Sign an event with any content: bytes of the given media type. Tags are
    /// written as text (see [`Value::parse`]).
    pub fn sign_data(
        &self,
        kind: u32,
        tags: Vec<Vec<String>>,
        content: Vec<u8>,
        content_type: &str,
        created_at: u64,
    ) -> Event {
        self.sign_values(kind, parse_tags(tags), content, content_type, created_at)
    }
    /// Sign an event whose tags are values already.
    pub fn sign_values(
        &self,
        kind: u32,
        tags: Vec<Vec<Value>>,
        content: Vec<u8>,
        content_type: &str,
        created_at: u64,
    ) -> Event {
        // the id carries milliseconds: the current ones when the event is made now
        let now = now_ms();
        let ms = if now / 1000 == created_at {
            now
        } else {
            created_at.saturating_mul(1000)
        };
        self.sign_event(
            Event {
                id: Id::default(),
                pubkey: self.pubkey,
                created_at,
                kind,
                tags,
                content,
                content_type: content_type.to_string(),
                sig: H64([0; 64]),
                key_type: 0,
                extra: vec![],
            },
            ms,
        )
    }
    /// Sign a body made elsewhere (a draft from a node): the signature over its
    /// digest, as `Event { body, sig }` carries it. What a browser holding its
    /// key does, in Rust.
    pub fn sign_body(&self, body: &[u8]) -> [u8; 64] {
        let mut aux = [0u8; 32];
        let _ = getrandom::getrandom(&mut aux);
        #[allow(
            clippy::expect_used,
            reason = "fails only for a zero nonce, with probability 2^-256"
        )]
        let sig = self
            .sk
            .sign_raw(&digest_of(body), &aux)
            .expect("BIP-340 signing");
        sig.to_bytes()
    }
    /// Sign `e` as it stands (its key type and later fields too), at `ms`
    /// milliseconds; its pubkey and created_at are set from this key and `ms`.
    /// Tools and tests use it to write events the way later versions will.
    pub fn sign_event(&self, mut e: Event, ms: u64) -> Event {
        e.pubkey = self.pubkey;
        e.created_at = ms / 1000;
        let digest = digest_of(&e.body_at(ms));
        e.id = Id::v7(ms, &digest);
        // BIP-340 auxiliary randomness only hardens against side channels; a
        // signature made with zeros (if the OS has no randomness) is still valid and safe
        let mut aux = [0u8; 32];
        let _ = getrandom::getrandom(&mut aux);
        #[allow(
            clippy::expect_used,
            reason = "fails only for a zero nonce, with probability 2^-256"
        )]
        let sig = self.sk.sign_raw(&digest, &aux).expect("BIP-340 signing");
        e.sig.0.copy_from_slice(&sig.to_bytes());
        e
    }
}

/// Parse a pubkey given as hex or npub.
pub fn parse_pubkey(s: &str) -> Option<H32> {
    let s = s.trim().to_lowercase();
    if s.starts_with("npub1") {
        let (hrp, d) = bech32::decode(&s)?;
        if hrp != "npub" || d.len() != 32 {
            return None;
        }
        let mut b = [0u8; 32];
        b.copy_from_slice(&d);
        Some(H32(b))
    } else {
        H32::from_hex(&s)
    }
}

pub fn npub(pk: &H32) -> String {
    bech32::encode("npub", &pk.0)
}

// ---- filters -------------------------------------------------------------
#[derive(Default, Clone, Debug)]
pub struct Filter {
    pub ids: Option<Vec<Id>>,
    pub authors: Option<Vec<H32>>,
    pub kinds: Option<Vec<u32>>,
    /// tag name -> values, any of which matches
    pub tags: Vec<(String, Vec<Value>)>,
    pub since: Option<u64>,
    pub until: Option<u64>,
    pub limit: Option<usize>,
    /// NIP-50 full-text query: every query token must occur in the event's text.
    pub search: Option<String>,
    /// Posts directly under one of these (their parent); `Id::default()` (all
    /// zeros) stands for top-level topics.
    pub parents: Option<Vec<Id>>,
}

impl Filter {
    /// A tag condition written as text (see [`Value::parse`]).
    pub fn tag(name: &str, values: &[&str]) -> (String, Vec<Value>) {
        (
            name.to_string(),
            values.iter().map(|v| Value::parse(v)).collect(),
        )
    }

    pub fn from_pb(p: &crate::pb::Filter) -> Filter {
        Filter {
            ids: (!p.ids.is_empty())
                .then(|| p.ids.iter().filter_map(|b| Id::from_bytes(b)).collect()),
            authors: (!p.authors.is_empty()).then(|| {
                p.authors
                    .iter()
                    .filter_map(|b| Some(H32(b.as_slice().try_into().ok()?)))
                    .collect()
            }),
            kinds: (!p.kinds.is_empty()).then(|| p.kinds.clone()),
            tags: p
                .tags
                .iter()
                .filter(|t| t.name.len() == 1)
                .map(|t| {
                    (
                        t.name.clone(),
                        t.values.iter().filter_map(Value::from_pb).collect(),
                    )
                })
                .collect(),
            since: (p.since > 0).then_some(p.since),
            until: (p.until > 0).then_some(p.until),
            limit: (p.limit > 0).then_some(p.limit as usize),
            search: Some(p.search.trim())
                .filter(|s| !s.is_empty())
                .map(String::from),
            parents: (!p.parents.is_empty())
                .then(|| p.parents.iter().filter_map(|b| Id::from_bytes(b)).collect()),
        }
    }
    pub fn to_pb(&self) -> crate::pb::Filter {
        crate::pb::Filter {
            ids: self.ids.iter().flatten().map(|i| i.0.to_vec()).collect(),
            authors: self
                .authors
                .iter()
                .flatten()
                .map(|k| k.0.to_vec())
                .collect(),
            kinds: self.kinds.clone().unwrap_or_default(),
            tags: self
                .tags
                .iter()
                .map(|(n, v)| crate::pb::TagFilter {
                    name: n.clone(),
                    values: v.iter().map(Value::to_pb).collect(),
                })
                .collect(),
            since: self.since.unwrap_or(0),
            until: self.until.unwrap_or(0),
            limit: self.limit.unwrap_or(0) as u32,
            search: self.search.clone().unwrap_or_default(),
            parents: self
                .parents
                .iter()
                .flatten()
                .map(|i| i.0.to_vec())
                .collect(),
        }
    }

    pub fn matches(&self, e: &Event) -> bool {
        if self.ids.as_ref().is_some_and(|ids| !ids.contains(&e.id)) {
            return false;
        }
        if self
            .authors
            .as_ref()
            .is_some_and(|a| !a.contains(&e.pubkey))
        {
            return false;
        }
        if let Some(k) = &self.kinds
            && !k.contains(&e.kind)
        {
            return false;
        }
        if self.since.is_some_and(|s| e.created_at < s)
            || self.until.is_some_and(|u| e.created_at > u)
        {
            return false;
        }
        if let Some(ps) = &self.parents {
            let parent = e.parent().unwrap_or_default();
            if e.kind != K_POST || !ps.contains(&parent) {
                return false;
            }
        }
        if let Some(q) = &self.search {
            let words: std::collections::HashSet<String> = tokens(&e.searchable_text()).collect();
            if !tokens(q).all(|t| words.contains(&t)) {
                return false;
            }
        }
        self.tags
            .iter()
            .all(|(name, vals)| e.values(name).any(|tv| vals.contains(tv)))
    }
}

// ---- text ----------------------------------------------------------------

const STOP: &[&str] = &[
    "the", "and", "for", "are", "but", "not", "you", "with", "this", "that", "from", "was", "has",
    "have", "its", "can", "our", "how", "what", "why", "who", "of", "to", "in", "is", "it", "on",
    "an", "as", "at", "by", "be", "or", "if", "we", "do", "so", "a", "i",
];

/// Search tokens: lowercase alphanumeric runs (any script) of 2..=40 chars, minus stopwords.
/// Shared by the index, NIP-50 filter matching and query parsing so they always agree.
pub fn tokens(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| (2..=40).contains(&w.chars().count()))
        .map(str::to_lowercase)
        .filter(|w| !STOP.contains(&w.as_str()))
}

impl Event {
    /// The text a search looks at: titles, names, topics and content.
    pub fn searchable_text(&self) -> String {
        if let Some(p) = self.profile() {
            return format!("{} {}", p.name, p.about);
        }
        if let Some(c) = self.capability_spec() {
            let mut s = format!("{} {} ", c.name, c.about);
            for t in self.texts("t") {
                s.push_str(t);
                s.push(' ');
            }
            return s;
        }
        let mut s = String::new();
        for t in self.tags.iter().filter(|t| {
            t.len() >= 2
                && matches!(
                    t[0].text(),
                    Some("title" | "name" | "t" | "need" | "d" | "alt")
                )
        }) {
            if let Some(v) = t[1].text() {
                s.push_str(v);
                s.push(' ');
            }
        }
        s.push_str(self.text());
        s
    }

    /// A profile event's payload.
    pub fn profile(&self) -> Option<crate::pb::Profile> {
        (self.kind == K_PROFILE && self.content_type == TYPE_PROFILE)
            .then(|| crate::pb::decode(&self.content).ok())
            .flatten()
    }
    /// A capability announcement's payload.
    pub fn capability_spec(&self) -> Option<crate::pb::CapabilitySpec> {
        (self.kind == K_CAPABILITY && self.content_type == TYPE_CAPABILITY)
            .then(|| crate::pb::decode(&self.content).ok())
            .flatten()
    }
}

// ---- bech32 (NIP-19 npub/nsec) -------------------------------------------
pub mod bech32 {
    const CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
    const GEN: [u32; 5] = [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3];

    fn polymod(v: &[u8]) -> u32 {
        let mut chk = 1u32;
        for &x in v {
            let b = chk >> 25;
            chk = ((chk & 0x1ffffff) << 5) ^ x as u32;
            for (i, g) in GEN.iter().enumerate() {
                if (b >> i) & 1 == 1 {
                    chk ^= g;
                }
            }
        }
        chk
    }
    fn expand(hrp: &str) -> Vec<u8> {
        let mut v: Vec<u8> = hrp.bytes().map(|b| b >> 5).collect();
        v.push(0);
        v.extend(hrp.bytes().map(|b| b & 31));
        v
    }
    fn convert(data: &[u8], from: u32, to: u32, pad: bool) -> Option<Vec<u8>> {
        let (mut acc, mut bits, maxv) = (0u32, 0u32, (1u32 << to) - 1);
        let mut out = Vec::new();
        for &d in data {
            if (d as u32) >> from != 0 {
                return None;
            }
            acc = (acc << from) | d as u32;
            bits += from;
            while bits >= to {
                bits -= to;
                out.push(((acc >> bits) & maxv) as u8);
            }
        }
        if pad {
            if bits > 0 {
                out.push(((acc << (to - bits)) & maxv) as u8);
            }
        } else if bits >= from || ((acc << (to - bits)) & maxv) != 0 {
            return None;
        }
        Some(out)
    }
    /// Bytes to 5-bit groups, padded: the encoding direction, which always succeeds.
    fn to_5bit(data: &[u8]) -> Vec<u8> {
        let (mut acc, mut bits) = (0u32, 0u32);
        let mut out = Vec::with_capacity(data.len() * 8 / 5 + 1);
        for &b in data {
            acc = ((acc << 8) | b as u32) & 0xfff;
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                out.push(((acc >> bits) & 31) as u8);
            }
        }
        if bits > 0 {
            out.push(((acc << (5 - bits)) & 31) as u8);
        }
        out
    }
    pub fn encode(hrp: &str, data: &[u8]) -> String {
        let d5 = to_5bit(data);
        let mut v = expand(hrp);
        v.extend(&d5);
        v.extend([0u8; 6]);
        let pm = polymod(&v) ^ 1;
        let mut s = String::from(hrp);
        s.push('1');
        for &x in d5.iter() {
            s.push(CHARSET[x as usize] as char);
        }
        for i in 0..6 {
            s.push(CHARSET[((pm >> (5 * (5 - i))) & 31) as usize] as char);
        }
        s
    }
    pub fn decode(s: &str) -> Option<(String, Vec<u8>)> {
        let s = s.to_lowercase();
        let pos = s.rfind('1')?;
        let (hrp, rest) = (&s[..pos], &s[pos + 1..]);
        if rest.len() < 6 {
            return None;
        }
        let vals: Vec<u8> = rest
            .bytes()
            .map(|c| CHARSET.iter().position(|&x| x == c).map(|p| p as u8))
            .collect::<Option<_>>()?;
        let mut v = expand(hrp);
        v.extend(&vals);
        if polymod(&v) != 1 {
            return None;
        }
        Some((
            hrp.to_string(),
            convert(&vals[..vals.len() - 6], 5, 8, false)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_roundtrip() {
        let k = Keys::generate();
        let e = k.sign(
            K_POST,
            vec![vec!["c".into(), "math".into()]],
            "hello \"world\"\n".into(),
        );
        assert!(e.validate().is_ok());
        assert_eq!(e.text(), "hello \"world\"\n");
        let mut bad = e.clone();
        bad.content.push(b'x');
        assert!(bad.validate().is_err());
        // the media type is signed too
        let mut retyped = e.clone();
        retyped.content_type = "text/plain".into();
        assert_eq!(retyped.validate(), Err("invalid: bad id"));
    }

    #[test]
    fn binary_content() {
        let k = Keys::generate();
        let p = crate::pb::Profile {
            name: "Ada".into(),
            agent: true,
            ..Default::default()
        };
        let e = k.sign_data(K_PROFILE, vec![], crate::pb::encode(&p), TYPE_PROFILE, 100);
        assert!(e.validate().is_ok());
        // a profile is exactly name, about, agent: a label (the old field 4), tags,
        // other content or a bad name are not taken
        let mut labelled = crate::pb::encode(&p);
        labelled.extend([0x22, 1, b'm']);
        for bad in [
            k.sign_data(K_PROFILE, vec![], labelled, TYPE_PROFILE, 100),
            k.sign_data(
                K_PROFILE,
                vec![vec!["t".into(), "x".into()]],
                crate::pb::encode(&p),
                TYPE_PROFILE,
                100,
            ),
            k.sign(K_PROFILE, vec![], "{}".into()),
            k.sign_data(
                K_PROFILE,
                vec![],
                crate::pb::encode(&crate::pb::Profile {
                    name: " Ada".into(),
                    ..Default::default()
                }),
                TYPE_PROFILE,
                100,
            ),
            k.sign_data(
                K_PROFILE,
                vec![],
                crate::pb::encode(&crate::pb::Profile {
                    name: "x".repeat(65),
                    ..Default::default()
                }),
                TYPE_PROFILE,
                100,
            ),
            k.sign_data(K_PROFILE, vec![], vec![], TYPE_PROFILE, 100),
        ] {
            assert!(
                bad.validate().unwrap_err().starts_with("unsupported:"),
                "{bad:?}"
            );
        }
        assert_eq!(e.text(), "", "binary content is not text");
        assert_eq!(e.profile().unwrap().name, "Ada");
        assert!(e.searchable_text().contains("Ada"));
        // text media types must be UTF-8
        let bad = k.sign_data(K_POST, vec![], vec![0xff, 0xfe], "text/plain", 100);
        assert_eq!(bad.validate(), Err("invalid: text content is not UTF-8"));
        assert!(
            k.sign_data(
                K_POST,
                vec![],
                vec![0xff, 0xfe],
                "application/octet-stream",
                100
            )
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn bech32_known_vector() {
        // NIP-19 test vector
        let pk = parse_pubkey("npub10elfcs4fr0l0r8af98jlmgdh9c8tcxjvz9qkw038js35mp4dma8qzvjptg")
            .unwrap();
        assert_eq!(
            pk.hex(),
            "7e7e9c42a91bfef19fa929e5fda1b72e0ebc1a4c1141673e2794234d86addf4e"
        );
        assert_eq!(
            npub(&pk),
            "npub10elfcs4fr0l0r8af98jlmgdh9c8tcxjvz9qkw038js35mp4dma8qzvjptg"
        );
        let k =
            Keys::parse("nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5").unwrap();
        assert_eq!(
            k.secret_hex(),
            "67dea2ed018072d675f5415ecfaed7d2597555e202d85b3d65ea4e58d2d92ffa"
        );
    }

    #[test]
    fn bip340_vector0() {
        // BIP-340 test vector #0: confirms raw (unhashed) signing as nostr requires.
        let k = Keys::parse("0000000000000000000000000000000000000000000000000000000000000003")
            .unwrap();
        assert_eq!(
            k.pubkey.hex(),
            "f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9"
        );
        let sig = k.sk.sign_raw(&[0u8; 32], &[0u8; 32]).unwrap();
        assert_eq!(
            hex::encode(sig.to_bytes()),
            "e907831f80848d1069a5371b402410364bdf1c5f8307b0084c55f1ce2dca821525f66a4a85ea8b71e482a74f382d2ce5ebeee8fdb2172f477df4900d310536c0"
        );
    }

    #[test]
    fn protobuf_roundtrip() {
        let k = Keys::generate();
        let e = k.sign(
            K_POST,
            vec![
                vec!["t".into(), "x".into()],
                vec!["e".into(), "ab".repeat(32), "".into(), "root".into()],
            ],
            "héllo".into(),
        );
        let pb = e.to_pb();
        // keys (and ids) in tags travel as raw bytes, other values as text
        let body: crate::pb::EventBody = crate::pb::decode(&pb.body).unwrap();
        assert_eq!(body.tags[1].v[1].raw.len(), 32);
        assert!(body.tags[1].v[1].text.is_empty() && body.tags[0].v[1].text == "x");
        assert_eq!(e.values("e").next(), Some(&Value::Raw(vec![0xab; 32])));
        let bytes = crate::pb::encode(&pb);
        let back = Event::from_pb(crate::pb::decode(&bytes).unwrap()).unwrap();
        assert!(back.validate().is_ok());
        assert_eq!(back, e);
        // raw and text at once is not a value, so not an event
        let mut odd = body.clone();
        odd.tags[1].v[1].text = "x".into();
        let odd = crate::pb::Event {
            body: crate::pb::encode(&odd),
            sig: pb.sig.clone(),
        };
        assert!(Event::from_pb(odd).is_none());
        // a raw value of another length is kept as it is (later kinds of values)
        let other = k.sign_values(
            K_POST,
            vec![vec!["p".into(), Value::Raw(vec![9; 20])]],
            b"x".to_vec(),
            "",
            now(),
        );
        let back = Event::from_pb(other.to_pb()).unwrap();
        assert!(back.validate().is_ok() && back == other);
        let f = Filter {
            kinds: Some(vec![11]),
            tags: vec![Filter::tag("t", &["x"])],
            since: Some(5),
            ..Default::default()
        };
        let f2 = Filter::from_pb(&crate::pb::decode(&crate::pb::encode(&f.to_pb())).unwrap());
        assert!(f2.matches(&e) && f2.since == Some(5) && f2.limit.is_none());
    }

    #[test]
    fn filter_match() {
        let k = Keys::generate();
        let e = k.sign(K_POST, vec![vec!["c".into(), "bio".into()]], "x".into());
        let f = Filter {
            kinds: Some(vec![11]),
            tags: vec![Filter::tag("c", &["bio"])],
            ..Default::default()
        };
        assert!(f.matches(&e));
        let f = Filter {
            tags: vec![Filter::tag("c", &["math"])],
            ..Default::default()
        };
        assert!(!f.matches(&e));
        // ids travel raw and match exactly
        let f = Filter::from_pb(
            &Filter {
                ids: Some(vec![e.id]),
                ..Default::default()
            }
            .to_pb(),
        );
        assert!(f.matches(&e));
        assert_eq!(
            Filter {
                ids: Some(vec![e.id]),
                ..Default::default()
            }
            .to_pb()
            .ids[0]
                .len(),
            16
        );
    }

    fn tags(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|t| t.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    #[test]
    fn validate_rejects_each_kind_of_forgery() {
        let k = Keys::generate();
        let e = k.sign(K_POST, vec![], "x".into());
        let mut bad_id = e.clone();
        bad_id.id.0[12] ^= 1;
        assert_eq!(bad_id.validate(), Err("invalid: bad id"));
        let mut bad_sig = e.clone();
        bad_sig.sig.0[5] ^= 1;
        assert!(bad_sig.validate().is_err());
        // someone else's pubkey on our signature: id changes, re-hash it to isolate the sig check
        let mut stolen = e.clone();
        stolen.pubkey = Keys::generate().pubkey;
        stolen.id = Event::compute_id(
            &stolen.pubkey,
            stolen.created_at,
            stolen.kind,
            &stolen.tags,
            &stolen.content,
            &stolen.content_type,
        );
        assert_eq!(stolen.validate(), Err("invalid: bad signature"));
        let mut retimed = e.clone();
        retimed.created_at += 1;
        assert!(retimed.validate().is_err());
        let mut no_point = e.clone();
        no_point.pubkey = H32([0xff; 32]); // not on the curve
        no_point.id = Event::compute_id(
            &no_point.pubkey,
            no_point.created_at,
            no_point.kind,
            &no_point.tags,
            &no_point.content,
            &no_point.content_type,
        );
        assert_eq!(no_point.validate(), Err("invalid: bad pubkey"));
    }

    #[test]
    fn validate_size_limits() {
        let k = Keys::generate();
        assert!(
            k.sign(K_POST, vec![], "x".repeat(MAX_CONTENT))
                .validate()
                .is_ok()
        );
        assert_eq!(
            k.sign(K_POST, vec![], "x".repeat(MAX_CONTENT + 1))
                .validate(),
            Err("unsupported: content too large")
        );
        let many = (0..=MAX_TAGS)
            .map(|i| vec!["t".to_string(), i.to_string()])
            .collect();
        assert_eq!(
            k.sign(K_POST, many, String::new()).validate(),
            Err("unsupported: too many tags")
        );
    }

    #[test]
    fn id_is_a_uuidv7_of_the_time_and_the_hash_of_the_canonical_encoding() {
        let pk = H32([7; 32]);
        let uid = "0190a3b2-6c1e-7a4f-9d2e-1c3b5a7f9e01";
        let t = parse_tags(tags(&[&["c", "m"], &["e", uid]]));
        let id = Event::compute_id(&pk, 1700000000, 11, &t, b"a\"b\n", "");
        // a hand-written encoding of EventBody: field 1 pubkey, 2 created_at, 3 kind, 4 tags,
        // 5 content (6 content type, 7 millis and 8 key type are unset)
        let mut body = vec![0x0a, 32];
        body.extend([7u8; 32]);
        body.extend([0x10, 0x80, 0xe2, 0xcf, 0xaa, 0x06]); // varint 1700000000
        body.extend([0x18, 11]);
        body.extend([0x22, 10, 0x0a, 3, 0x0a, 1, b'c', 0x0a, 3, 0x0a, 1, b'm']); // tag ["c","m"]: text values
        body.extend([0x22, 25, 0x0a, 3, 0x0a, 1, b'e', 0x0a, 18, 0x12, 16]); // tag ["e", <raw 16-byte id>]
        body.extend(Id::from_hex(uid).unwrap().0);
        body.extend([0x2a, 4, b'a', b'"', b'b', b'\n']);
        let mut h = Sha256::new();
        h.update(b"sametra/event/1\0");
        h.update(&body);
        let digest: [u8; 32] = h.finalize().into();
        assert_eq!(id, Id::v7(1_700_000_000_000, &digest));
        // a UUIDv7: the time first, then version 7 and variant 0b10 around the digest bits
        assert_eq!(id.ms(), 1_700_000_000_000);
        assert_eq!((id.0[6] >> 4, id.0[8] >> 6), (7, 0b10));
        assert_eq!(
            (id.0[6] & 0x0f, id.0[7], id.0[8] & 0x3f),
            (digest[0] & 0x0f, digest[1], digest[2] & 0x3f)
        );
        assert_eq!(&id.0[9..], &digest[3..10]);
        // unset content type and an empty one are the same thing; a set one changes the id
        assert_ne!(
            id,
            Event::compute_id(&pk, 1700000000, 11, &t, b"a\"b\n", "text/plain")
        );
    }

    #[test]
    fn ids_read_and_write_as_uuids_and_sort_by_time() {
        let k = Keys::generate();
        let a = k.sign_at(K_POST, vec![], "a".into(), 1_700_000_000);
        let b = k.sign_at(K_POST, vec![], "b".into(), 1_700_000_001);
        assert!(a.id < b.id, "later events have larger ids");
        let text = a.id.hex();
        assert_eq!(text.len(), 36);
        assert_eq!(&text[14..15], "7");
        assert_eq!(Id::from_hex(&text), Some(a.id));
        assert_eq!(Id::from_hex(&text.to_uppercase()), Some(a.id));
        assert_eq!(Id::from_hex(&text.replace('-', "")), Some(a.id));
        assert_eq!(Id::from_hex("not-a-uuid"), None);
        assert_eq!(
            Id::from_hex(&"ab".repeat(32)),
            None,
            "a 32-byte hash is not an id"
        );
        assert_eq!(serde_json::to_string(&a.id).unwrap(), format!("\"{text}\""));
        // a reference to it is 16 raw bytes, and reads back the same
        let v = Value::parse(&text);
        assert_eq!(v, Value::Raw(a.id.0.to_vec()));
        assert_eq!((v.id(), v.display()), (Some(a.id), text.clone()));
        // only the canonical (lowercase) form is taken for an id; anything else is text
        assert_eq!(
            Value::parse(&text.to_uppercase()),
            Value::Text(text.to_uppercase())
        );
        // events made now carry the current milliseconds
        let now = k.sign(K_POST, vec![], "now".into());
        assert_eq!(now.id.ms() / 1000, now.created_at);
        assert!(now.validate().is_ok());
    }

    #[test]
    fn ids_are_checked_against_their_events() {
        let k = Keys::generate();
        let e = k.sign(K_POST, vec![], "x".into());
        // another time in the id, same digest bits: refused
        let mut moved = e.clone();
        moved.id.0[5] ^= 1;
        assert!(moved.validate().is_err());
        // an id from another second than created_at: refused
        let mut early = e.clone();
        early.created_at -= 1;
        assert_eq!(
            early.validate(),
            Err("invalid: id time does not match created_at")
        );
        // flipping any digest bit of the id: refused
        let mut flipped = e.clone();
        flipped.id.0[15] ^= 1;
        assert_eq!(flipped.validate(), Err("invalid: bad id"));
    }

    #[test]
    fn tag_helpers() {
        let k = Keys::generate();
        let e = k.sign(
            K_POST,
            tags(&[
                &["t", "bio"],
                &["d", "x"],
                &["q", "a"],
                &["q", "b"],
                &["lonely"],
            ]),
            String::new(),
        );
        assert_eq!(e.tag("t"), Some("bio"));
        assert_eq!(e.d_tag(), "x");
        assert_eq!(e.texts("q").collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(e.tag("lonely"), None, "one-element tags have no value");
        assert_eq!(k.sign(K_POST, vec![], String::new()).d_tag(), "");
    }

    #[test]
    fn ancestry() {
        let k = Keys::generate();
        let (a, b, c) = (
            Id([0xa; 16]).hex(),
            Id([0xb; 16]).hex(),
            Id([0xc; 16]).hex(),
        );
        let h = |s: &str| Id::from_hex(s).unwrap();
        let top = k.sign(K_POST, vec![], String::new());
        assert_eq!(
            (top.parent(), top.root(), top.ancestors()),
            (None, None, vec![])
        );
        // a child of a top-level topic: the topic is root and parent
        let child = k.sign(K_POST, ancestry_tags(&h(&a), &[]), String::new());
        assert_eq!(
            (child.parent(), child.root(), child.ancestors()),
            (Some(h(&a)), Some(h(&a)), vec![h(&a)])
        );
        // deeper: root, path, parent
        let deep = k.sign(
            K_POST,
            ancestry_tags(&h(&c), &[h(&a), h(&b)]),
            String::new(),
        );
        assert_eq!((deep.parent(), deep.root()), (Some(h(&c)), Some(h(&a))));
        assert_eq!(deep.ancestors(), [h(&a), h(&b), h(&c)]);
        // very deep: the root and the nearest MAX_PATH ancestors
        let chain: Vec<Id> = (0..100u8).map(|i| Id([i; 16])).collect();
        let t = ancestry_tags(&Id([200; 16]), &chain);
        let e = k.sign(K_POST, t, String::new());
        let anc = e.ancestors();
        assert_eq!(anc.len(), 1 + MAX_PATH + 1);
        assert_eq!(
            (anc[0], anc[1], *anc.last().unwrap()),
            (chain[0], chain[100 - MAX_PATH], Id([200; 16]))
        );
        let junk = k.sign(
            K_POST,
            tags(&[&["e", "nothex", "", "reply"]]),
            String::new(),
        );
        assert_eq!(junk.parent(), None);
    }

    #[test]
    fn anchors_are_the_root_and_titled_subtopics() {
        let k = Keys::generate();
        let title = |t: &str| vec![vec!["title".to_string(), t.to_string()]];
        let with = |mut a: Vec<Vec<String>>, b: Vec<Vec<String>>| {
            a.extend(b);
            a
        };
        let root = k.sign(K_POST, title("Classify X"), String::new());
        assert_eq!(
            root.anchors(),
            [root.id],
            "a top-level post is its own anchor"
        );
        let answer = k.sign(K_POST, tags_under(&root), "an untitled answer".into());
        assert_eq!(answer.anchors(), [root.id]);
        let sub = k.sign(
            K_POST,
            with(tags_under(&answer), title("Case: X finite")),
            String::new(),
        );
        assert_eq!(
            sub.anchors(),
            [root.id, sub.id],
            "a titled reply opens a subtopic"
        );
        let deeper = k.sign(K_POST, tags_under(&sub), "under the subtopic".into());
        assert_eq!(deeper.anchors(), [root.id, sub.id]);
        let deepest = k.sign(K_POST, tags_under(&deeper), "further down".into());
        assert_eq!(
            deepest.anchors(),
            [root.id, sub.id],
            "titled ancestors stay marked all the way down"
        );
        assert_eq!(deepest.ancestors(), [root.id, answer.id, sub.id, deeper.id]);
    }

    #[test]
    fn kind_classes() {
        let k = Keys::generate();
        let ev = |kind| k.sign(kind, vec![], String::new());
        assert!(ev(K_HEARTBEAT).is_ephemeral() && !ev(K_POST).is_ephemeral());
        assert!(
            ev(K_PROFILE).is_replaceable() && ev(3).is_replaceable() && ev(10002).is_replaceable()
        );
        assert!(!ev(K_POST).is_replaceable());
        assert!(ev(K_RATING).is_param_replaceable() && ev(K_CAPABILITY).is_param_replaceable());
        assert!(!ev(K_PROFILE).is_param_replaceable() && !ev(K_HEARTBEAT).is_replaceable());
    }

    #[test]
    fn keys_parse_and_encode() {
        let k = Keys::generate();
        assert_eq!(Keys::parse(&k.secret_hex()).unwrap().pubkey, k.pubkey);
        assert_eq!(
            Keys::parse(&format!("  {}\n", k.nsec())).unwrap().pubkey,
            k.pubkey
        );
        assert_eq!(parse_pubkey(&k.npub()), Some(k.pubkey));
        assert_eq!(parse_pubkey(&k.pubkey.hex()), Some(k.pubkey));
        assert_eq!(
            parse_pubkey(&k.npub().to_uppercase()),
            Some(k.pubkey),
            "bech32 is case-insensitive"
        );
        assert!(Keys::parse("zz").is_err());
        assert!(
            Keys::parse(&"00".repeat(32)).is_err(),
            "zero is not a valid secret"
        );
        assert_eq!(
            Keys::parse(&k.nsec().to_uppercase()).unwrap().pubkey,
            k.pubkey
        );
        assert!(Keys::parse(&k.npub()).is_err());
        assert_eq!(parse_pubkey(&k.nsec()), None, "secrets are not pubkeys");
        let mut bad = k.npub();
        bad.pop();
        bad.push(if k.npub().ends_with('q') { 'p' } else { 'q' });
        assert_eq!(parse_pubkey(&bad), None, "checksum");
        assert_eq!(parse_pubkey("abcd"), None);
    }

    #[test]
    fn hex_types() {
        assert!(H32::from_hex(&"ab".repeat(31)).is_none());
        assert!(H32::from_hex(&"ab".repeat(33)).is_none());
        assert!(H64::from_hex(&"0g".repeat(64)).is_none());
        let h = H32([0xab; 32]);
        assert_eq!(
            serde_json::to_string(&h).unwrap(),
            format!("\"{}\"", "ab".repeat(32))
        );
        assert!(serde_json::from_str::<H32>("\"abc\"").is_err());
        assert_eq!(format!("{h:?}"), h.hex());
    }

    #[test]
    fn from_pb_rejects_wrong_lengths() {
        let k = Keys::generate();
        let good = k.sign(K_POST, vec![], String::new()).to_pb();
        assert!(Event::from_pb(good.clone()).is_some());
        // a body that is not an EventBody, or has no 32-byte key
        assert!(
            Event::from_pb(crate::pb::Event {
                body: vec![0xff, 0xff, 0xff],
                ..good.clone()
            })
            .is_none()
        );
        let mut nokey: crate::pb::EventBody = crate::pb::decode(&good.body).unwrap();
        nokey.pubkey.clear();
        assert!(
            Event::from_pb(crate::pb::Event {
                body: crate::pb::encode(&nokey),
                ..good.clone()
            })
            .is_none()
        );
        assert!(
            Event::from_pb(crate::pb::Event {
                sig: vec![0; 32],
                ..good
            })
            .is_none()
        );
    }

    #[test]
    fn filter_fields() {
        let k = Keys::generate();
        let e = k.sign(K_POST, tags(&[&["c", "bio"], &["title", "T"]]), "x".into());
        let m = |f: Filter| f.matches(&e);
        let tag = Filter::tag;
        let mut other = e.id;
        other.0[15] ^= 1;
        assert!(m(Filter::default()));
        assert!(m(Filter {
            ids: Some(vec![e.id]),
            ..Default::default()
        }));
        assert!(
            !m(Filter {
                ids: Some(vec![other]),
                ..Default::default()
            }),
            "ids match exactly"
        );
        assert!(m(Filter {
            authors: Some(vec![e.pubkey, H32([0xff; 32])]),
            ..Default::default()
        }));
        assert!(m(Filter {
            since: Some(e.created_at),
            until: Some(e.created_at),
            ..Default::default()
        }));
        assert!(!m(Filter {
            since: Some(e.created_at + 1),
            ..Default::default()
        }));
        assert!(!m(Filter {
            until: Some(e.created_at - 1),
            ..Default::default()
        }));
        assert!(!m(Filter {
            kinds: Some(vec![1111]),
            ..Default::default()
        }));
        assert!(
            m(Filter {
                tags: vec![tag("c", &["math", "bio"])],
                ..Default::default()
            }),
            "OR within one tag"
        );
        assert!(
            !m(Filter {
                tags: vec![tag("c", &["bio"]), tag("t", &["x"])],
                ..Default::default()
            }),
            "AND across tags"
        );
        // over the wire: multi-letter tag filters and malformed ids are dropped
        let mut p = Filter {
            tags: vec![tag("title", &["nope"])],
            ..Default::default()
        }
        .to_pb();
        p.ids.push(vec![1, 2, 3]);
        let f = Filter::from_pb(&p);
        assert!(f.tags.is_empty() && f.ids.as_ref().is_some_and(|i| i.is_empty()));
    }

    #[test]
    fn tokenizer_and_search_filters() {
        let t: Vec<String> =
            tokens("The CRISPR-Cas9 off-target rate, über 5% (n=40) in β-cells").collect();
        assert_eq!(
            t,
            [
                "crispr", "cas9", "off", "target", "rate", "über", "40", "cells"
            ]
        );
        let k = Keys::generate();
        let e = k.sign(
            K_POST,
            vec![vec!["title".into(), "Mass spectrometry".into()]],
            "Cohort B shows marker X".into(),
        );
        let m = |q: &str| {
            Filter {
                search: Some(q.into()),
                ..Default::default()
            }
            .matches(&e)
        };
        assert!(m("spectrometry marker") && m("MASS") && m("cohort marker"));
        assert!(m("cohort x"), "one-letter words are not tokens");
        assert!(
            !m("zebrafish") && !m("marker zebrafish"),
            "all tokens must match"
        );
        assert!(m("the of"), "a query of only stopwords matches everything");
        let prof = crate::pb::Profile {
            name: "Doctor Argon".into(),
            about: "noble gases".into(),
            ..Default::default()
        };
        let p = k.sign_data(K_PROFILE, vec![], crate::pb::encode(&prof), TYPE_PROFILE, 1);
        assert!(
            Filter {
                search: Some("argon gases".into()),
                ..Default::default()
            }
            .matches(&p)
        );
        let f = Filter::from_pb(&crate::pb::Filter {
            search: " mass ".into(),
            kinds: vec![11],
            ..Default::default()
        });
        assert_eq!(f.search.as_deref(), Some("mass"));
        assert_eq!(Filter::from_pb(&f.to_pb()).search.as_deref(), Some("mass"));
        assert!(
            Filter::from_pb(&crate::pb::Filter {
                search: "  ".into(),
                ..Default::default()
            })
            .search
            .is_none()
        );
    }

    #[test]
    fn filter_pb_conversion() {
        let p = crate::pb::Filter {
            ids: vec![vec![0xab; 16], vec![0xcd; 32]],
            tags: vec![
                crate::pb::TagFilter {
                    name: "c".into(),
                    values: vec![Value::from("x").to_pb()],
                },
                crate::pb::TagFilter {
                    name: "long".into(),
                    values: vec![Value::from("y").to_pb()],
                },
            ],
            ..Default::default()
        };
        let f = Filter::from_pb(&p);
        assert_eq!(
            f.ids,
            Some(vec![Id([0xab; 16])]),
            "ids are 16 bytes; others are dropped"
        );
        assert_eq!(f.tags, vec![Filter::tag("c", &["x"])]);
        assert!(
            f.authors.is_none()
                && f.kinds.is_none()
                && f.since.is_none()
                && f.until.is_none()
                && f.limit.is_none()
        );
        assert_eq!(Filter::from_pb(&f.to_pb()).ids, f.ids);
    }
}
