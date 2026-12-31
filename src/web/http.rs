//! Just enough HTTP/1.1 for the files page: one request per connection.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

const MAX_HEAD_BYTES: u64 = 16 * 1024;
const MAX_JSON_BYTES: u64 = 256 * 1024;

pub struct Incoming {
    pub method: String,
    pub path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    pub length: u64,
    pub body: BufReader<TcpStream>,
}

impl Incoming {
    pub fn read(stream: TcpStream) -> std::io::Result<Self> {
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned());
        let mut body = BufReader::new(stream);
        let mut head = (&mut body).take(MAX_HEAD_BYTES);
        let mut line = String::new();
        head.read_line(&mut line)?;
        let mut words = line.split_whitespace();
        let (Some(method), Some(target)) = (words.next(), words.next()) else { return Err(bad("no request line")) };
        let (method, target) = (method.to_owned(), target.to_owned());
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            if head.read_line(&mut line)? == 0 {
                return Err(bad("headers cut off"));
            }
            let Some((name, value)) = line.trim_end().split_once(':') else {
                if line.trim_end().is_empty() {
                    break;
                }
                return Err(bad("odd header"));
            };
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let query = query.split('&').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.to_owned(), decode(value))).collect();
        let mut incoming = Self { method, path: path.to_owned(), query, headers, length: 0, body };
        incoming.length = incoming.header("content-length").map_or(Ok(0), |text| text.parse().map_err(|_| bad("odd length")))?;
        if incoming.header("expect").is_some() {
            incoming.body.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        Ok(incoming)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(header, _)| header == name).map(|(_, value)| value.as_str())
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.header("cookie")?.split(';').filter_map(|pair| pair.trim().split_once('=')).find(|(cookie, _)| *cookie == name).map(|(_, value)| value)
    }

    pub fn query(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str()).filter(|value| !value.is_empty())
    }

    pub fn json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, String> {
        if self.length > MAX_JSON_BYTES {
            return Err("that request is too long".into());
        }
        // Taken now, so nothing waits for more of it later.
        let length = std::mem::take(&mut self.length);
        serde_json::from_reader((&mut self.body).take(length)).map_err(|error| format!("could not read the request: {error}"))
    }
}

/// %-decoding, as `encodeURIComponent` writes it.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(hex.unwrap_or(bytes[at]));
        at += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// For a file name in a header: the plain characters as they are, the rest as %XX.
pub fn encode(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.".contains(&byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

pub struct Reply {
    pub status: &'static str,
    pub content_type: &'static str,
    pub extra_headers: Vec<(&'static str, String)>,
}

impl Reply {
    pub fn new(status: &'static str, content_type: &'static str) -> Self {
        Self { status, content_type, extra_headers: Vec::new() }
    }

    pub fn send(&self, stream: &mut TcpStream, length: u64, mut body: impl Read) -> std::io::Result<()> {
        // The policy lets the page run only what it came with, and nothing frame it.
        let mut head = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {length}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src data:; frame-ancestors 'none'\r\n",
            self.status, self.content_type
        );
        for (name, value) in &self.extra_headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        std::io::copy(&mut body, stream)?;
        stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_survive_the_way_there_and_back() {
        for name in ["a b.pdf", "50% off.pdf", "रिपोर्ट.epub", "%zz"] {
            assert_eq!(decode(&encode(name)), name);
        }
        assert_eq!(decode("100%"), "100%");
    }
}
