// SPDX-License-Identifier: AGPL-3.0-only
//! A fake LDAP directory on loopback, on a port the system picks. It speaks enough LDAP for the
//! client: simple binds, searches (equality, presence, and, or, not), StartTLS, over LDAPS or
//! StartTLS with a certificate for `localhost` from a CA of its own. It holds the entries the
//! test puts there, as Active Directory or OpenLDAP would show them, and records what it was
//! asked (never a password) for the test to look at.
//!
//! `erpcraft-server`'s and `erpcraft-admin`'s tests include this folder unchanged, by `#[path]`.
//! The file that includes it must start with `#![cfg(test)]` (so clippy's test allowances cover
//! it) and its crate needs these dev-dependencies, as `erpcraft-directory` has them: `bytes`,
//! `lber`, `rcgen`, `tokio-native-tls`, and `tokio` with `io-util`, `macros`, `net`, `rt`, `sync`
//! and `time`.
// Each test binary uses only part of this module.
#![allow(dead_code)]

mod ber;
mod certs;
mod entries;
mod rsa_key;
mod session;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_native_tls::TlsAcceptor;

// Not every test binary needs a CA nobody trusts.
#[allow(unused_imports)]
pub use certs::untrusted_ca_pem;

/// Which directory the fake plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeKind {
    /// Active Directory: `sAMAccountName`, `objectGUID`, `userAccountControl` and the rest, a
    /// referral with every search, and refused binds that say why (`data 52e`).
    ActiveDirectory,
    /// OpenLDAP with the password policy overlay: `uid`, `entryUUID`, `pwdAccountLockedTime`.
    OpenLdap,
    /// 389 Directory Server: `uid`, `nsUniqueId`, `nsAccountLock`, `accountUnlockTime`, and the
    /// "get effective rights" control, as a real one answered it on 2026-12-15.
    Ds389,
}

/// How an entry's account stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeState {
    Active,
    Disabled,
    Expired,
    Locked,
}

/// A person in the fake directory.
#[derive(Debug, Clone)]
pub struct FakeEntry {
    /// The stable id: a GUID as Microsoft writes it for Active Directory, any text for OpenLDAP.
    /// Empty: the entry has no id attribute.
    pub id: String,
    /// `sAMAccountName` (and `<name>@example.com` as `userPrincipalName`), or `uid`.
    pub user_name: String,
    pub password: String,
    /// `mail`: none, one or several.
    pub mails: Vec<String>,
    pub state: FakeState,
}

impl FakeEntry {
    /// An active entry with one mail, `<user_name>@example.com`.
    pub fn active(id: &str, user_name: &str, password: &str) -> Self {
        Self {
            id: id.to_owned(),
            user_name: user_name.to_owned(),
            password: password.to_owned(),
            mails: vec![format!("{user_name}@example.com")],
            state: FakeState::Active,
        }
    }
}

/// What the fake does with a new connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Answers.
    Normal,
    /// Takes the connection and never sends a byte.
    Silent,
    /// Answers every bind with `busy`.
    Busy,
    /// Answers every bind with success and a diagnostic text that is not UTF-8, which ldap3
    /// cannot read.
    Garbled,
}

/// What every connection shares.
struct Shared {
    kind: FakeKind,
    /// Speaks TLS (LDAPS, and StartTLS on a plain connection).
    has_tls: bool,
    /// Has no TLS but answers StartTLS with success all the same.
    lies_about_tls: bool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    entries: Vec<FakeEntry>,
    /// Connections taken so far.
    connections: usize,
    mode: Option<Mode>,
    binds: Vec<String>,
    requests: Vec<String>,
    searches: Vec<String>,
    tasks: Vec<JoinHandle<()>>,
    /// The most entries a search sends, whatever the client asks for; 0 for no limit.
    size_limit: usize,
    /// Attributes the service account may not read: never sent.
    hidden: Vec<String>,
    /// Whether the service account's own password is refused.
    refuses_service: bool,
    /// What replaces the entry with this id once somebody's name has been looked up.
    successor: Option<(String, FakeEntry)>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no test panicked holding it")
    }

    fn mode(&self) -> Mode {
        self.lock().mode.unwrap_or(Mode::Normal)
    }

    fn entries(&self) -> Vec<FakeEntry> {
        self.lock().entries.clone()
    }

    fn record(&self, request: &str) {
        self.lock().requests.push(request.to_owned());
    }

    fn bound_as(&self, dn: &str) {
        self.lock().binds.push(dn.to_owned());
    }

    fn hidden(&self) -> Vec<String> {
        self.lock().hidden.clone()
    }

    fn refuses_service(&self) -> bool {
        self.lock().refuses_service
    }

    fn size_limit(&self) -> usize {
        self.lock().size_limit
    }

    /// A person is about to bind: the successor, if one waits, takes over first.
    fn before_person_binds(&self) {
        let mut state = self.lock();
        if let Some((id, entry)) = state.successor.take() {
            state.entries.retain(|other| other.id != id);
            state.entries.push(entry);
        }
    }

    fn searched(&self, filter: String) {
        self.lock().searches.push(filter);
    }
}

/// The fake directory. It stops when dropped.
pub struct FakeDirectory {
    address: SocketAddr,
    shared: Arc<Shared>,
    ca_pem: Vec<u8>,
}

impl FakeDirectory {
    /// The base every entry is below.
    pub const BASE_DN: &'static str = entries::BASE_DN;
    /// The service account.
    pub const BIND_DN: &'static str = "cn=erpcraft-reader,ou=service,dc=example,dc=com";
    /// The service account's password.
    pub const BIND_PASSWORD: &'static str = "reader-password-for-tests";

    /// A directory of `kind` speaking LDAPS, and StartTLS on a plain connection, on the same port.
    pub async fn start(kind: FakeKind) -> Self {
        let certificates = certs::make();
        let acceptor = TlsAcceptor::from(certificates.acceptor);
        Self::listen(kind, (true, false), Some(acceptor), certificates.ca_pem).await
    }

    /// A directory without TLS: it refuses StartTLS, and answers binds and searches on a plain
    /// connection, so a test can show that none reach it.
    pub async fn start_plain() -> Self {
        Self::listen(FakeKind::OpenLdap, (false, false), None, certs::untrusted_ca_pem()).await
    }

    /// A directory without TLS that answers StartTLS with success all the same and goes on in
    /// plain, so a test can show the client does not.
    pub async fn start_plain_lying() -> Self {
        Self::listen(FakeKind::OpenLdap, (false, true), None, certs::untrusted_ca_pem()).await
    }

    async fn listen(
        kind: FakeKind,
        (has_tls, lies_about_tls): (bool, bool),
        acceptor: Option<TlsAcceptor>,
        ca_pem: Vec<u8>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind a free port");
        let address = listener.local_addr().expect("the bound address");
        let state = Mutex::new(State::default());
        let shared = Arc::new(Shared { kind, has_tls, lies_about_tls, state });
        // `localhost` is tried as `::1` first where there is IPv6, and Windows takes two seconds
        // to say that nobody listens there.
        let over_ipv6 = TcpListener::bind(("::1", address.port())).await.ok();
        for listener in [Some(listener), over_ipv6].into_iter().flatten() {
            let (accepting, acceptor) = (Arc::clone(&shared), acceptor.clone());
            let task = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let session = session::serve(stream, Arc::clone(&accepting), acceptor.clone());
                    let task = tokio::spawn(session);
                    let mut state = accepting.lock();
                    state.connections = state.connections.saturating_add(1);
                    state.tasks.push(task);
                }
            });
            shared.lock().tasks.push(task);
        }
        Self { address, shared, ca_pem }
    }

    /// `localhost:<port>`, as a server is configured. The certificate is for `localhost`.
    pub fn server(&self) -> String {
        format!("localhost:{}", self.address.port())
    }

    /// `127.0.0.1:<port>`: the same server by a name its certificate is not for.
    pub fn server_by_address(&self) -> String {
        format!("127.0.0.1:{}", self.address.port())
    }

    /// The CA certificate (PEM) that signed this fake's certificate; without TLS, one that
    /// signed nothing.
    pub fn ca_pem(&self) -> Vec<u8> {
        self.ca_pem.clone()
    }

    /// Puts `entry` in, in place of the one with the same id.
    pub fn put(&self, entry: FakeEntry) {
        let mut state = self.shared.lock();
        state.entries.retain(|other| other.id != entry.id || entry.id.is_empty());
        state.entries.push(entry);
    }

    /// Takes the entry with `id` out.
    pub fn remove(&self, id: &str) {
        self.shared.lock().entries.retain(|entry| entry.id != id);
    }

    /// Right before the next bind as a person, takes the entry with `id` out and puts `entry` in:
    /// an administrator giving the DN to somebody else between the client's search and its bind.
    pub fn replace_before_next_bind(&self, id: &str, entry: FakeEntry) {
        self.shared.lock().successor = Some((id.to_owned(), entry));
    }

    /// From now on, ends every search after `limit` entries, as a server's own size limit does.
    pub fn set_size_limit(&self, limit: usize) {
        self.shared.lock().size_limit = limit;
    }

    /// Stops listening and drops every connection: the port then refuses connections.
    pub fn stop(&self) {
        for task in self.shared.lock().tasks.drain(..) {
            task.abort();
        }
    }

    /// From now on, refuses the service account's password.
    pub fn refuse_service(&self) {
        self.shared.lock().refuses_service = true;
    }

    /// From now on, the service account may not read the attribute `name`.
    pub fn hide(&self, name: &str) {
        self.shared.lock().hidden.push(name.to_owned());
    }

    /// From now on, takes connections and never answers (`true`), or answers again.
    pub fn set_silent(&self, is_silent: bool) {
        self.shared.lock().mode = is_silent.then_some(Mode::Silent);
    }

    /// From now on, answers every bind with `busy` (`true`), or answers again.
    pub fn set_busy(&self, is_busy: bool) {
        self.shared.lock().mode = is_busy.then_some(Mode::Busy);
    }

    /// From now on, answers every bind with success in a result ldap3 cannot read (`true`), or
    /// answers again.
    pub fn set_garbled(&self, is_garbled: bool) {
        self.shared.lock().mode = is_garbled.then_some(Mode::Garbled);
    }

    /// How many connections were taken so far, whatever became of them.
    pub fn connections(&self) -> usize {
        self.shared.lock().connections
    }

    /// The DNs bound as, in order; never a password.
    pub fn binds(&self) -> Vec<String> {
        self.shared.lock().binds.clone()
    }

    /// Every request, in order, as `<plain|tls>:<operation>`: `bind`, `search`, `starttls`,
    /// `unbind`, `abandon`, `not ldap` (bytes that are not LDAP, such as a TLS handshake sent to
    /// a fake without TLS).
    pub fn requests(&self) -> Vec<String> {
        self.shared.lock().requests.clone()
    }

    /// Every search filter, written back as text with each value escaped: a `*` in it is a
    /// wildcard the client sent, never a character of a value.
    pub fn searches(&self) -> Vec<String> {
        self.shared.lock().searches.clone()
    }
}

impl Drop for FakeDirectory {
    fn drop(&mut self) {
        self.stop();
    }
}
