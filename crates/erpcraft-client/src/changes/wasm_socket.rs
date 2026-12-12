// SPDX-License-Identifier: AGPL-3.0-only
//! The feed's WebSocket in a browser: the page's `WebSocket` through `web-sys`, its events
//! bridged to a stream by an unbounded channel. The browser's callbacks fill the channel and
//! wake the driver; nothing else runs. The callbacks live as long as the [`Socket`]: dropping
//! it first detaches them from the `WebSocket` (so the browser never calls a freed closure),
//! then closes it, then frees them.
//!
//! What the browser does not let a page do: set headers (the credentials go in the first
//! message, as everywhere), see why a connection failed or the status an upgrade was refused
//! with (every failure looks alike and is retried), or refuse a large frame before it is
//! buffered (it is refused once received). TLS and redirects are the browser's.

use std::pin::pin;
use std::task::{Context, Poll};

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{BinaryType, CloseEvent, Event, MessageEvent, WebSocket};

use super::frame::{FrameError, connection};
use super::limits::ConnectSettings;
use crate::error::ClientError;
use crate::transport::sleep;

/// What a browser callback reports.
#[derive(Debug)]
enum Signal {
    Open,
    Text(String),
    Binary,
    Failed,
    Closed,
}

/// The callbacks attached to one `WebSocket`, kept alive (and never read) while it is.
struct Handlers {
    _on_open: Closure<dyn FnMut(Event)>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_error: Closure<dyn FnMut(Event)>,
    _on_close: Closure<dyn FnMut(CloseEvent)>,
}

/// One open connection.
pub(crate) struct Socket {
    socket: WebSocket,
    signals: UnboundedReceiver<Signal>,
    _handlers: Handlers,
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Socket").finish_non_exhaustive()
    }
}

/// Opens the WebSocket at `url` and waits until the browser says it is open.
///
/// # Errors
/// [`ClientError::FeedConnection`] when the browser refuses the URL, cannot connect, or does
/// not connect within the timeout.
pub(crate) async fn connect(url: &str, settings: ConnectSettings) -> Result<Socket, ClientError> {
    let refused = |reason| connection(FrameError::Browser(reason));
    let socket = WebSocket::new(url).map_err(|_| refused("the browser refused the URL"))?;
    socket.set_binary_type(BinaryType::Arraybuffer);
    let (sender, signals) = unbounded();
    let handlers = attach(&socket, &sender);
    let mut opened = Socket { socket, signals, _handlers: handlers };
    let outcome = {
        let first = pin!(opened.signals.next());
        let timer = pin!(sleep(settings.timeout));
        match select(first, timer).await {
            Either::Left((Some(Signal::Open), _)) => Ok(()),
            Either::Left(_) => Err("the browser could not open the WebSocket"),
            Either::Right(_) => Err("the WebSocket did not open in time"),
        }
    };
    outcome.map(|()| opened).map_err(refused)
}

/// Makes the callbacks, each sending into `sender`, and attaches them to `socket`.
fn attach(socket: &WebSocket, sender: &UnboundedSender<Signal>) -> Handlers {
    let open = sender.clone();
    let on_open = Closure::<dyn FnMut(Event)>::new(move |_: Event| signal(&open, Signal::Open));
    let message = sender.clone();
    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
        let received = event.data().as_string().map_or(Signal::Binary, Signal::Text);
        signal(&message, received);
    });
    let error = sender.clone();
    let on_error =
        Closure::<dyn FnMut(Event)>::new(move |_: Event| signal(&error, Signal::Failed));
    let close = sender.clone();
    let on_close =
        Closure::<dyn FnMut(CloseEvent)>::new(move |_: CloseEvent| signal(&close, Signal::Closed));
    socket.set_onopen(Some(on_open.as_ref().unchecked_ref::<js_sys::Function>()));
    socket.set_onmessage(Some(on_message.as_ref().unchecked_ref::<js_sys::Function>()));
    socket.set_onerror(Some(on_error.as_ref().unchecked_ref::<js_sys::Function>()));
    socket.set_onclose(Some(on_close.as_ref().unchecked_ref::<js_sys::Function>()));
    Handlers {
        _on_open: on_open,
        _on_message: on_message,
        _on_error: on_error,
        _on_close: on_close,
    }
}

/// Sends `received` to the driver.
fn signal(sender: &UnboundedSender<Signal>, received: Signal) {
    // The receiver is gone only once the socket was dropped, after which no signal matters.
    let _ = sender.unbounded_send(received);
}

impl Socket {
    /// Sends one text frame.
    ///
    /// # Errors
    /// [`ClientError::FeedConnection`] when the browser refuses it (the socket is not open).
    pub(crate) async fn send(&mut self, text: String) -> Result<(), ClientError> {
        self.socket
            .send_with_str(&text)
            .map_err(|_| connection(FrameError::Browser("the browser could not send a frame")))
    }

    /// The next text frame; `None` once the connection closed.
    pub(crate) fn poll_next(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<String, ClientError>>> {
        loop {
            let signal = match self.signals.poll_next_unpin(context) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None | Some(Signal::Closed)) => return Poll::Ready(None),
                Poll::Ready(Some(signal)) => signal,
            };
            let failed = || connection(FrameError::Browser("the WebSocket failed"));
            match signal {
                Signal::Text(text) => return Poll::Ready(Some(Ok(text))),
                Signal::Binary => return Poll::Ready(Some(Err(connection(FrameError::Binary)))),
                Signal::Failed => return Poll::Ready(Some(Err(failed()))),
                Signal::Open | Signal::Closed => {}
            }
        }
    }

    /// Closes the connection (the rest happens when the socket is dropped).
    pub(crate) async fn close(&mut self) {
        // The browser refuses only a close with a bad code or reason, and this passes none.
        let _ = self.socket.close();
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // Detach first, so the browser holds no callback once the handlers are freed with the
        // fields after this.
        self.socket.set_onopen(None);
        self.socket.set_onmessage(None);
        self.socket.set_onerror(None);
        self.socket.set_onclose(None);
        // As in `close`: nothing to do about a refusal, and none is expected.
        let _ = self.socket.close();
    }
}
