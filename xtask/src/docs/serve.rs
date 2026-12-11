// SPDX-License-Identifier: AGPL-3.0-only
//! A small web server for the built site, for this computer only: it listens on 127.0.0.1,
//! answers GET and HEAD with files from under one folder, and nothing else. The site is built
//! for `https://lipian-labs.github.io/erpcraft/`, so the folder is served under `/erpcraft/`,
//! as GitHub Pages serves it, and `/` sends the browser there. It stands in until the ERP app
//! serves its own documentation.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::error::XtaskError;
use crate::output::say;

/// The most of a request that is read: its first line is all that is used.
const REQUEST_LIMIT: usize = 8 * 1024;
/// How long a browser has to send its request, and to take the answer.
const PATIENCE: Duration = Duration::from_secs(10);
const END_OF_HEAD: &[u8] = b"\r\n\r\n";
/// The folder the site is served under: the site's `base` (`docs/site/astro.config.mjs`).
const BASE: &str = "erpcraft";

/// An answer without a file: the status line's code and words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    BadRequest,
    NotFound,
    MethodNotAllowed,
    /// The file was there and could not be read.
    Unreadable,
}

impl Refusal {
    const fn status(self) -> &'static str {
        match self {
            Self::BadRequest => "400 Bad Request",
            Self::NotFound => "404 Not Found",
            Self::MethodNotAllowed => "405 Method Not Allowed",
            Self::Unreadable => "500 Internal Server Error",
        }
    }
}

/// Listens on `port` of this computer only.
pub(crate) fn listen(port: u16) -> Result<TcpListener, XtaskError> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpListener::bind(address)
        .map_err(|source| XtaskError::Listen { address: address.to_string(), source })
}

/// Serves the folder `site` on `port` until the process is stopped.
pub(crate) fn serve(site: &Path, port: u16) -> Result<(), XtaskError> {
    let listener = listen(port)?;
    let address = format!("http://127.0.0.1:{port}/{BASE}/");
    say(&format!("serving {} at {address} (Ctrl-C to stop)", site.display()))?;
    answer_all(&listener, site)
}

/// Answers every connection to `listener` with files from `site`, each on its own thread.
pub(crate) fn answer_all(listener: &TcpListener, site: &Path) -> Result<(), XtaskError> {
    let root = Arc::new(site.canonicalize().map_err(XtaskError::file("open", site))?);
    for stream in listener.incoming().flatten() {
        let root = Arc::clone(&root);
        std::thread::spawn(move || answer_connection(stream, &root));
    }
    Ok(())
}

/// Answers the request on one connection, giving the browser [`PATIENCE`] to send and to take.
fn answer_connection(mut stream: TcpStream, root: &Path) {
    let patient = stream
        .set_read_timeout(Some(PATIENCE))
        .and_then(|()| stream.set_write_timeout(Some(PATIENCE)));
    // Without the timeouts a silent browser would hold this thread for good: hang up instead.
    if patient.is_ok() {
        // A browser that hangs up before it has the answer is not an error worth reporting.
        let _hung_up = answer(&mut stream, root);
    }
}

/// Answers one request read from `stream`, writing the answer back to it.
fn answer(stream: &mut (impl Read + Write), root: &Path) -> std::io::Result<()> {
    let head = read_head(stream);
    let found = request(&head).and_then(|(only_head, target)| {
        resolve(root, target).map(|found| (only_head, found)).ok_or(Refusal::NotFound)
    });
    match found {
        Ok((only_head, Found::File(file))) => send_file(stream, &file, only_head),
        Ok((_, Found::Folder(location))) => send_redirect(stream, &location),
        Err(refusal) => send(stream, refusal.status(), "", &[]),
    }
}

/// The request up to the end of its headers, or as much as arrived within [`REQUEST_LIMIT`].
fn read_head(stream: &mut impl Read) -> String {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while head.len() < REQUEST_LIMIT && !head.windows(END_OF_HEAD.len()).any(|w| w == END_OF_HEAD) {
        match stream.read(&mut chunk) {
            Ok(read) if read > 0 => head.extend(chunk.iter().take(read)),
            _ => break,
        }
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// What the request line asks for: whether only the headers are wanted, and the target.
fn request(head: &str) -> Result<(bool, &str), Refusal> {
    let mut words = head.lines().next().unwrap_or_default().split(' ');
    match (words.next(), words.next(), words.next()) {
        (Some("GET"), Some(target), Some(_)) => Ok((false, target)),
        (Some("HEAD"), Some(target), Some(_)) => Ok((true, target)),
        (Some(_), Some(_), Some(_)) => Err(Refusal::MethodNotAllowed),
        _ => Err(Refusal::BadRequest),
    }
}

/// What a target names under the site.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// A file to send.
    File(PathBuf),
    /// A folder asked for without its closing slash: the target to ask for instead. A page's
    /// relative links only work from the address that ends in the slash.
    Folder(String),
}

/// What `target` names under `root`, served under `/erpcraft/`, or `None` if nothing: a folder
/// gives its `index.html`, `/` the site's address, and nothing outside `root` is ever given.
fn resolve(root: &Path, target: &str) -> Option<Found> {
    let target = target.split('#').next().unwrap_or_default();
    let (path, query) = target.split_once('?').map_or((target, None), |(p, q)| (p, Some(q)));
    let decoded = decode(path)?;
    let mut parts = decoded.split('/').filter(|part| !part.is_empty());
    match parts.next() {
        Some(BASE) => {}
        None => return Some(Found::Folder(with_slash(BASE, query))),
        Some(_) => return None,
    }
    let mut file = root.to_path_buf();
    for part in parts {
        // No way up or out, whatever the operating system reads as a separator or a drive.
        if part == "." || part == ".." || part.contains(['\\', ':']) {
            return None;
        }
        file.push(part);
    }
    let is_folder = file.is_dir();
    if is_folder {
        file.push("index.html");
    }
    // A link inside the site that points outside it resolves to somewhere else: refuse it.
    let file = file.canonicalize().ok()?;
    if !(file.starts_with(root) && file.is_file()) {
        return None;
    }
    if is_folder && !path.ends_with('/') {
        return Some(Found::Folder(with_slash(path, query)));
    }
    Some(Found::File(file))
}

/// The address of the folder at `path` with its closing slash, and `query` kept. Built from
/// the path's own parts, so it always starts with one slash and names this site: `//host`
/// would send a browser to another one.
fn with_slash(path: &str, query: Option<&str>) -> String {
    let mut location = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        location.push('/');
        location.push_str(part);
    }
    location.push('/');
    if let Some(query) = query {
        location.push('?');
        location.push_str(query);
    }
    location
}

/// `text` with every `%XX` replaced by the byte it stands for; `None` if one is malformed or
/// the result is not UTF-8.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let pair = [rest.next()?, rest.next()?];
            let hex = std::str::from_utf8(&pair).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

/// The media type browsers need for the kinds of file the site holds.
fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|extension| extension.to_str()).unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Sends `file`, streamed from disk: its size comes from its metadata, so HEAD reads nothing
/// and GET holds no more than a buffer of it. One that has gone or can't be opened since it
/// was found (the site is rebuilt under the server) is answered as such, not by hanging up.
fn send_file(stream: &mut impl Write, file: &Path, only_head: bool) -> std::io::Result<()> {
    let opened = std::fs::File::open(file).and_then(|body| Ok((body.metadata()?.len(), body)));
    let (length, mut body) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let gone = error.kind() == std::io::ErrorKind::NotFound;
            let refusal = if gone { Refusal::NotFound } else { Refusal::Unreadable };
            return send(stream, refusal.status(), "", &[]);
        }
    };
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {length}\r\n{COMMON_HEADERS}\r\n",
        content_type(file),
    );
    stream.write_all(headers.as_bytes())?;
    if !only_head {
        std::io::copy(&mut body, stream)?;
    }
    stream.flush()
}

/// Sent with every answer: one request for each connection, never cached (the site is rebuilt
/// under the server), and the type given is the type meant.
const COMMON_HEADERS: &str =
    "Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n";

fn send_redirect(stream: &mut impl Write, location: &str) -> std::io::Result<()> {
    send(stream, "301 Moved Permanently", &format!("Location: {location}\r\n"), &[])
}

/// Sends an answer with `status`, `extra` header lines (each ending in a line break) and
/// `body`.
fn send(stream: &mut impl Write, status: &str, extra: &str, body: &[u8]) -> std::io::Result<()> {
    let headers = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}{COMMON_HEADERS}\r\n",
        body.len(),
    );
    stream.write_all(headers.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A site of this test's own under the system's temporary folder, with a secret beside it.
    fn site(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("xtask-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("site").join("report")).unwrap();
        fs::write(folder.join("secret.txt"), "secret").unwrap();
        fs::write(folder.join("site").join("index.html"), "<p>home</p>").unwrap();
        fs::write(folder.join("site").join("report").join("run report.html"), "run").unwrap();
        folder.join("site").canonicalize().unwrap()
    }

    fn file(path: PathBuf) -> Option<Found> {
        Some(Found::File(path))
    }

    fn moved(location: &str) -> Option<Found> {
        Some(Found::Folder(location.to_owned()))
    }

    #[test]
    fn a_target_names_a_file_under_the_site() {
        let root = site("resolve");
        assert_eq!(resolve(&root, "/erpcraft/"), file(root.join("index.html")));
        let index = "/erpcraft/index.html?theme=dark#top";
        assert_eq!(resolve(&root, index), file(root.join("index.html")));
        let report = root.join("report").join("run report.html");
        assert_eq!(resolve(&root, "/erpcraft/report/run%20report.html"), file(report));
        assert_eq!(resolve(&root, "/erpcraft/report/absent.html"), None);
    }

    #[test]
    fn the_site_is_served_under_its_base_only() {
        let root = site("base");
        assert_eq!(resolve(&root, "/"), moved("/erpcraft/"));
        assert_eq!(resolve(&root, "/?theme=dark"), moved("/erpcraft/?theme=dark"));
        assert_eq!(resolve(&root, "/erpcraft"), moved("/erpcraft/"));
        assert_eq!(resolve(&root, "/index.html"), None);
        assert_eq!(resolve(&root, "/report/run%20report.html"), None);
        assert_eq!(resolve(&root, "/erpcraftx/index.html"), None);
    }

    #[test]
    fn a_folder_without_its_slash_is_sent_to_the_one_with_it() {
        let root = site("folder");
        fs::write(root.join("report").join("index.html"), "reports").unwrap();
        assert_eq!(resolve(&root, "/erpcraft/report"), moved("/erpcraft/report/"));
        let query = "/erpcraft/report?theme=dark";
        assert_eq!(resolve(&root, query), moved("/erpcraft/report/?theme=dark"));
        // Never to another host, however many slashes lead.
        assert_eq!(resolve(&root, "//erpcraft//report"), moved("/erpcraft/report/"));
        let index = file(root.join("report").join("index.html"));
        assert_eq!(resolve(&root, "/erpcraft/report/"), index);
    }

    #[test]
    fn nothing_outside_the_site_is_given() {
        let root = site("outside");
        let targets = [
            "/erpcraft/../secret.txt",
            "/erpcraft/%2e%2e/secret.txt",
            "/erpcraft/..%5Csecret.txt",
            "/erpcraft/C:/x",
            "/erpcraft/%zz",
            "/../secret.txt",
        ];
        for target in targets {
            assert_eq!(resolve(&root, target), None, "{target}");
        }
    }

    #[test]
    fn only_get_and_head_are_answered() {
        assert_eq!(request("GET /a HTTP/1.1\r\nHost: x\r\n\r\n"), Ok((false, "/a")));
        assert_eq!(request("HEAD /a HTTP/1.1\r\n\r\n"), Ok((true, "/a")));
        assert_eq!(request("POST /a HTTP/1.1\r\n\r\n"), Err(Refusal::MethodNotAllowed));
        assert_eq!(request("nonsense"), Err(Refusal::BadRequest));
        assert_eq!(request(""), Err(Refusal::BadRequest));
    }

    #[test]
    fn browsers_get_the_types_they_need() {
        assert_eq!(content_type(Path::new("a/graph.wasm")), "application/wasm");
        assert_eq!(content_type(Path::new("index.html")), "text/html; charset=utf-8");
        assert_eq!(content_type(Path::new("print.pdf")), "application/pdf");
        assert_eq!(content_type(Path::new("no-extension")), "application/octet-stream");
    }

    /// A connection held in memory: what the browser sent, and what it was sent back.
    struct Exchange {
        request: std::io::Cursor<Vec<u8>>,
        answer: Vec<u8>,
    }

    impl Read for Exchange {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.request.read(buffer)
        }
    }

    impl Write for Exchange {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.answer.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The whole answer to `request` from a server for `root`.
    fn ask(root: &Path, request: &str) -> String {
        let request = std::io::Cursor::new(request.as_bytes().to_vec());
        let mut exchange = Exchange { request, answer: Vec::new() };
        answer(&mut exchange, root).unwrap();
        String::from_utf8(exchange.answer).unwrap()
    }

    #[test]
    fn the_server_answers_over_http() {
        let root = site("http");
        let page = ask(&root, "GET /erpcraft/index.html HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("Content-Type: text/html; charset=utf-8\r\n"), "{page}");
        assert!(page.ends_with("\r\n\r\n<p>home</p>"), "{page}");
        let head = ask(&root, "HEAD /erpcraft/index.html HTTP/1.1\r\n\r\n");
        assert!(head.contains("Content-Length: 11\r\n") && head.ends_with("\r\n\r\n"), "{head}");
        let missing = ask(&root, "GET /erpcraft/../secret.txt HTTP/1.1\r\n\r\n");
        assert!(missing.starts_with("HTTP/1.1 404 Not Found\r\n"), "{missing}");
        let folder = ask(&root, "GET /erpcraft/report HTTP/1.1\r\n\r\n");
        assert!(folder.starts_with("HTTP/1.1 404 Not Found\r\n"), "no index there: {folder}");
        fs::write(root.join("report").join("index.html"), "reports").unwrap();
        let folder = ask(&root, "GET /erpcraft/report?x=1 HTTP/1.1\r\n\r\n");
        assert!(folder.starts_with("HTTP/1.1 301 Moved Permanently\r\n"), "{folder}");
        assert!(folder.contains("\r\nLocation: /erpcraft/report/?x=1\r\n"), "{folder}");
    }

    #[test]
    fn a_file_that_went_after_it_was_found_is_answered_not_dropped() {
        let root = site("gone");
        let mut answer = Vec::new();
        send_file(&mut answer, &root.join("removed-by-a-rebuild.html"), false).unwrap();
        let answer = String::from_utf8(answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 404 Not Found\r\n"), "{answer}");
    }
}
