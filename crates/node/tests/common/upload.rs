//! A stand-in for an IPFS upload endpoint (Kubo's RPC `POST /api/v0/add`, as
//! pinning services offer it). It answers with the CID Kubo gives small files
//! with `cid-version=1`: one raw block, base32(0x01 0x55 0x12 0x20 || sha256).
#![allow(dead_code)]

use sha2::{Digest, Sha256};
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
    Honest,
    /// adds files some other way: answers with another CID
    OtherCid,
}

pub struct Upload {
    pub port: u16,
    /// (request target, Authorization header, CID answered) for every add
    pub adds: Arc<Mutex<Vec<(String, String, String)>>>,
}

impl Upload {
    pub fn start(mode: Mode) -> Upload {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let adds: Arc<Mutex<Vec<(String, String, String)>>> = Default::default();
        let log = adds.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let log = log.clone();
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
                    if !target.starts_with("/api/v0/add?") {
                        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                        return;
                    }
                    // the file: between the part's headers and the closing boundary
                    let start = body.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    let end = body.len() - format!("\r\n--{boundary}--\r\n").len();
                    let file = &body[start..end];
                    let cid = match mode {
                        Mode::Honest => cid_of(file),
                        Mode::OtherCid => cid_of(&[file, b"!"].concat()),
                    };
                    log.lock().unwrap().push((target, auth, cid.clone()));
                    let out = format!(
                        "{{\"Name\":\"file\",\"Hash\":\"{cid}\",\"Size\":\"{}\"}}\n",
                        file.len()
                    );
                    let _ = s.write_all(
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).as_bytes(),
                    );
                });
            }
        });
        Upload { port, adds }
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}
