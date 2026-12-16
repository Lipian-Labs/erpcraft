// SPDX-License-Identifier: AGPL-3.0-only
//! One connection to the fake directory: its requests read, answered and recorded.

use std::sync::Arc;

use lber::common::TagClass;
use lber::structure::{PL, StructureTag};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_native_tls::TlsAcceptor;

use super::ber::{self, Message, Read};
use super::entries::{self, BASE_DN};
use super::{FakeDirectory, Mode, Shared};

/// StartTLS's request name (RFC 4511, 4.14.1).
const START_TLS: &[u8] = b"1.3.6.1.4.1.1466.20037";

/// 389 DS's "get effective rights" control.
const GET_EFFECTIVE_RIGHTS: &[u8] = b"1.3.6.1.4.1.42.2.27.9.5.2";

/// The first byte of a TLS handshake record.
const TLS_HANDSHAKE: u8 = 0x16;

/// The most a request may be: the client's are a few hundred bytes.
const MAX_BUFFER: usize = 65_536;

/// The referral the Active Directory fake sends with every search, as a domain controller does
/// for its application partitions. The client must pass over it and never follow it.
const REFERRAL: &str = "ldap://elsewhere.example.com/DC=DomainDnsZones,DC=example,DC=com";

/// How a session ended.
enum End {
    Closed,
    StartTls,
}

/// What one connection knows.
#[derive(Default)]
struct Connection {
    /// The DN this connection is bound as, if any.
    bound: Option<String>,
    /// Whether the connection is encrypted, for the record of requests.
    is_tls: bool,
}

/// Serves one connection: TLS from the first byte, or plain until StartTLS.
pub async fn serve(stream: TcpStream, shared: Arc<Shared>, tls: Option<TlsAcceptor>) {
    if shared.mode() == Mode::Silent {
        // Takes the connection and never answers: not the handshake, not a request.
        let _held = stream;
        std::future::pending::<()>().await;
    } else {
        answer_connection(stream, &shared, tls).await;
    }
}

async fn answer_connection(stream: TcpStream, shared: &Shared, tls: Option<TlsAcceptor>) {
    let mut first = [0_u8; 1];
    if !matches!(stream.peek(&mut first).await, Ok(1)) {
        return;
    }
    if first[0] == TLS_HANDSHAKE {
        let Some(acceptor) = tls else {
            shared.record("plain:not ldap");
            return;
        };
        if let Ok(mut encrypted) = acceptor.accept(stream).await {
            let mut connection = Connection { bound: None, is_tls: true };
            session(&mut encrypted, shared, &mut connection).await;
        }
        return;
    }
    let mut plain = stream;
    let mut connection = Connection::default();
    if let End::StartTls = session(&mut plain, shared, &mut connection).await {
        let Some(acceptor) = tls else { return };
        if let Ok(mut encrypted) = acceptor.accept(plain).await {
            connection.is_tls = true;
            session(&mut encrypted, shared, &mut connection).await;
        }
    }
}

/// Requests read and answered until the connection ends or StartTLS is accepted.
async fn session<S>(stream: &mut S, shared: &Shared, connection: &mut Connection) -> End
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buffer = Vec::new();
    loop {
        match ber::read(&buffer) {
            Read::Message(message, used) => {
                buffer.drain(..used);
                match answer(stream, shared, connection, message).await {
                    Some(End::StartTls) => return End::StartTls,
                    Some(End::Closed) => return End::Closed,
                    None => {}
                }
            }
            Read::Incomplete if buffer.len() < MAX_BUFFER => {
                let mut chunk = [0_u8; 4_096];
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return End::Closed,
                    Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                }
            }
            Read::Incomplete | Read::NotLdap => {
                shared.record(&format!("{}:not ldap", phase(connection)));
                return End::Closed;
            }
        }
    }
}

fn phase(connection: &Connection) -> &'static str {
    if connection.is_tls { "tls" } else { "plain" }
}

/// Answers one request; `Some` when the session ends with it.
async fn answer<S>(
    stream: &mut S,
    shared: &Shared,
    connection: &mut Connection,
    message: Message,
) -> Option<End>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let phase = phase(connection);
    let Message { id, op, controls } = message;
    let replies = match op.id {
        0 => {
            shared.record(&format!("{phase}:bind"));
            vec![bind(shared, connection, op)]
        }
        2 => {
            shared.record(&format!("{phase}:unbind"));
            return Some(End::Closed);
        }
        3 => {
            shared.record(&format!("{phase}:search"));
            let own_rights = format!("dn:{}", FakeDirectory::BIND_DN).into_bytes();
            let asks_rights = controls.contains(&(GET_EFFECTIVE_RIGHTS.to_vec(), own_rights));
            search(shared, connection, (op, asks_rights))
        }
        16 => {
            shared.record(&format!("{phase}:abandon"));
            return None;
        }
        23 => return start_tls(stream, shared, connection, (id, op)).await,
        other => {
            shared.record(&format!("{phase}:operation {other}"));
            vec![ber::result(other.saturating_add(1), 2, "not supported")]
        }
    };
    for reply in replies {
        if send(stream, id, reply).await.is_err() {
            return Some(End::Closed);
        }
    }
    None
}

async fn send<S>(stream: &mut S, id: i64, op: StructureTag) -> std::io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    stream.write_all(&ber::encode(id, op)).await?;
    stream.flush().await
}

/// An extended request: StartTLS on a plain connection of a fake with TLS, refused otherwise.
async fn start_tls<S>(
    stream: &mut S,
    shared: &Shared,
    connection: &Connection,
    (id, op): (i64, StructureTag),
) -> Option<End>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let name =
        op.expect_constructed().and_then(|parts| parts.into_iter().next()).and_then(ber::bytes);
    let phase = phase(connection);
    if name.as_deref() != Some(START_TLS) {
        shared.record(&format!("{phase}:extended"));
        let _sent = send(stream, id, ber::result(24, 2, "unknown extended operation")).await;
        return None;
    }
    shared.record(&format!("{phase}:starttls"));
    let accepts = !connection.is_tls && (shared.has_tls || shared.lies_about_tls);
    let (code, text) = if accepts { (0, "") } else { (2, "TLS is not available") };
    if send(stream, id, ber::result(24, code, text)).await.is_err() {
        return Some(End::Closed);
    }
    // A fake without TLS that said yes goes on in plain, to show the client does not.
    (accepts && shared.has_tls).then_some(End::StartTls)
}

/// A simple bind: the service account, an entry, or nobody.
fn bind(shared: &Shared, connection: &mut Connection, op: StructureTag) -> StructureTag {
    let mut parts = op.expect_constructed().unwrap_or_default().into_iter();
    let (_version, name, password) = (parts.next(), parts.next(), parts.next());
    let dn = name
        .and_then(ber::bytes)
        .map(|dn| String::from_utf8_lossy(&dn).into_owned())
        .unwrap_or_default();
    let password = match password {
        Some(StructureTag { class: TagClass::Context, id: 0, payload: PL::P(password) }) => {
            password
        }
        _ => return ber::result(1, 7, "only simple binds"),
    };
    shared.bound_as(&dn);
    connection.bound = None;
    match shared.mode() {
        Mode::Busy => return ber::result(1, 51, "busy"),
        Mode::Garbled => return ber::result_bytes(1, 0, b"\xff\xfe"),
        Mode::Normal | Mode::Silent => {}
    }
    let (code, text) = if dn.eq_ignore_ascii_case(FakeDirectory::BIND_DN) {
        if password == FakeDirectory::BIND_PASSWORD.as_bytes() && !shared.refuses_service() {
            (0, String::new())
        } else {
            (49, String::new())
        }
    } else {
        let kind = shared.kind;
        shared.before_person_binds();
        let entries = shared.entries();
        match entries.iter().find(|entry| entries::dn(kind, entry).eq_ignore_ascii_case(&dn)) {
            Some(entry) => entries::bind(kind, entry, &password),
            None => entries::bind_nobody(kind),
        }
    };
    if code == 0 {
        connection.bound = Some(dn);
    }
    ber::result(1, code, &text)
}

/// A search, answered for the service account only.
fn search(
    shared: &Shared,
    connection: &Connection,
    (op, asks_rights): (StructureTag, bool),
) -> Vec<StructureTag> {
    let parts = op.expect_constructed().unwrap_or_default();
    let [base, scope, _deref, size_limit, _time_limit, _types_only, filter, wanted] =
        parts.as_slice()
    else {
        return vec![ber::result(5, 2, "malformed search")];
    };
    shared.searched(ber::render(filter));
    let is_service = connection
        .bound
        .as_deref()
        .is_some_and(|dn| dn.eq_ignore_ascii_case(FakeDirectory::BIND_DN));
    if !is_service {
        return vec![ber::result(5, 50, "")];
    }
    let base = ber::bytes(base.clone()).unwrap_or_default();
    if !base.eq_ignore_ascii_case(BASE_DN.as_bytes()) {
        return vec![ber::result(5, 32, "")];
    }
    let scope = ber::integer(scope.clone()).unwrap_or(-1);
    let wanted: Vec<Vec<u8>> = match &wanted.payload {
        PL::C(names) => names.iter().filter_map(|name| ber::bytes(name.clone())).collect(),
        PL::P(_) => Vec::new(),
    };
    if scope == 0 {
        let base_entry = vec![("objectClass".to_owned(), vec![b"domain".to_vec()])];
        let found = ber::matches(filter, &base_entry);
        let mut replies: Vec<StructureTag> =
            found.then(|| ber::entry(BASE_DN, &[])).into_iter().collect();
        replies.push(ber::result(5, 0, ""));
        return replies;
    }
    let limit =
        ber::integer(size_limit.clone()).and_then(|limit| usize::try_from(limit).ok()).unwrap_or(0);
    let limit = match shared.size_limit() {
        0 => limit,
        own => own.min(limit),
    };
    let kind = shared.kind;
    let mut replies = Vec::new();
    let mut sent = 0_usize;
    for entry in shared.entries() {
        let attributes = entries::attributes(kind, &entry);
        if !ber::matches(filter, &attributes) {
            continue;
        }
        if limit > 0 && sent == limit {
            replies.push(ber::result(5, 4, ""));
            return replies;
        }
        let mut sent_attributes = chosen(attributes, &wanted);
        let hidden = shared.hidden();
        sent_attributes.retain(|(name, _)| !hidden.contains(name));
        if asks_rights && kind == super::FakeKind::Ds389 {
            sent_attributes.push(rights(&wanted, &hidden));
        }
        replies.push(ber::entry(&entries::dn(kind, &entry), &sent_attributes));
        sent = sent.saturating_add(1);
    }
    if kind == super::FakeKind::ActiveDirectory {
        replies.push(ber::reference(REFERRAL));
    }
    replies.push(ber::result(5, 0, ""));
    replies
}

/// What the service account may do with each attribute asked for, as 389 DS writes it.
fn rights(wanted: &[Vec<u8>], hidden: &[String]) -> (String, Vec<Vec<u8>>) {
    let each = wanted.iter().map(|name| {
        let name = String::from_utf8_lossy(name);
        let rights = if hidden.iter().any(|other| *other == name) { "none" } else { "rsc" };
        format!("{name}:{rights}")
    });
    let value = each.collect::<Vec<_>>().join(", ");
    ("attributeLevelRights".to_owned(), vec![value.into_bytes()])
}

/// The attributes asked for: all of them for none or `*`, none for `1.1`.
fn chosen(attributes: entries::Attributes, wanted: &[Vec<u8>]) -> entries::Attributes {
    if wanted.is_empty() || wanted.iter().any(|name| name == b"*") {
        return attributes;
    }
    attributes
        .into_iter()
        .filter(|(name, _)| {
            wanted.iter().any(|wanted| wanted.eq_ignore_ascii_case(name.as_bytes()))
        })
        .collect()
}
