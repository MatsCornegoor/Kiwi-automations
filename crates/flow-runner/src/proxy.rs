//! A tiny per-run HTTP(S) proxy that enforces the domain allowlist.
//!
//! Used by `isolation: strict`: the Seatbelt profile only allows outbound
//! connections to localhost, and `HTTPS_PROXY`/`HTTP_PROXY` point Claude and
//! the tools it runs at this proxy. CONNECT tunnels and absolute-form HTTP
//! requests to allowlisted hosts are relayed; everything else gets a 403.

use anyhow::{Context, Result};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Domains Claude Code itself needs when the whole process is proxied.
pub const CLAUDE_DOMAINS: &[&str] = &[
    "anthropic.com",
    "*.anthropic.com",
    "claude.ai",
    "*.claude.ai",
    "claude.com",
    "*.claude.com",
];

pub struct Proxy {
    pub port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Proxy {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Environment variables pointing tools at the proxy.
    pub fn env(&self) -> Vec<(String, String)> {
        let url = self.url();
        ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "all_proxy"]
            .iter()
            .map(|k| (k.to_string(), url.clone()))
            .chain([("NO_PROXY".to_string(), String::new()), ("no_proxy".to_string(), String::new())])
            .collect()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// `*.example.com` matches subdomains; anything else must match exactly.
pub fn allowed(host: &str, patterns: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    patterns.iter().any(|p| {
        let p = p.to_ascii_lowercase();
        match p.strip_prefix("*.") {
            Some(suffix) => host.ends_with(&format!(".{suffix}")),
            None => host == p,
        }
    })
}

type Log = Arc<Mutex<Option<std::fs::File>>>;

fn log(l: &Log, msg: &str) {
    if let Ok(mut g) = l.lock() {
        if let Some(f) = g.as_mut() {
            let _ = writeln!(f, "{msg}");
        }
    }
}

pub fn start(allowlist: Vec<String>, log_file: Option<PathBuf>) -> Result<Proxy> {
    let listener = TcpListener::bind("127.0.0.1:0").context("binding proxy")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let allow = Arc::new(allowlist);
    let logf: Log = Arc::new(Mutex::new(log_file.and_then(|p| std::fs::File::create(p).ok())));
    let handle = std::thread::spawn(move || {
        while !stop2.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let allow = allow.clone();
                    let logf = logf.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        if let Err(e) = handle_conn(stream, &allow, &logf) {
                            log(&logf, &format!("error {e:#}"));
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });
    Ok(Proxy { port, stop, handle: Some(handle) })
}

fn read_head(s: &mut TcpStream) -> Result<(String, Vec<u8>)> {
    s.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        let n = s.read(&mut chunk)?;
        if n == 0 {
            anyhow::bail!("client closed before sending a request");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos + 4]).into_owned();
            let rest = buf[pos + 4..].to_vec();
            s.set_read_timeout(None)?;
            return Ok((head, rest));
        }
        if buf.len() > 64 * 1024 {
            anyhow::bail!("request head too large");
        }
    }
}

fn split_host_port(hp: &str, default_port: u16) -> (String, u16) {
    if let Some(rest) = hp.strip_prefix('[') {
        // [ipv6]:port
        if let Some((h, p)) = rest.split_once("]:") {
            return (h.to_string(), p.parse().unwrap_or(default_port));
        }
        return (rest.trim_end_matches(']').to_string(), default_port);
    }
    match hp.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h.to_string(), p.parse().unwrap_or(default_port)),
        _ => (hp.to_string(), default_port),
    }
}

fn connect(host: &str, port: u16) -> Result<TcpStream> {
    let mut last = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(15)) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    match last {
        Some(e) => Err(e).with_context(|| format!("connecting to {host}:{port}")),
        None => anyhow::bail!("cannot resolve {host}"),
    }
}

fn relay(a: TcpStream, b: TcpStream) -> Result<()> {
    let (mut a_r, mut b_w) = (a.try_clone()?, b.try_clone()?);
    let t = std::thread::spawn(move || {
        let _ = std::io::copy(&mut a_r, &mut b_w);
        let _ = b_w.shutdown(Shutdown::Write);
    });
    let (mut b_r, mut a_w) = (b, a);
    let _ = std::io::copy(&mut b_r, &mut a_w);
    let _ = a_w.shutdown(Shutdown::Write);
    let _ = t.join();
    Ok(())
}

fn deny(mut s: TcpStream, host: &str, logf: &Log) -> Result<()> {
    log(logf, &format!("deny {host}"));
    let body = format!("flow: network access to {host} is not allowed for this run\n");
    let _ = write!(s, "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    Ok(())
}

fn handle_conn(mut client: TcpStream, allow: &[String], logf: &Log) -> Result<()> {
    let (head, rest) = read_head(&mut client)?;
    let first = head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_host_port(target, 443);
        if !allowed(&host, allow) {
            return deny(client, &host, logf);
        }
        let upstream = match connect(&host, port) {
            Ok(u) => u,
            Err(e) => {
                let _ = write!(client, "HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n");
                return Err(e);
            }
        };
        log(logf, &format!("allow {host}:{port}"));
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        if !rest.is_empty() {
            (&upstream).write_all(&rest)?;
        }
        return relay(client, upstream);
    }
    // Absolute-form plain HTTP: GET http://host[:port]/path HTTP/1.1
    let Some(after) = target.strip_prefix("http://") else {
        return deny(client, target, logf);
    };
    let hostport = after.split('/').next().unwrap_or("");
    let (host, port) = split_host_port(hostport, 80);
    if !allowed(&host, allow) {
        return deny(client, &host, logf);
    }
    let mut upstream = connect(&host, port)?;
    log(logf, &format!("allow http {host}:{port}"));
    upstream.write_all(head.as_bytes())?;
    upstream.write_all(&rest)?;
    relay(client, upstream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        let p = vec!["github.com".to_string(), "*.npmjs.org".to_string()];
        assert!(allowed("github.com", &p));
        assert!(allowed("GitHub.com.", &p));
        assert!(!allowed("api.github.com", &p));
        assert!(allowed("registry.npmjs.org", &p));
        assert!(!allowed("npmjs.org", &p));
        assert!(!allowed("evilgithub.com", &p));
        assert_eq!(split_host_port("example.com:8443", 443), ("example.com".into(), 8443));
        assert_eq!(split_host_port("example.com", 443), ("example.com".into(), 443));
        assert_eq!(split_host_port("[::1]:80", 443), ("::1".into(), 80));
    }

    #[test]
    fn tunnels_allowed_and_blocks_others() {
        // A local "upstream" echo server.
        let up = TcpListener::bind("127.0.0.1:0").unwrap();
        let up_port = up.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = up.accept() {
                let mut b = [0u8; 5];
                s.read_exact(&mut b).unwrap();
                s.write_all(&b).unwrap();
            }
        });
        let proxy = start(vec!["localhost".into()], None).unwrap();

        let mut c = TcpStream::connect(("127.0.0.1", proxy.port)).unwrap();
        write!(c, "CONNECT localhost:{up_port} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut resp = [0u8; 39];
        c.read_exact(&mut resp).unwrap();
        assert!(String::from_utf8_lossy(&resp).starts_with("HTTP/1.1 200"));
        c.write_all(b"hello").unwrap();
        let mut echo = [0u8; 5];
        c.read_exact(&mut echo).unwrap();
        assert_eq!(&echo, b"hello");

        let mut d = TcpStream::connect(("127.0.0.1", proxy.port)).unwrap();
        write!(d, "CONNECT example.com:443 HTTP/1.1\r\n\r\n").unwrap();
        let mut s = String::new();
        d.read_to_string(&mut s).unwrap();
        assert!(s.starts_with("HTTP/1.1 403"), "{s}");
        drop(proxy);
    }
}
