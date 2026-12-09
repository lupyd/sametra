//! Generates quick-protobuf types from the workspace schema (proto/sametra.proto).
use std::path::PathBuf;

/// Bytes fields that hold event ids (16-byte UUIDv7s): UUID strings in JSON.
const ID_FIELDS: &[&str] = &[
    "id",
    "ids",
    "event_id",
    "parent",
    "root",
    "refs",
    "following",
    "pins",
    "builds_on",
    "focus",
    "within",
    "event",
    "near",
    "post",
    "result_id",
    "request",
    "after",
    "before",
    "parents",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    // in the repository the schema is ../../proto; a published crate carries a
    // copy (scripts/package.sh), used only where the repository's isn't there
    let dir = if std::path::Path::new("../../proto/sametra.proto").is_file() {
        PathBuf::from("../../proto")
    } else {
        PathBuf::from(".")
    };
    println!(
        "cargo:rerun-if-changed={}",
        dir.join("sametra.proto").display()
    );
    let raw = out.join("sametra_raw.rs");
    let cfg = pb_rs::ConfigBuilder::new(&[dir.join("sametra.proto")], Some(&raw), None, &[dir])?
        .single_module(true)
        .dont_use_cow(true)
        .headers(false)
        .custom_struct_derive(vec!["serde::Serialize".into(), "serde::Deserialize".into()])
        .build();
    pb_rs::types::FileDescriptor::run(&cfg)?;
    // `include!` can't take inner attributes; the JSON bridge wants missing fields = defaults.
    let src = std::fs::read_to_string(&raw)?;
    let mut fixed = String::new();
    for line in src.lines() {
        if line.trim_start().starts_with("#!") {
            continue;
        }
        // bytes in JSON are base64, as in protobuf's JSON mapping; event ids are
        // UUID strings, so people and agents can read and paste them
        let t = line.trim_start();
        let field = t
            .strip_prefix("pub ")
            .and_then(|f| f.split(':').next())
            .unwrap_or("");
        let id = ID_FIELDS.contains(&field);
        if t.starts_with("pub ") && t.ends_with(": Vec<u8>,") {
            fixed.push_str(if id {
                "    #[serde(with = \"crate::uuid_json\")]\n"
            } else {
                "    #[serde(with = \"crate::b64\")]\n"
            });
        } else if t.starts_with("pub ") && t.ends_with(": Vec<Vec<u8>>,") {
            fixed.push_str(if id {
                "    #[serde(with = \"crate::uuid_json::many\")]\n"
            } else {
                "    #[serde(with = \"crate::b64::many\")]\n"
            });
        }
        fixed.push_str(line);
        fixed.push('\n');
        if line.trim_start().starts_with("#[derive(") && line.contains("serde::Deserialize") {
            // strict: a key that is not a field is an error, not quietly dropped
            fixed.push_str("#[serde(default, deny_unknown_fields)]\n");
        }
    }
    std::fs::write(out.join("sametra.rs"), fixed)?;
    Ok(())
}
