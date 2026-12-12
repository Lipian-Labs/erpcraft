// SPDX-License-Identifier: AGPL-3.0-only
//! The feed's WebSocket on native targets: tokio-tungstenite over the platform's TLS
//! (`native-tls`, the workspace's one TLS stack). The handshake follows no redirect (a `3xx`
//! fails it), so the credentials sent after it never reach a host they were not meant for.
//! Frames over the limit are refused by tungstenite before they are buffered whole; a binary
//! frame is refused here. Pings are answered by tungstenite as the socket is read.

use std::task::{Context, Poll, ready};
use std::time::Duration;

use erpcraft_api::REQUEST_ID_HEADER;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_tls_with_config};

use super::frame::{FrameError, connection};
use super::limits::ConnectSettings;
use crate::error::ClientError;

/// The longest a closing socket waits for the server to take its close frame.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// One open connection.
#[derive(Debug)]
pub(crate) struct Socket {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

/// Opens the WebSocket at `url` (`wss://…` or, for a client allowed plain http, `ws://…`).
///
/// # Errors
/// [`ClientError::Http`] when the server answered the upgrade with another status;
/// [`ClientError::FeedConnection`] for anything else that failed or a timeout.
pub(crate) async fn connect(url: &str, settings: ConnectSettings) -> Result<Socket, ClientError> {
    let limit = Some(settings.frame_limit);
    let config = WebSocketConfig::default().max_message_size(limit).max_frame_size(limit);
    let opening = connect_async_tls_with_config(url, Some(config), true, None);
    match tokio::time::timeout(settings.timeout, opening).await {
        Ok(Ok((stream, _response))) => Ok(Socket { stream }),
        Ok(Err(error)) => Err(socket_error(error)),
        Err(elapsed) => Err(ClientError::FeedConnection { source: Box::new(elapsed) }),
    }
}

impl Socket {
    /// Sends one text frame.
    ///
    /// # Errors
    /// [`ClientError::FeedConnection`] when the connection failed.
    pub(crate) async fn send(&mut self, text: String) -> Result<(), ClientError> {
        self.stream.send(Message::text(text)).await.map_err(socket_error)
    }

    /// The next text frame; `None` once the server closed the connection.
    pub(crate) fn poll_next(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<String, ClientError>>> {
        loop {
            let message = match ready!(self.stream.poll_next_unpin(context)) {
                None => return Poll::Ready(None),
                Some(Err(error)) => return Poll::Ready(Some(Err(socket_error(error)))),
                Some(Ok(message)) => message,
            };
            match message {
                Message::Text(text) => return Poll::Ready(Some(Ok(text.as_str().to_owned()))),
                Message::Binary(_) => {
                    return Poll::Ready(Some(Err(connection(FrameError::Binary))));
                }
                Message::Close(_) => return Poll::Ready(None),
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }

    /// Closes the connection, as far as the server still listens, waiting at most
    /// [`CLOSE_GRACE`].
    pub(crate) async fn close(&mut self) {
        // Closing is a courtesy to the server: the feed is going away whatever comes of it, and
        // dropping the socket closes the TCP connection anyway.
        let _ = tokio::time::timeout(CLOSE_GRACE, self.stream.close(None)).await;
    }
}

/// `error` as the client's: an upgrade answered with another status keeps that status.
fn socket_error(error: WsError) -> ClientError {
    match error {
        WsError::Http(response) => {
            let request_id = response
                .headers()
                .get(REQUEST_ID_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let status = response.status().as_u16();
            ClientError::Http { status, request_id, idempotency_key: None }
        }
        other => ClientError::FeedConnection { source: Box::new(other) },
    }
}
