//! A small HTTP client for devices in this home, Spotify and updates.
use crate::util::{text, Res};
use native_tls::{TlsConnector, TlsStream};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// The time each wait has, says the caller. Together they have this long and a second more for every 4 kB, so that a slow
/// download goes on, but not something that sends a byte now and then for ever.
const PATIENCE: Duration = Duration::from_secs(30);
const HEAD: usize = 65536; // the most before the body, and the longest line
const TOO_SLOW: &str = "The answer takes too long";

pub struct Answer { pub code: u16, pub headers: Vec<(String, String)>, pub body: Vec<u8> }
impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> { self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()) }
}

pub struct Request<'a> { pub method: &'a str, pub path: &'a str, pub headers: &'a [(&'a str, &'a str)], pub body: &'a str }

fn tcp(host: &str, port: u16, timeout: Duration) -> Res<TcpStream> {
    let address = (host, port).to_socket_addrs().map_err(text)?.next().ok_or("No such address")?;
    let socket = TcpStream::connect_timeout(&address, timeout).map_err(text)?;
    socket.set_read_timeout(Some(timeout)).map_err(text)?;
    socket.set_write_timeout(Some(timeout)).map_err(text)?;
    let _ = socket.set_nodelay(true);
    Ok(socket)
}

/// A connection to a website with a certificate Windows trusts.
pub fn connect(host: &str, port: u16, timeout: Duration) -> Res<TlsStream<TcpStream>> {
    TlsConnector::new().map_err(text)?.connect(host, tcp(host, port, timeout)?).map_err(text)
}

/// One request without encryption, to a device in this home: most know nothing else.
pub fn local_at(host: &str, port: u16, request: &Request, timeout: Duration, most: usize) -> Res<Answer> {
    exchange(&mut tcp(host, port, timeout)?, &if port == 80 { host.to_string() } else { format!("{host}:{port}") }, request, most)
}
pub fn local(method: &str, ip: &str, port: u16, path: &str, headers: &[(&str, &str)], body: &str) -> Res<Answer> {
    let mut all = vec![("Connection", "close")];
    all.extend(headers);
    local_at(ip, port, &Request { method, path, headers: &all, body }, Duration::from_secs(3), 2_000_000)
}

/// A connection to a device with a certificate of its own, and that certificate. The caller must check it before sending anything.
pub fn connect_unchecked(host: &str, timeout: Duration) -> Res<(TlsStream<TcpStream>, Vec<u8>)> {
    let tls = TlsConnector::builder().danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true).use_sni(false).build().map_err(text)?;
    let stream = tls.connect(host, tcp(host, 443, timeout)?).map_err(text)?;
    let certificate = stream.peer_certificate().map_err(text)?.ok_or("No certificate")?.to_der().map_err(text)?;
    Ok((stream, certificate))
}

/// Sends one request and reads its answer, of at most `most` bytes. The connection can then be used again.
pub fn exchange(stream: &mut (impl Read + Write), host: &str, req: &Request, most: usize) -> Res<Answer> { exchange_within(PATIENCE, stream, host, req, most) }
fn exchange_within(patience: Duration, stream: &mut (impl Read + Write), host: &str, req: &Request, most: usize) -> Res<Answer> {
    let mut head = format!("{} {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: KB.Setup\r\nAccept: */*\r\n", req.method, req.path);
    for (k, v) in req.headers { head += &format!("{k}: {v}\r\n"); }
    if !req.body.is_empty() || req.method != "GET" { head += &format!("Content-Length: {}\r\n", req.body.len()); }
    stream.write_all(format!("{head}\r\n{}", req.body).as_bytes()).map_err(text)?;
    stream.flush().map_err(text)?;

    let mut r = Reader { stream, buf: Vec::new(), at: 0, most, began: Instant::now(), patience };
    let status = r.line()?;
    let code = status.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or("Unexpected answer")?;
    let mut headers = Vec::new();
    loop {
        let line = r.line()?;
        if line.is_empty() { break; }
        if r.at > HEAD { return Err("The answer is too large".into()); }
        if let Some((k, v)) = line.split_once(':') { headers.push((k.trim().to_lowercase(), v.trim().to_string())); }
    }
    let mut answer = Answer { code, headers, body: Vec::new() };
    if answer.header("transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        loop {
            let size = usize::from_str_radix(r.line()?.split(';').next().unwrap_or("").trim(), 16).map_err(text)?;
            if size == 0 { while !r.line()?.is_empty() {} break; }
            answer.body.extend(r.take(size)?);
            if answer.body.len() > most { return Err("The answer is too large".into()); }
            r.line()?;
        }
    } else if let Some(size) = answer.header("content-length").and_then(|s| s.parse().ok()) {
        answer.body = r.take(size)?;
    } else if code != 204 && code != 304 {
        loop { match r.fill() { Ok(()) => {} Err(e) if e == TOO_SLOW => return Err(e), Err(_) => break } }
        answer.body = r.buf[r.at..].to_vec();
    }
    Ok(answer)
}

struct Reader<'a, S: Read> { stream: &'a mut S, buf: Vec<u8>, at: usize, most: usize, began: Instant, patience: Duration }
impl<S: Read> Reader<'_, S> {
    fn fill(&mut self) -> Res<()> {
        if self.buf.len() > self.most + HEAD { return Err("The answer is too large".into()); }
        if self.began.elapsed() > self.patience + Duration::from_millis(self.buf.len() as u64 / 4) { return Err(TOO_SLOW.into()); }
        let mut part = [0u8; 16384];
        match self.stream.read(&mut part).map_err(text)? {
            0 => Err("The connection was closed".into()),
            n => { self.buf.extend(&part[..n]); Ok(()) }
        }
    }
    fn line(&mut self) -> Res<String> {
        let mut looked = self.at; // up to here there is no end of a line
        loop {
            if let Some(n) = self.buf[looked..].iter().position(|b| *b == b'\n') {
                let line = String::from_utf8_lossy(&self.buf[self.at..looked + n]).trim_end().to_string();
                self.at = looked + n + 1;
                return Ok(line);
            }
            looked = self.buf.len();
            if looked - self.at > HEAD { return Err("The answer is too large".into()); }
            self.fill()?;
        }
    }
    fn take(&mut self, size: usize) -> Res<Vec<u8>> {
        if size > self.most { return Err("The answer is too large".into()); }
        while self.buf.len() - self.at < size { self.fill()?; }
        let part = self.buf[self.at..self.at + size].to_vec();
        self.at += size;
        Ok(part)
    }
}

/// Gets a file from the web, also when it lies somewhere else by now. Only this computer may do without https, for tests.
pub fn download(url: &str, most: usize) -> Res<Vec<u8>> {
    let (mut url, time) = (url.to_string(), Duration::from_secs(30));
    for _ in 0..6 {
        let answer = match url.strip_prefix("http://127.0.0.1:").and_then(|u| u.split_once('/')) {
            Some((port, path)) => {
                let req = Request { method: "GET", path: &format!("/{path}"), headers: &[("Connection", "close")], body: "" };
                exchange(&mut tcp("127.0.0.1", port.parse().map_err(text)?, time)?, &format!("127.0.0.1:{port}"), &req, most)?
            }
            None => fetch("GET", &url, &[], "", time, most)?,
        };
        match answer.code {
            200 => return Ok(answer.body),
            301 | 302 | 303 | 307 | 308 => {
                let to = answer.header("location").unwrap_or("").to_string();
                if !to.starts_with("https://") { return Err("The download leads to an address that is not safe".into()); }
                url = to;
            }
            404 => return Err("No published version was found".into()),
            code => return Err(format!("The download failed with code {code}")),
        }
    }
    Err("The download leads from one address to the next".into())
}

/// One request to a website, as "https://host/path", on a connection of its own.
pub fn fetch(method: &str, url: &str, headers: &[(&str, &str)], body: &str, timeout: Duration, most: usize) -> Res<Answer> {
    let (host, path) = url.strip_prefix("https://").and_then(|u| u.split_once('/')).ok_or("Only https addresses are used")?;
    let mut all = vec![("Connection", "close")];
    all.extend(headers);
    exchange(&mut connect(host, 443, timeout)?, host, &Request { method, path: &format!("/{path}"), headers: &all, body }, most)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something that answers with `head`, then so many bytes, each after a short wait.
    struct Drips { head: &'static [u8], left: usize, wait: u64 }
    impl Read for Drips {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            if !self.head.is_empty() { let n = self.head.len(); to[..n].copy_from_slice(self.head); self.head = b""; return Ok(n); }
            if self.left == 0 { return Ok(0); }
            let n = if self.wait == 0 { self.left.min(to.len()) } else { 1 };
            crate::util::sleep(self.wait);
            to[..n].fill(b'a');
            self.left -= n;
            Ok(n)
        }
    }
    impl Write for Drips { fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { Ok(b.len()) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } }

    #[test]
    fn an_answer_has_an_end() {
        let ask = |head, left, wait| exchange_within(Duration::from_millis(60), &mut Drips { head, left, wait }, "x", &Request { method: "GET", path: "/", headers: &[], body: "" }, 2_000_000).map(|a| a.body.len());
        // It sends one byte at a time: in the head, in a body of a known size, and in one that lasts until it hangs up.
        for head in [&b"HTTP/1.1 200 OK\r\n"[..], b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n", b"HTTP/1.1 200 OK\r\n\r\n"] { assert_eq!(ask(head, 100, 2), Err(TOO_SLOW.into())); }
        assert_eq!(ask(b"HTTP/1.1 200 OK\r\n", 1_000_000, 0), Err("The answer is too large".into()), "a head without end");
        assert_eq!(ask(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n", 1_000_000, 0), Ok(1_000_000));
        assert_eq!(ask(b"HTTP/1.1 200 OK\r\n\r\n", 1_000_000, 0), Ok(1_000_000));
    }
}
