//! Serves the files page and passes what it asks for on to the app.

use super::files::Request;
use super::http::{encode, Incoming, Reply};
use super::Access;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 8080;
const PAGE: &str = include_str!("index.html");
const COOKIE: &str = "marginalia";
/// Sent by the page with every change; another site's page can't add it.
const PAGE_HEADER: &str = "x-marginalia";
const ACCEPT_INTERVAL: Duration = Duration::from_millis(100);
/// A computer that goes quiet for this long mid-request is given up on.
const STREAM_TIMEOUT: Duration = Duration::from_secs(30);
/// The app answers between frames; it is only slow while opening a big book.
const APP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONNECTIONS: usize = 16;
const WRONG_CODES_ALLOWED: u32 = 5;
const WRONG_CODES_PAUSE: Duration = Duration::from_secs(60);
const COPY_BYTES: usize = 64 * 1024;
/// Left free on the tablet whatever is uploaded, so notes can always be saved.
const SPACE_KEPT_FREE: u64 = 200 * 1024 * 1024;

/// Something the page asked for, waiting for the app's answer.
pub struct Asked {
    pub request: Request,
    pub answer: Sender<Result<Value, String>>,
}

pub struct WebServer {
    asked: Receiver<Asked>,
    shared: Arc<Shared>,
}

struct Shared {
    access: Access,
    uploads_dir: PathBuf,
    stop: AtomicBool,
    connections: AtomicUsize,
    transfers: AtomicUsize,
    wrong_codes: Mutex<(u32, Instant)>,
}

impl WebServer {
    pub fn start(access: Access, uploads_dir: PathBuf, port: u16) -> std::io::Result<Self> {
        // Left by uploads cut short when the tablet was switched off.
        let _ = std::fs::remove_dir_all(&uploads_dir);
        std::fs::create_dir_all(&uploads_dir)?;
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            access,
            uploads_dir,
            stop: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
            transfers: AtomicUsize::new(0),
            wrong_codes: Mutex::new((0, Instant::now())),
        });
        let (ask, asked) = mpsc::channel();
        let serving = shared.clone();
        std::thread::Builder::new().name("files-page".into()).spawn(move || accept(&listener, &serving, &ask))?;
        Ok(Self { asked, shared })
    }

    pub fn asked(&self) -> Option<Asked> {
        self.asked.try_recv().ok()
    }

    /// Whether a file is on its way, during which the tablet shouldn't sleep.
    pub fn is_transferring(&self) -> bool {
        self.shared.transfers.load(Ordering::SeqCst) > 0
    }
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}

/// Counts something for as long as it is alive.
struct Counted<'a>(&'a AtomicUsize);

impl<'a> Counted<'a> {
    fn new(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>, ask: &Sender<Asked>) {
    while !shared.stop.load(Ordering::SeqCst) {
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(ACCEPT_INTERVAL);
            continue;
        };
        if shared.connections.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            continue; // dropped; the browser tries again
        }
        let (shared, ask) = (shared.clone(), ask.clone());
        std::thread::spawn(move || {
            let _counted = Counted::new(&shared.connections);
            // A computer that hangs up halfway is nothing to report.
            let _ = serve(stream, &shared, &ask);
        });
    }
}

/// What a request gets back.
enum Outcome {
    Page,
    Json(Value),
    LoggedIn,
    File { path: PathBuf, name: String },
    Problem(&'static str, String),
}

const BAD_REQUEST: &str = "400 Bad Request";
const LOG_IN_FIRST: &str = "401 Unauthorized";
const NOT_FOUND: &str = "404 Not Found";
const TOO_MANY: &str = "429 Too Many Requests";

fn serve(stream: TcpStream, shared: &Shared, ask: &Sender<Asked>) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(STREAM_TIMEOUT))?;
    stream.set_write_timeout(Some(STREAM_TIMEOUT))?;
    let mut writer = stream.try_clone()?;
    let mut incoming = Incoming::read(stream)?;
    let outcome = answer(&mut incoming, shared, ask);
    let send_json = |writer: &mut TcpStream, mut reply: Reply, value: Value, cookie: Option<String>| {
        reply.extra_headers.extend(cookie.map(|cookie| ("Set-Cookie", cookie)));
        let body = value.to_string();
        reply.send(writer, body.len() as u64, body.as_bytes())
    };
    const JSON: &str = "application/json";
    match outcome {
        Outcome::Page => Reply::new("200 OK", "text/html; charset=utf-8").send(&mut writer, PAGE.len() as u64, PAGE.as_bytes()),
        Outcome::Json(value) => send_json(&mut writer, Reply::new("200 OK", JSON), value, None),
        Outcome::LoggedIn => {
            const YEAR_SECONDS: u32 = 31_536_000;
            let cookie = format!("{COOKIE}={}; HttpOnly; SameSite=Strict; Path=/; Max-Age={YEAR_SECONDS}", shared.access.token);
            send_json(&mut writer, Reply::new("200 OK", JSON), json!({}), Some(cookie))
        }
        Outcome::File { path, name } => {
            let _counted = Counted::new(&shared.transfers);
            let file = std::fs::File::open(path)?;
            let mut reply = Reply::new("200 OK", "application/octet-stream");
            reply.extra_headers.push(("Content-Disposition", format!("attachment; filename*=UTF-8''{}", encode(&name))));
            reply.send(&mut writer, file.metadata()?.len(), file)
        }
        Outcome::Problem(status, problem) => {
            // A browser still sending a file only reads the answer once it is through.
            let _ = std::io::copy(&mut (&mut incoming.body).take(incoming.length), &mut std::io::sink());
            send_json(&mut writer, Reply::new(status, JSON), json!({ "error": problem }), None)
        }
    }
}

fn answer(incoming: &mut Incoming, shared: &Shared, ask: &Sender<Asked>) -> Outcome {
    let (method, path) = (incoming.method.clone(), incoming.path.clone());
    if (method.as_str(), path.as_str()) == ("GET", "/") {
        return Outcome::Page;
    }
    if method != "GET" && incoming.header(PAGE_HEADER).is_none() {
        return Outcome::Problem(BAD_REQUEST, "not from the files page".into());
    }
    if (method.as_str(), path.as_str()) == ("POST", "/api/login") {
        return log_in(incoming, shared);
    }
    if !incoming.cookie(COOKIE).is_some_and(|token| same(token, &shared.access.token)) {
        return Outcome::Problem(LOG_IN_FIRST, "enter the code shown on the tablet".into());
    }
    let result = match (method.as_str(), path.as_str()) {
        ("GET", "/api/library") => ask_app(ask, Request::List),
        ("GET", "/api/file") => return download(incoming, ask),
        ("PUT", "/api/file") => upload(incoming, shared, ask),
        ("POST", "/api/change") => incoming.json().and_then(|change| ask_app(ask, Request::Change(change))),
        _ => return Outcome::Problem(NOT_FOUND, "no such page".into()),
    };
    result.map_or_else(|problem| Outcome::Problem(BAD_REQUEST, problem), Outcome::Json)
}

#[derive(Deserialize)]
struct Login {
    code: String,
}

fn log_in(incoming: &mut Incoming, shared: &Shared) -> Outcome {
    let mut wrong = shared.wrong_codes.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if wrong.0 >= WRONG_CODES_ALLOWED {
        if wrong.1.elapsed() < WRONG_CODES_PAUSE {
            return Outcome::Problem(TOO_MANY, "too many wrong codes; wait a minute".into());
        }
        wrong.0 = 0;
    }
    drop(wrong);
    let login: Login = match incoming.json() {
        Ok(login) => login,
        Err(problem) => return Outcome::Problem(BAD_REQUEST, problem),
    };
    let digits: String = login.code.chars().filter(char::is_ascii_digit).collect();
    let mut wrong = shared.wrong_codes.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if same(&digits, &shared.access.code) {
        wrong.0 = 0;
        return Outcome::LoggedIn;
    }
    *wrong = (wrong.0 + 1, Instant::now());
    Outcome::Problem(LOG_IN_FIRST, "that isn't the code shown on the tablet".into())
}

/// Compares without telling, by how long it takes, how much was right.
fn same(given: &str, expected: &str) -> bool {
    given.len() == expected.len() && given.bytes().zip(expected.bytes()).fold(0, |difference, (a, b)| difference | (a ^ b)) == 0
}

fn ask_app(ask: &Sender<Asked>, request: Request) -> Result<Value, String> {
    let (answer, answered) = mpsc::channel();
    ask.send(Asked { request, answer }).map_err(|_| "Marginalia is closing")?;
    answered.recv_timeout(APP_TIMEOUT).map_err(|_| "the tablet is busy; try again")?
}

fn download(incoming: &Incoming, ask: &Sender<Asked>) -> Outcome {
    let id = incoming.query("id").unwrap_or_default().to_owned();
    match ask_app(ask, Request::Locate(id)) {
        Ok(found) => {
            let text = |key: &str| found[key].as_str().unwrap_or_default().to_owned();
            Outcome::File { path: text("path").into(), name: text("name") }
        }
        Err(problem) => Outcome::Problem(NOT_FOUND, problem),
    }
}

/// Takes a file into the uploads folder, then has the app put it in the library.
fn upload(incoming: &mut Incoming, shared: &Shared, ask: &Sender<Asked>) -> Result<Value, String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let _counted = Counted::new(&shared.transfers);
    let name = incoming.query("name").ok_or("the file has no name")?.to_owned();
    let folder = incoming.query("folder").map(str::to_owned);
    let path = incoming.query("path").unwrap_or_default().split('/').filter(|part| !part.is_empty()).map(str::to_owned).collect();
    if incoming.length.saturating_add(SPACE_KEPT_FREE) > free_space(&shared.uploads_dir).unwrap_or(u64::MAX) {
        return Err("there isn't enough room on the tablet".into());
    }
    let temporary = shared.uploads_dir.join(format!("{}.part", NEXT.fetch_add(1, Ordering::SeqCst)));
    let received = receive(incoming, &temporary).map_err(|error| format!("the upload broke off: {error}"));
    let result = received.and_then(|()| ask_app(ask, Request::Import { file: temporary.clone(), name, folder, path }));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn receive(incoming: &mut Incoming, destination: &Path) -> std::io::Result<()> {
    let mut file = std::fs::File::create(destination)?;
    let mut buffer = vec![0; COPY_BYTES];
    while incoming.length > 0 {
        let wanted = buffer.len().min(usize::try_from(incoming.length).unwrap_or(usize::MAX));
        let count = incoming.body.read(&mut buffer[..wanted])?;
        if count == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        incoming.length -= count as u64;
        file.write_all(&buffer[..count])?;
    }
    file.sync_all()
}

fn free_space(dir: &Path) -> Option<u64> {
    let path = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: statvfs only writes into the struct we hand it.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::statvfs(path.as_ptr(), &mut stats) } == 0;
    // These fields are narrower on the tablet's 32-bit system.
    #[allow(clippy::unnecessary_cast)]
    read.then(|| stats.f_bavail as u64 * stats.f_frsize as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server on a free port whose app answers everything with `{"ok": true}`.
    fn server(name: &str) -> (Arc<Shared>, u16) {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let access = Access { code: "123456".into(), token: "secret".into() };
        let uploads = std::env::temp_dir().join(format!("marginalia-web-{name}-{}", std::process::id()));
        let server = WebServer::start(access, uploads, port).unwrap();
        let shared = server.shared.clone();
        std::thread::spawn(move || {
            while let Ok(asked) = server.asked.recv() {
                let _ = asked.answer.send(Ok(json!({ "ok": true })));
            }
        });
        (shared, port)
    }

    fn send(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    fn log_in_with(port: u16, code: &str) -> String {
        let body = format!(r#"{{"code":"{code}"}}"#);
        send(port, &format!("POST /api/login HTTP/1.1\r\nX-Marginalia: 1\r\nContent-Length: {}\r\n\r\n{body}", body.len()))
    }

    #[test]
    fn nothing_but_the_page_without_the_code() {
        let (_shared, port) = server("code");
        assert!(send(port, "GET / HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 200"));
        for request in ["GET /api/library", "GET /api/file?id=x", "PUT /api/file?name=a.pdf", "POST /api/change"] {
            assert!(send(port, &format!("{request} HTTP/1.1\r\nX-Marginalia: 1\r\n\r\n")).starts_with("HTTP/1.1 401"), "{request}");
        }
        assert!(log_in_with(port, "123 456").contains("Set-Cookie: marginalia=secret; HttpOnly"));
        assert!(send(port, "GET /api/library HTTP/1.1\r\nCookie: marginalia=secret\r\n\r\n").contains("\"ok\":true"));
        let forged = send(port, "POST /api/change HTTP/1.1\r\nCookie: marginalia=secret\r\nContent-Length: 2\r\n\r\n{}");
        assert!(forged.starts_with("HTTP/1.1 400"), "changes must come from the page itself");
    }

    #[test]
    fn guessing_the_code_is_slowed_down() {
        let (_shared, port) = server("guess");
        for _ in 0..WRONG_CODES_ALLOWED {
            assert!(log_in_with(port, "000000").starts_with("HTTP/1.1 401"));
        }
        assert!(log_in_with(port, "123456").starts_with("HTTP/1.1 429"));
    }

    #[test]
    fn a_cut_off_upload_leaves_nothing_behind() {
        let (shared, port) = server("upload");
        let head = "PUT /api/file?name=a.pdf HTTP/1.1\r\nX-Marginalia: 1\r\nCookie: marginalia=secret\r\nContent-Length: 10\r\n\r\n";
        assert!(send(port, &format!("{head}0123456789")).starts_with("HTTP/1.1 200"));
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(format!("{head}012").as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
        // The first is still there: the pretend app left it where it was.
        assert_eq!(std::fs::read_dir(&shared.uploads_dir).unwrap().count(), 1);
    }
}
