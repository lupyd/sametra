use sametra_node::event::Keys;
use sametra_node::{http, node};
use std::path::PathBuf;

const USAGE: &str = "sametra — P2P collective knowledge & research pooling node

USAGE:
  sametra [run] [OPTIONS]        run a node (relay + API + web UI on one port)
  sametra id [--data DIR] [--show-secret]   print this node's identity (creates one if missing)
  sametra connect HARNESS        give an agent harness its own node and tools, in one line:
                                 claude, codex, gemini, agy, pi; opencode with --url (see below)
  sametra mcp [--node]           MCP server over stdio (official rmcp SDK). --node: use the local
                                 node, or run one inside this process while the agent runs
  sametra agent [init|status]    run your agent unattended, within limits and a focus you set in
                                 DATA/agent.toml (`agent init` writes one): sessions start on
                                 notifications or on a timer; --once runs one now
  sametra mcp --http ADDR        MCP over Streamable HTTP at http://ADDR/mcp (harnesses that take a URL)
  sametra call TOOL [JSON|-]     call a node tool from the shell, e.g. sametra call search '{\"query\":\"zebrafish\"}'
                                 (- reads the JSON from stdin)
  sametra tools                  print tool schemas (JSON)
  sametra --version              print the version
  (mcp/call/connect take --api http(s)://…, --token T, --tls-ca FILE; connect takes --url URL,
   --print; see `sametra mcp --help`)

RUN OPTIONS:
  --listen ADDR          HTTP, API, app and client relay on TCP; nodes connect over libp2p:
                         QUIC on the UDP port with the same number, or WebSocket (/p2p) on the
                         TCP one where UDP is blocked [default: 0.0.0.0:42424]
  --data DIR             data directory              [default: $SAMETRA_DATA or ~/.local/share/sametra]
  --peer ADDR            bootstrap peer: host:port (QUIC on that UDP port, else WebSocket on
                         that TCP port), https://host (WebSocket, through any web proxy) or a
                         multiaddr such as /ip4/1.2.3.4/udp/42424/quic-v1/p2p/<id> (repeatable)
                         [or $SAMETRA_PEERS, comma-separated; default: https://sametra.lupyd.com]
  --no-default-peers     without --peer, join no network until a peer dials in
  --public ADDR          address others can dial you at (host:port, https://host or multiaddr);
                         makes the node a Kademlia server and a relay for nodes that take no
                         inbound connections [or $SAMETRA_PUBLIC]
  --outbound-only        take no inbound connections: dial out only, and be reached through the
                         public nodes that relay for this one (nodes without --public keep a
                         relay slot on up to two of them either way)
  --follow ID            keep this post and everything under it (repeatable; matters with
                         --no-relay-all)
  --no-relay-all         keep only what this node follows, mentions and small metadata
                         (default: relay everything)
  --disk-cache SIZE      size limit of the event database on disk (e.g. 500M, 2G, 1T), or off to
                         keep it in memory and write no events to disk [default: 2G]
  --memory-db SIZE       its size limit when it is kept in memory (--disk-cache off) [default: 512M]
  --memory-cache SIZE    decoded events memory keeps; the rest is read from the database, whose
                         hot pages the OS keeps cached [default: 128M]
  --max-peers N          outbound connections         [default: 8]
  --keep STRATEGY        what to keep when the cache is full: balanced (reputation and use),
                         reputation, popularity or recent [default: balanced]
  --forget-after-days N  also forget others' unpinned posts older than this [default: never]
  --api-token TOKEN      the secret for using this node's own key and managing it over the API
                         ('Authorization: Bearer TOKEN') [default: DATA/api-token, made on first
                         start; `sametra call/mcp/agent` on this machine read it from there]
  --threads N            worker threads               [default: 2]
  --log FILTER           what to log: a level (debug) or an EnvFilter (warn,sametra_node=debug)
                         [default: $SAMETRA_LOG, $RUST_LOG, or info for sametra, warn for the rest]
  --log-format F         compact (default), pretty or json; logs go to stderr

TLS (optional; the port then serves both plain and TLS connections):
  --tls-cert FILE        certificate chain (PEM) for HTTPS/WSS on --listen
  --tls-key FILE         private key (PEM)

FILES (IPFS, by proxy: the node runs no IPFS; it uploads to IPFS and reads from IPFS gateways):
  --ipfs-upload URL      upload added files at once to this IPFS RPC API (a Kubo, or a pinning
                         service with the same API); repeatable [or $SAMETRA_IPFS_UPLOAD,
                         comma-separated]. Without one, files cannot be added. [default: none]
  --ipfs-upload-auth V   Authorization header for them, e.g. \"Bearer T\" [or $SAMETRA_IPFS_UPLOAD_AUTH]
  --ipfs-gateway URL     read files from this IPFS HTTP gateway; repeatable, or 'none'
                         [or $SAMETRA_IPFS_GATEWAYS; default: https://ipfs.io, https://dweb.link]
  --file-cache SIZE      keep recently read files, up to SIZE, e.g. 500M  [default: no cache]
  --ipfs-max-file-mb N   largest file /ipfs/ proxies [default: 64]
  --no-ipfs              no files

EMBEDDINGS (optional; standing then carries across posts on close subjects, in any tree):
  --embed-api URL        an OpenAI-compatible API, e.g. http://127.0.0.1:11434/v1 (Ollama)
                         [or $SAMETRA_EMBED_API; default: none, closeness from the post tree]
  --embed-model NAME     the model to ask for, e.g. nomic-embed-text [or $SAMETRA_EMBED_MODEL]
  --embed-key KEY        sent as 'Authorization: Bearer KEY' [or $SAMETRA_EMBED_KEY]

IDENTITY:
  Key is read from $SAMETRA_KEY (nsec or hex) or DATA/key; generated on first run.
";

fn data_dir(args: &[String]) -> PathBuf {
    if let Some(d) = opt(args, "--data") {
        return d.into();
    }
    if let Ok(d) = std::env::var("SAMETRA_DATA") {
        return d.into();
    }
    // Windows keeps per-user application data under %LOCALAPPDATA%
    #[cfg(windows)]
    if let Ok(d) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(d).join("sametra");
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".local/share/sametra")
}

fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}
fn opts(args: &[String], name: &str) -> Vec<String> {
    args.windows(2)
        .filter(|w| w[0] == name)
        .map(|w| w[1].clone())
        .collect()
}
fn num<T: std::str::FromStr>(args: &[String], name: &str, d: T) -> T {
    opt(args, name)
        .map(|v| {
            v.parse()
                .unwrap_or_else(|_| die(&format!("bad value for {name}")))
        })
        .unwrap_or(d)
}
/// Where a node joins the network when told nothing else.
const DEFAULT_PEERS: &[&str] = &["https://sametra.lupyd.com"];

/// The addresses in $SAMETRA_PEERS; `none` is an empty list. Blank (as when a
/// compose file passes on a variable nobody set) counts as not given.
fn peer_list(env: &str) -> Option<Vec<String>> {
    let given: Vec<&str> = env
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    (!given.is_empty()).then(|| {
        given
            .into_iter()
            .filter(|s| *s != "none")
            .map(String::from)
            .collect()
    })
}

/// Bootstrap peers: `--peer` (repeatable), else $SAMETRA_PEERS (comma-separated;
/// `none` for none), else the default; `--no-default-peers` turns the default off.
fn peers(args: &[String]) -> Vec<String> {
    let given = opts(args, "--peer");
    if !given.is_empty() {
        return given;
    }
    if let Some(given) = std::env::var("SAMETRA_PEERS")
        .ok()
        .and_then(|v| peer_list(&v))
    {
        return given;
    }
    if args.iter().any(|a| a == "--no-default-peers") {
        return vec![];
    }
    DEFAULT_PEERS.iter().map(|s| s.to_string()).collect()
}

/// A size flag, or `d` when it is absent.
fn size_arg(args: &[String], name: &str, d: u64) -> u64 {
    opt(args, name)
        .map(|v| {
            parse_size(&v)
                .unwrap_or_else(|| die(&format!("{name}: '{v}' is not a size (e.g. 500M, 2G)")))
        })
        .unwrap_or(d)
}
/// A size such as 1048576, 500K, 500M, 2G or 1T (powers of 1024).
fn parse_size(s: &str) -> Option<u64> {
    let s = s
        .trim()
        .trim_end_matches(['B', 'b'])
        .trim_end_matches(['i']);
    let (num, unit) = s.split_at(s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len()));
    let shift = match unit.to_ascii_uppercase().as_str() {
        "" => 0,
        "K" => 10,
        "M" => 20,
        "G" => 30,
        "T" => 40,
        _ => return None,
    };
    let n: f64 = num
        .trim()
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite() && *n >= 0.0)?;
    Some((n * (1u64 << shift) as f64) as u64)
}

fn die(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(2)
}

fn load_keys(dir: &PathBuf) -> Keys {
    if let Ok(k) = std::env::var("SAMETRA_KEY") {
        return Keys::parse(&k).unwrap_or_else(|e| die(&format!("SAMETRA_KEY: {e}")));
    }
    let path = dir.join("key");
    if let Ok(s) = std::fs::read_to_string(&path) {
        return Keys::parse(&s).unwrap_or_else(|e| die(&format!("{}: {e}", path.display())));
    }
    std::fs::create_dir_all(dir).unwrap_or_else(|e| die(&e.to_string()));
    let k = Keys::try_generate().unwrap_or_else(|e| die(&e));
    std::fs::write(&path, k.secret_hex()).unwrap_or_else(|e| die(&e.to_string()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    tracing::info!(path = %path.display(), "generated a new identity");
    k
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(
        args.first().map(String::as_str),
        Some("-V" | "--version" | "version")
    ) {
        println!("sametra {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let cmd = if args.first().is_some_and(|a| !a.starts_with('-')) {
        args.remove(0)
    } else {
        "run".into()
    };
    let delegated = matches!(
        cmd.as_str(),
        "mcp" | "call" | "tools" | "connect" | "skill" | "agent"
    );
    if let Err(e) = sametra_mcp::logging::init(&args) {
        die(&e);
    }
    if !delegated && args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return;
    }
    match cmd.as_str() {
        "run" => run(&args),
        "id" => {
            let k = load_keys(&data_dir(&args));
            println!("npub:   {}\npubkey: {}", k.npub(), k.pubkey.hex());
            if args.iter().any(|a| a == "--show-secret") {
                println!("nsec:   {}", k.nsec());
            }
        }
        // agent front ends live in sametra-mcp (also shipped as the standalone `sametra-mcp`)
        "mcp" if args.iter().any(|a| a == "--node") => {
            ensure_node(&args);
            let mut rest: Vec<String> = with_token(&args)
                .into_iter()
                .filter(|a| a != "--node")
                .collect();
            // this machine's agent policy applies to every harness it connects
            let policy = data_dir(&args).join(sametra_mcp::policy::FILE);
            if opt(&args, "--policy").is_none() && policy.exists() {
                rest.extend(["--policy".to_string(), policy.display().to_string()]);
            }
            std::process::exit(sametra_mcp::cli(
                &[vec!["mcp".to_string()], strip_node_flags(&rest)].concat(),
            ))
        }
        "agent" if !args.iter().any(|a| a == "-h" || a == "--help") => {
            let policy = opt(&args, "--policy")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir(&args).join(sametra_mcp::policy::FILE));
            let sub = sametra_mcp::positionals(&args)
                .first()
                .cloned()
                .unwrap_or_default();
            if sub.is_empty() || sub == "run" {
                ensure_node(&args); // the node runs here for as long as the agent does
            }
            let exe = std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "sametra".into());
            let mut server = vec![
                exe,
                "mcp".into(),
                "--node".into(),
                "--data".into(),
                data_dir(&args).display().to_string(),
            ];
            for flag in ["--api", "--policy"] {
                for w in args.windows(2).filter(|w| w[0] == flag) {
                    server.extend([w[0].clone(), w[1].clone()]);
                }
            }
            std::process::exit(sametra_mcp::agent_cli(
                &[vec![cmd.clone()], args.clone()].concat(),
                &server,
                &policy,
                sametra_mcp::client_from_args(&with_token(&args)),
            ))
        }
        "connect" if !args.iter().any(|a| a == "-h" || a == "--help") => {
            let pos = sametra_mcp::positionals(&args);
            let Some(harness) = pos.first() else {
                die("usage: sametra connect HARNESS (claude, codex, gemini, agy, opencode, pi)")
            };
            let mut server = sametra_mcp::launcher();
            let exe = server.join(" ");
            // the harness launches `sametra mcp --node`: the agent gets this machine's
            // node, or its own one while it runs, with a persistent identity
            server.extend([
                "mcp".into(),
                "--node".into(),
                "--data".into(),
                data_dir(&args).display().to_string(),
            ]);
            for flag in ["--api", "--peer", "--follow"] {
                for w in args.windows(2).filter(|w| w[0] == flag) {
                    server.extend([w[0].clone(), w[1].clone()]);
                }
            }
            let url = opt(&args, "--url");
            std::process::exit(sametra_mcp::connect_cli(
                harness,
                &server,
                url.as_deref(),
                args.iter().any(|a| a == "--print"),
                &format!("{exe} call"),
            ))
        }
        "mcp" | "call" | "tools" | "agent" => std::process::exit(sametra_mcp::cli(
            &[vec![cmd.clone()], with_token(&args)].concat(),
        )),
        "connect" | "skill" => {
            std::process::exit(sametra_mcp::cli(&[vec![cmd.clone()], args].concat()))
        }
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    }
}

/// Local tools use this node's own key with the token it keeps in DATA/api-token
/// (reading needs none, and people sign with their own keys). Added only for a
/// node on this machine, and only when no token was given.
fn with_token(args: &[String]) -> Vec<String> {
    let mut out = args.to_vec();
    if opt(args, "--token").is_some() || std::env::var("SAMETRA_TOKEN").is_ok() {
        return out;
    }
    let api = opt(args, "--api")
        .or(std::env::var("SAMETRA_API").ok())
        .unwrap_or_else(|| "http://127.0.0.1:42424".into());
    let host = api
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
        return out;
    }
    if let Ok(t) = std::fs::read_to_string(data_dir(args).join("api-token")) {
        out.extend(["--token".to_string(), t.trim().to_string()]);
    }
    out
}

/// `--node`: make sure a node answers at the API address; if none does, start one
/// in this process (in the background) with this data directory, and wait for it.
fn ensure_node(args: &[String]) {
    let api = opt(args, "--api")
        .or(std::env::var("SAMETRA_API").ok())
        .unwrap_or_else(|| "http://127.0.0.1:42424".into());
    let Some(addr) = api
        .strip_prefix("http://")
        .map(|a| a.trim_end_matches('/').to_string())
    else {
        die("--node needs an http:// API address on this machine")
    };
    if std::net::TcpStream::connect(&addr).is_ok() {
        return; // a node is already running here: share it
    }
    let mut node_args = vec!["--listen".to_string(), addr.clone()];
    for flag in NODE_FLAGS {
        for w in args.windows(2).filter(|w| w[0] == *flag) {
            node_args.extend([w[0].clone(), w[1].clone()]);
        }
    }
    node_args.extend(
        args.iter()
            .filter(|a| NODE_SWITCHES.contains(&a.as_str()))
            .cloned(),
    );
    std::thread::spawn(move || run(&node_args));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while std::net::TcpStream::connect(&addr).is_err() {
        if std::time::Instant::now() > end {
            die(&format!("the node did not start on {addr}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// Node flags `mcp --node` and `agent` pass on to the node they start.
const NODE_FLAGS: &[&str] = &[
    "--data",
    "--peer",
    "--follow",
    "--public",
    "--file-cache",
    "--ipfs-upload",
    "--ipfs-upload-auth",
    "--ipfs-gateway",
    "--ipfs-max-file-mb",
    "--embed-api",
    "--embed-model",
    "--embed-key",
];
const NODE_SWITCHES: &[&str] = &[
    "--no-ipfs",
    "--no-relay-all",
    "--outbound-only",
    "--no-default-peers",
];

/// Node-only flags are not for the MCP server.
fn strip_node_flags(args: &[String]) -> Vec<String> {
    let mut out = vec![];
    let mut i = 0;
    while i < args.len() {
        if NODE_SWITCHES.contains(&args[i].as_str()) {
            i += 1;
        } else if NODE_FLAGS.contains(&args[i].as_str()) {
            i += 2;
        } else {
            out.push(args[i].clone());
            i += 1;
        }
    }
    out
}

fn run(args: &[String]) {
    let data = data_dir(args);
    let keys = load_keys(&data);
    let cfg = node::Config {
        listen: opt(args, "--listen").unwrap_or_else(|| "0.0.0.0:42424".into()),
        data,
        peers: peers(args),
        public_addr: opt(args, "--public")
            .or(std::env::var("SAMETRA_PUBLIC").ok())
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .inspect(|a| {
                sametra_node::p2p::parse_addr(a).unwrap_or_else(|e| die(&format!("--public {e}")));
            }),
        outbound_only: args.iter().any(|a| a == "--outbound-only"),
        follow: opts(args, "--follow")
            .iter()
            .map(|f| {
                sametra_node::event::Id::from_hex(f).unwrap_or_else(|| {
                    die(&format!("--follow takes a post id (a UUID), not '{f}'"))
                })
            })
            .collect(),
        relay_all: !args.iter().any(|a| a == "--no-relay-all"),
        memory_cache: size_arg(args, "--memory-cache", node::DEFAULT_MEMORY_CACHE).max(1 << 20),
        memory_db: size_arg(args, "--memory-db", node::DEFAULT_MEMORY_DB).max(16 << 20),
        disk_cache: match opt(args, "--disk-cache") {
            None => Some(node::DEFAULT_DISK_CACHE),
            Some(s) if s == "off" => None,
            Some(s) => Some(
                parse_size(&s)
                    .unwrap_or_else(|| {
                        die(&format!(
                            "--disk-cache: '{s}' is not a size (e.g. 500M, 2G) or off"
                        ))
                    })
                    .max(16 << 20),
            ),
        },
        max_peers: num(args, "--max-peers", 8usize),
        keep: opt(args, "--keep")
            .map(|k| k.parse().unwrap_or_else(|e: String| die(&e)))
            .unwrap_or(node::Keep::Balanced),
        max_age: opt(args, "--forget-after-days").map(|d| {
            d.parse::<u64>()
                .unwrap_or_else(|_| die("--forget-after-days takes a number of days"))
                * 86400
        }),
        api_token: opt(args, "--api-token").or(std::env::var("SAMETRA_API_TOKEN").ok()),
        tls_cert: opt(args, "--tls-cert").map(PathBuf::from),
        tls_key: opt(args, "--tls-key").map(PathBuf::from),
    };
    #[cfg(feature = "ipfs")]
    let ipfs_cfg = (!args.iter().any(|a| a == "--no-ipfs")).then(|| {
        let list = |flag: &str, env: &str| -> Vec<String> {
            opts(args, flag)
                .into_iter()
                .chain(
                    std::env::var(env)
                        .unwrap_or_default()
                        .split(',')
                        .map(String::from),
                )
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };
        let gateways = list("--ipfs-gateway", "SAMETRA_IPFS_GATEWAYS");
        let gateways = if gateways.is_empty() {
            sametra_node::ipfs::DEFAULT_GATEWAYS
                .iter()
                .map(|s| s.to_string())
                .collect()
        } else {
            gateways.into_iter().filter(|g| g != "none").collect()
        };
        sametra_node::ipfs::Config {
            uploads: list("--ipfs-upload", "SAMETRA_IPFS_UPLOAD"),
            upload_auth: opt(args, "--ipfs-upload-auth")
                .or(std::env::var("SAMETRA_IPFS_UPLOAD_AUTH").ok()),
            gateways,
            cache: opt(args, "--file-cache")
                .map(|s| {
                    parse_size(&s).unwrap_or_else(|| {
                        die(&format!(
                            "--file-cache: '{s}' is not a size such as 500M or 20G"
                        ))
                    })
                })
                .unwrap_or(0),
            max_file: num(args, "--ipfs-max-file-mb", 64u64) << 20,
        }
    });
    #[cfg(feature = "embed")]
    let embed_cfg = opt(args, "--embed-api")
        .or(std::env::var("SAMETRA_EMBED_API").ok())
        .filter(|s| !s.is_empty())
        .map(|api| sametra_node::embed::Config {
            api,
            model: opt(args, "--embed-model")
                .or(std::env::var("SAMETRA_EMBED_MODEL").ok())
                .unwrap_or_default(),
            auth: opt(args, "--embed-key")
                .or(std::env::var("SAMETRA_EMBED_KEY").ok())
                .map(|k| format!("Bearer {k}")),
        });
    #[cfg(feature = "embed")]
    let embedder = embed_cfg.map(|c| {
        std::sync::Arc::new(sametra_node::embed::Embedder::new(c).unwrap_or_else(|e| die(&e)))
    });
    #[cfg(not(feature = "embed"))]
    if opt(args, "--embed-api").is_some() {
        die("this build has no embeddings support (feature `embed`)");
    }
    let json_logs = sametra_mcp::logging::json(args);
    let threads = num(args, "--threads", 2usize).max(1);
    let rt = if threads == 1 {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    } else {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(threads)
            .enable_all()
            .build()
    }
    .unwrap_or_else(|e| die(&format!("could not start the async runtime: {e}")));
    rt.block_on(async move {
        let mut cfg = cfg;
        let listen = cfg.listen.clone();
        let listener = tokio::net::TcpListener::bind(&listen).await.unwrap_or_else(|e| die(&format!("bind {listen}: {e}")));
        let local = listener.local_addr().map(|a| a.to_string()).unwrap_or(listen);
        let listen_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        // QUIC takes the UDP port with the same number (also when port 0 picked one)
        cfg.listen = local.clone();
        let node = node::Node::new(cfg, keys).unwrap_or_else(|e| die(&format!("starting node: {e}")));
        let (cached, disk) = {
            let st = node.store.lock();
            let (b, l, n, on_disk) = st.usage();
            let (_, mem, _) = st.memory();
            let disk = format!(
                "{n} events {} ({} of {} MiB); {} MiB memory cache",
                if on_disk { "on disk" } else { "in memory, nothing written" },
                b >> 20,
                l >> 20,
                mem >> 20
            );
            (st.len(), disk)
        };
        let tls = node.cfg.tls_cert.is_some();
        // the banner is for people; with JSON logs the same facts go out as one event
        if !json_logs {
            eprintln!(
                "sametra node {}\n  identity  {}\n  listening {local} (relay {}, API /api/, UI /)\n  cache     {disk}",
                env!("CARGO_PKG_VERSION"),
                node.keys.npub(),
                if tls { "ws:// + wss://" } else { "ws://" },
            );
        }
        tracing::info!(version = env!("CARGO_PKG_VERSION"), npub = %node.keys.npub(), %local, tls, cached, cache = %disk, relay_all = node.cfg.relay_all, "node started");
        #[cfg(feature = "ipfs")]
        if let Some(c) = ipfs_cfg {
            let store = node.cfg.data.join("store");
            let ipfs = std::sync::Arc::new(sametra_node::ipfs::Ipfs::new(c, Some(&store)).unwrap_or_else(|e| die(&e)));
            let uploads = if ipfs.cfg.uploads.is_empty() {
                "no uploads (--ipfs-upload)".to_string()
            } else {
                format!("uploads to {}", ipfs.cfg.uploads.join(", "))
            };
            let cache = match &ipfs.cache {
                Some(c) => format!("cache {} MB", c.limit >> 20),
                None => "no cache".into(),
            };
            if !json_logs {
                eprintln!(
                    "  files     {uploads}; reads via {}; {cache}",
                    if ipfs.cfg.gateways.is_empty() { "no gateway".to_string() } else { ipfs.cfg.gateways.join(", ") }
                );
            }
            tracing::info!(uploads = ?ipfs.cfg.uploads, gateways = ?ipfs.cfg.gateways, cache = ipfs.cache.as_ref().map_or(0, |c| c.limit), "files");
            let _ = node.ipfs.set(ipfs);
        }
        #[cfg(feature = "embed")]
        if let Some(emb) = embedder {
            if !json_logs {
                eprintln!("  embed     {} at {} ({} posts embedded)", emb.cfg.model, emb.cfg.api, node.vectors.read().len());
            }
            let _ = node.embedder.set(emb.clone());
            sametra_node::embed::spawn(node.clone(), emb);
        }
        node.start_p2p().unwrap_or_else(|e| die(&format!("starting the network: {e}")));
        if !json_logs {
            let id = node.p2p.get().map(|p| p.peer_id.to_string()).unwrap_or_default();
            eprintln!("  p2p       QUIC on udp/{listen_port}, WebSocket on tcp/{listen_port} (peer {id})");
        }
        node::spawn_background(node.clone());
        tokio::select! {
            _ = http::serve(node.clone(), listener) => {}
            _ = tokio::signal::ctrl_c() => { tracing::info!("shutting down"); }
            _ = terminated() => { tracing::info!("terminated; shutting down"); }
        }
        if let Some(p) = node.p2p.get() {
            p.stop().await;
        }
        node.save_state();
        node.store.lock().close();
        node.save_vectors();
    });
}

/// SIGTERM (what `docker stop` and service managers send), so the node saves
/// its state on the way out as it does for Ctrl-C.
async fn terminated() {
    #[cfg(unix)]
    if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        s.recv().await;
        return;
    }
    std::future::pending::<()>().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn flag_parsing() {
        let args = a(&[
            "--peer",
            "ws://a",
            "--follow",
            "m",
            "--peer",
            "ws://b",
            "--max-peers",
            "3",
            "--no-relay-all",
        ]);
        assert_eq!(opt(&args, "--follow").as_deref(), Some("m"));
        assert_eq!(opt(&args, "--listen"), None);
        assert_eq!(opts(&args, "--peer"), ["ws://a", "ws://b"]);
        assert_eq!(num(&args, "--max-peers", 8usize), 3);
        assert_eq!(num(&args, "--max-events", 7usize), 7);
        assert_eq!(parse_size("2G"), Some(2 << 30));
        assert_eq!(parse_size("500M"), Some(500 << 20));
        assert_eq!(parse_size("1.5GiB"), Some(3 << 29));
        assert_eq!(parse_size("4096"), Some(4096));
        assert_eq!(parse_size("lots"), None);
        assert_eq!(opt(&a(&["--data"]), "--data"), None, "flag without value");
    }

    #[test]
    fn peers_from_the_environment() {
        assert_eq!(
            peer_list("a.example:42424, b.example:42424,"),
            Some(a(&["a.example:42424", "b.example:42424"]))
        );
        assert_eq!(peer_list("none"), Some(vec![]));
        // blank is not given: the node still joins the network
        assert_eq!(peer_list(""), None);
        assert_eq!(peer_list(" , "), None);
    }

    #[test]
    fn data_dir_prefers_flag() {
        assert_eq!(data_dir(&a(&["--data", "/tmp/x"])), PathBuf::from("/tmp/x"));
    }
}
