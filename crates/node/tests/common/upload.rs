//! A stand-in for IPFS as a node sees it: Kubo's RPC API (`POST /api/v0/add`,
//! `pin/add`, `pin/rm`, as pinning services offer it) and an HTTP gateway
//! (`GET /ipfs/CID`) serving what was added. CIDs are those Kubo gives small
//! files with `cid-version=1`: one raw block, base32(0x01 0x55 0x12 0x20 || sha256).
#![allow(dead_code)]

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub fn cid_of(data: &[u8]) -> String {
    let mut bytes = vec![0x01, 0x55, 0x12, 0x20];
    bytes.extend_from_slice(&Sha256::digest(data));
    const A: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut out, mut buf, mut bits) = (String::from("b"), 0u32, 0u32);
    for b in bytes {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(A[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(A[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Up,
    /// every RPC call fails
    Down,
}

#[derive(Default)]
pub struct Log {
    /// (request target, Authorization header, CID answered) for every add
    pub adds: Vec<(String, String, String)>,
    /// pin/add and pin/rm request targets
    pub pins: Vec<String>,
    /// gateway request targets
    pub gets: Vec<String>,
}

pub struct Upload {
    pub port: u16,
    pub log: Arc<Mutex<Log>>,
    pub files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

fn reply(s: &mut impl Write, status: &str, ctype: &str, body: &[u8]) {
    let _ = s.write_all(
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .as_bytes(),
    );
    let _ = s.write_all(body);
}

impl Upload {
    pub fn start(mode: Mode) -> Upload {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let log: Arc<Mutex<Log>> = Default::default();
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Default::default();
        let (lg, fs) = (log.clone(), files.clone());
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (log, files) = (lg.clone(), fs.clone());
                std::thread::spawn(move || {
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    let mut first = String::new();
                    if r.read_line(&mut first).is_err() || first.is_empty() {
                        return;
                    }
                    let (mut len, mut auth, mut boundary) = (0usize, String::new(), String::new());
                    loop {
                        let mut h = String::new();
                        r.read_line(&mut h).unwrap();
                        if h == "\r\n" || h.is_empty() {
                            break;
                        }
                        let lower = h.to_ascii_lowercase();
                        if let Some(v) = lower.strip_prefix("content-length:") {
                            len = v.trim().parse().unwrap();
                        }
                        if lower.starts_with("authorization:") {
                            auth = h["authorization:".len()..].trim().to_string();
                        }
                        if let Some(i) = h.find("boundary=") {
                            boundary = h[i + 9..].trim().to_string();
                        }
                    }
                    let mut body = vec![0; len];
                    r.read_exact(&mut body).unwrap();
                    let target = first.split(' ').nth(1).unwrap_or("").to_string();
                    let mut s = s;
                    // the gateway
                    if let Some(p) = target.strip_prefix("/ipfs/") {
                        log.lock().unwrap().gets.push(target.clone());
                        let cid = p.split(['/', '?']).next().unwrap_or("");
                        match files.lock().unwrap().get(cid) {
                            Some(d) => reply(&mut s, "200 OK", "application/octet-stream", d),
                            None => reply(&mut s, "404 Not Found", "text/plain", b"not found"),
                        }
                        return;
                    }
                    if mode == Mode::Down && target.starts_with("/api/v0/") {
                        reply(
                            &mut s,
                            "500 Internal Server Error",
                            "application/json",
                            b"{\"Message\":\"repo is locked\",\"Code\":0}",
                        );
                        return;
                    }
                    if target.starts_with("/api/v0/pin/") {
                        log.lock().unwrap().pins.push(target);
                        reply(&mut s, "200 OK", "application/json", b"{\"Pins\":[]}");
                        return;
                    }
                    if !target.starts_with("/api/v0/add?") {
                        reply(&mut s, "404 Not Found", "text/plain", b"");
                        return;
                    }
                    // the file: between the part's headers and the closing boundary
                    let start = body.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    let end = body.len() - format!("\r\n--{boundary}--\r\n").len();
                    let file = body[start..end].to_vec();
                    let cid = cid_of(&file);
                    log.lock().unwrap().adds.push((target, auth, cid.clone()));
                    let out = format!(
                        "{{\"Name\":\"file\",\"Hash\":\"{cid}\",\"Size\":\"{}\"}}\n",
                        file.len()
                    );
                    files.lock().unwrap().insert(cid, file);
                    reply(&mut s, "200 OK", "application/json", out.as_bytes());
                });
            }
        });
        Upload { port, log, files }
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}
