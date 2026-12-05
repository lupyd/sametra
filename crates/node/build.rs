//! Embeds the built web app (web/dist) into the node binary.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

type R = Result<(), Box<dyn std::error::Error>>;

fn main() -> R {
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    embed_web(&out)
}

/// Embed web/dist (built by `pnpm build`) as a static file table: path, bytes,
/// and an ETag from the content, so browsers can revalidate pages cheaply.
fn embed_web(out: &Path) -> R {
    // in the repository the app is ../../web/dist; a published crate carries a
    // copy (scripts/package.sh), used only where the repository's isn't there
    let dist = if Path::new("../../web/dist").is_dir() {
        Path::new("../../web/dist")
    } else {
        Path::new("web-dist")
    };
    println!("cargo:rerun-if-changed={}", dist.display());
    let mut files = vec![];
    if dist.is_dir() {
        walk(dist, dist, &mut files)?;
    }
    files.sort();
    let mut s = String::from("pub static FILES: &[(&str, &[u8], &str)] = &[\n");
    for (rel, abs) in &files {
        println!("cargo:rerun-if-changed={}", abs.display());
        let hash = Sha256::digest(std::fs::read(abs)?);
        let etag: String = hash.iter().take(12).map(|b| format!("{b:02x}")).collect();
        s.push_str(&format!(
            "    ({:?}, include_bytes!({:?}), \"\\\"{etag}\\\"\"),\n",
            rel,
            abs.canonicalize()?
        ));
    }
    s.push_str("];\n");
    std::fs::write(out.join("web_files.rs"), s)?;
    Ok(())
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> R {
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        if p.is_dir() {
            println!("cargo:rerun-if-changed={}", p.display());
            walk(root, &p, out)?;
        } else {
            let rel = p.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
            out.push((format!("/{rel}"), p));
        }
    }
    Ok(())
}
