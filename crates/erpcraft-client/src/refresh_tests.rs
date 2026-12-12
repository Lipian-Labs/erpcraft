// SPDX-License-Identifier: AGPL-3.0-only
//! The automatic refresh's tests: one bound to credentials a clone's sign-in replaced sends
//! nothing, and one for the credentials the store still holds refreshes once.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use super::*;
use crate::credentials::tests::session;

fn signed_in(suffix: &str) -> Credentials {
    Credentials::Session { tenant: "acme".to_owned(), session: session(suffix) }
}

/// The refresh token the client holds now.
fn held_refresh_token(client: &Client) -> Option<String> {
    let token = |store: &mut Store| store.credentials().session().map(|s| s.refresh_token.clone());
    client.session_state().with(token)
}

#[test]
fn a_refresh_for_credentials_a_new_sign_in_replaced_sends_nothing() {
    // Nothing listens on the discard port; natively no runtime runs here either. A request would
    // need one and could not finish on the first poll, so `Ready(Superseded)` there means none
    // was made.
    let client = Client::new("http://127.0.0.1:9").unwrap();
    client.session_state().with(|store| store.set(signed_in("1")));
    let refused = client.session_state().with(|store| store.stamp());
    // A clone completes a new sign-in before the refresh takes its ticket.
    client.session_state().with(|store| store.set(signed_in("successor")));
    let before = client.session_state().with(|store| store.stamp());
    let refreshing = pin!(client.refresh_for(refused));
    let polled = refreshing.poll(&mut Context::from_waker(Waker::noop()));
    assert!(matches!(polled, Poll::Ready(Ok(AutoRefresh::Superseded))), "{polled:?}");
    // The successor's tokens are untouched and its refresh token is not marked spent.
    assert_eq!(client.session_state().with(|store| store.stamp()), before);
    assert_eq!(held_refresh_token(&client).as_deref(), Some("secret-refresh-successor"));
    let ticket = client.session_state().with(|store| store.refresh_ticket()).unwrap();
    let after_wait = client.session_state().with(|store| store.after_wait(&ticket));
    assert!(matches!(after_wait, AfterWait::Proceed), "{after_wait:?}");
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    use erpcraft_api::{Envelope, Meta};

    use super::*;

    /// Answers the one request `listener` accepts with `body` (a `200`), then closes; returns the
    /// request's body. The listener is dropped then, so a second request finds no server.
    fn serve_once(listener: TcpListener, body: String) -> JoinHandle<String> {
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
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
            }
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
            let answer = format!("{head}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            reader.get_mut().write_all(answer.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        })
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_refresh_for_the_refused_credentials_refreshes_once() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let reply = serde_json::to_string(&Envelope::ok(session("2"), Meta::of("r1"))).unwrap();
        let server = serve_once(listener, reply);
        let client = Client::new(&base).unwrap().with_retry_policy(crate::RetryPolicy::NONE);
        client.session_state().with(|store| store.set(signed_in("1")));
        let refused = client.session_state().with(|store| store.stamp());
        assert_eq!(client.refresh_for(refused).await.unwrap(), AutoRefresh::Refreshed);
        assert!(server.join().unwrap().contains("secret-refresh-1"));
        assert_eq!(held_refresh_token(&client).as_deref(), Some("secret-refresh-2"));
        // Asked again for the same refused credentials (a second feed, say), it sends nothing:
        // there is no server left to answer, and the refreshed pair stays.
        assert_eq!(client.refresh_for(refused).await.unwrap(), AutoRefresh::Superseded);
        assert_eq!(held_refresh_token(&client).as_deref(), Some("secret-refresh-2"));
    }
}
