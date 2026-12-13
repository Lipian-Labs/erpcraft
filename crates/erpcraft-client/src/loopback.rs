// SPDX-License-Identifier: AGPL-3.0-only
//! A server on this machine for the tests: it answers the requests it accepts, one per
//! connection, with canned answers in order, and gives back what each request sent.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};

use crate::client::Client;

/// One canned answer: its status line (`200 OK`), any headers beyond the transport's (each
/// ending in `\r\n`) and its body; or no answer at all.
pub(crate) enum Canned {
    /// Answer so.
    Answer { status: &'static str, headers: String, body: String },
    /// Read the request, then close the connection without answering: the answer is lost.
    Lost,
}

impl Canned {
    /// A `200 OK` with `body` and the extra `headers`.
    pub(crate) fn ok(headers: &str, body: String) -> Self {
        Self::Answer { status: "200 OK", headers: headers.to_owned(), body }
    }
}

/// What one request sent: its head (request line and headers) lower-cased, and its body.
#[derive(Debug)]
pub(crate) struct Sent {
    pub(crate) head: String,
    pub(crate) body: String,
}

/// A listener on a free port of this machine and a client of it, with no retries.
pub(crate) fn listener_and_client() -> (TcpListener, Client) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let client = Client::new(&base).unwrap().with_retry_policy(crate::RetryPolicy::NONE);
    (listener, client)
}

/// The base URL of a port of this machine nothing listens on: a free one is bound, its address
/// taken and the listener dropped, so a connection to it is refused (no request is sent),
/// without counting on a fixed port being closed.
pub(crate) fn closed_base() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{address}")
}

/// Accepts one connection per answer in `answers` and answers it so, then closes the listener
/// (a further request finds no server). Gives back what the requests sent.
pub(crate) fn serve(listener: TcpListener, answers: Vec<Canned>) -> JoinHandle<Vec<Sent>> {
    thread::spawn(move || {
        let mut sent = Vec::new();
        for canned in answers {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            sent.push(read_request(&mut reader));
            if let Canned::Answer { status, headers, body } = canned {
                let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\n");
                let length = body.len();
                let answer = format!(
                    "{head}connection: close\r\n{headers}content-length: {length}\r\n\r\n{body}"
                );
                reader.get_mut().write_all(answer.as_bytes()).unwrap();
            }
        }
        sent
    })
}

/// One request's head and body.
fn read_request(reader: &mut BufReader<std::net::TcpStream>) -> Sent {
    let mut head = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
        head.push_str(&line.to_ascii_lowercase());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Sent { head, body: String::from_utf8(body).unwrap() }
}

/// The envelope of a successful answer carrying `data`.
pub(crate) fn envelope(data: &serde_json::Value) -> String {
    let meta = serde_json::json!({"request_id": "r1", "cursor": null, "has_more": null});
    serde_json::json!({"data": data, "error": null, "meta": meta}).to_string()
}
