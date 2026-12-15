// SPDX-License-Identifier: AGPL-3.0-only
//! [`AgentServer`]: the MCP server. It lists the tools, and answers a call by making the one API
//! request the call stands for on the inner router, as the user whose agent key came with it.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use axum::http::request::Parts;
use axum::response::Response;
use erpcraft_auth::{AgentKey, Principal};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::Value;
use tower::ServiceExt;

use super::answer::tool_result;
use super::call::{ToolCall, get};
use super::gate::{WriteCount, count_write};
use super::retry::keep_apart;
use super::target::{description_path, stored_record_path};
use super::tools::ToolKind;
use crate::app::AppState;
use crate::edge::{RequestId, as_envelope};
use crate::idempotency::REPLAYED_HEADER;
use crate::respond::{AgentRefusal, ServerError, error_response};

/// The server's name, as an agent's host shows it.
const SERVER_NAME: &str = "erpcraft";

/// The server's title, for people.
const SERVER_TITLE: &str = "ERPCraft";

/// What an agent is told when it connects.
const INSTRUCTIONS: &str = "ERPCraft's records: companies, users, currencies and the rest. You act \
     as the user your key belongs to, with that user's rights. Start with list_record_types, then \
     describe_record_type for the fields. To change a record, read it first and send the version \
     it came with; if the change is refused with PRECONDITION_FAILED, someone changed the record \
     since, so read it again. Give each change its own idempotency_key and send the same key when \
     you retry it. A refusal says why in its message, and names the fields at fault in details.";

/// The MCP server: the app's state, for the route table, and the inner router the tools call.
/// Cheap to clone; the library takes one per request.
#[derive(Clone)]
pub(super) struct AgentServer {
    state: AppState,
    router: Router,
}

/// The agent a tool call came from, as the outer gate authenticated it.
struct Caller {
    principal: Principal,
    key: AgentKey,
    writes: WriteCount,
    request_id: RequestId,
}

impl Caller {
    /// The caller of `context`, from the HTTP request it came with.
    fn of(context: &RequestContext<RoleServer>) -> Option<Self> {
        let parts = context.extensions.get::<Parts>()?;
        Some(Self {
            principal: parts.extensions.get::<Principal>().copied()?,
            key: parts.extensions.get::<AgentKey>().copied()?,
            writes: parts.extensions.get::<WriteCount>().cloned()?,
            request_id: RequestId::of(&parts.extensions),
        })
    }
}

impl AgentServer {
    /// The server that answers tool calls through `router`.
    pub(super) fn new(state: AppState, router: Router) -> Self {
        Self { state, router }
    }

    /// Answers one call of `request`'s tool. A write by a key that may only read is refused
    /// before its arguments are looked at, so the answer says nothing about what they name; the
    /// inner gate would refuse it again. Any other write is counted here, whatever it names.
    async fn answer(
        &self,
        request: CallToolRequestParams,
        caller: &Caller,
    ) -> Result<CallToolResult, ErrorData> {
        let Some(tool) = ToolKind::named(&request.name) else {
            return Err(ErrorData::invalid_params("There is no tool with this name.", None));
        };
        if tool.is_write() && !caller.key.may_write {
            let refusal = ServerError::Agent(AgentRefusal::ReadOnlyKey);
            let response = error_response(&refusal, &caller.request_id);
            return tool_result(response, &caller.request_id).await;
        }
        let call =
            ToolCall::read(tool, request.arguments.unwrap_or_default()).map_err(|error| {
                ErrorData::invalid_params(format!("{}: {error}", tool.name()), None)
            })?;
        if tool.is_write() {
            let agent = (caller.principal, &caller.writes);
            if let Err(refusal) = count_write(&self.state, agent, &caller.request_id).await {
                return tool_result(*refusal, &caller.request_id).await;
            }
        }
        tool_result(self.run(call, caller).await, &caller.request_id).await
    }

    /// Makes `call`'s request. A record type the user has no right on reads as one that does not
    /// exist, whatever the call was refused for, as it does in the descriptions: a refusal is
    /// only passed on once the API says the user may see the record type. A write sent again is
    /// answered with the record as it is now ([`Self::answer_again`]).
    async fn run(&self, call: ToolCall, caller: &Caller) -> Response {
        let record_type = call.record_type().map(str::to_owned);
        let response = self.send(call.request(self.state.routes()), caller).await;
        match record_type {
            Some(record_type) if may_tell_a_type_exists(&response) => {
                let description = description_path(&record_type).and_then(|path| get(&path));
                let described = self.send(description, caller).await;
                if !described.status().is_success() {
                    return described;
                }
                if is_stored(&response) {
                    return self.answer_again(response, &record_type, caller).await;
                }
                response
            }
            _ => response,
        }
    }

    /// The answer to a write sent again, whose stored answer is `stored`: the record it wrote,
    /// found by its id and read now as the user. So the agent gets the record with the version
    /// it has today, or what reading it answers when it is out of the user's reach or deleted
    /// since, and never a copy from before, with values the user may have lost the right to. The
    /// stored answer stays as it is. A delete's holds no record and is passed on.
    async fn answer_again(&self, stored: Response, record_type: &str, caller: &Caller) -> Response {
        let (parts, body) = stored.into_parts();
        // The inner router's own answer, whole in memory already.
        let Ok(bytes) = to_bytes(body, usize::MAX).await else {
            let error = ServerError::Internal("a stored answer could not be read");
            return error_response(&error, &caller.request_id);
        };
        if bytes.is_empty() {
            return Response::from_parts(parts, Body::empty());
        }
        let envelope = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
        let id = envelope.pointer("/data/id").and_then(Value::as_i64);
        let path = stored_record_path(self.state.routes(), record_type, id);
        self.send(path.and_then(|path| get(&path)), caller).await
    }

    /// `request`'s answer from the inner router, as `caller`, its idempotency key made the agent
    /// key's own (`retry.rs`); always an envelope or an empty
    /// success.
    async fn send(&self, request: Result<Request<Body>, ServerError>, caller: &Caller) -> Response {
        let own = request.and_then(|mut request| {
            keep_apart(request.headers_mut(), caller.key.id)?;
            Ok(request)
        });
        let mut request = match own {
            Ok(request) => request,
            Err(error) => return error_response(&error, &caller.request_id),
        };
        let extensions = request.extensions_mut();
        extensions.insert(caller.principal);
        extensions.insert(caller.key);
        extensions.insert(caller.request_id.clone());
        // A router never fails, it answers: its error type has no values.
        let Ok(response) = self.router.clone().oneshot(request).await;
        as_envelope(response, &caller.request_id)
    }
}

/// `true` for a refusal that could differ between a record type the user may not see and one
/// that does not exist, and for a stored answer, which no right was checked for. A failing
/// server reads the same for both.
fn may_tell_a_type_exists(response: &Response) -> bool {
    response.status().is_client_error() || is_stored(response)
}

/// `true` for the stored answer to a write that was sent again.
fn is_stored(response: &Response) -> bool {
    response.headers().contains_key(REPLAYED_HEADER)
}

impl ServerHandler for AgentServer {
    fn get_info(&self) -> ServerConfig {
        let server = Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION"));
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(server.with_title(SERVER_TITLE))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools: Result<Vec<Tool>, String> =
            ToolKind::ALL.into_iter().map(ToolKind::definition).collect();
        tools.map(ListToolsResult::with_all_items).map_err(|error| {
            tracing::error!(%error, "a tool's input schema could not be made");
            ErrorData::internal_error("The server failed to describe its tools.", None)
        })
    }

    /// Answers a tool call. The library runs this on a task of its own and only cancels the
    /// context when the HTTP request is dropped (the request timeout, a client gone), so the
    /// work is dropped here then, as it is for every other route.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(caller) = Caller::of(&context) else {
            tracing::error!("a tool call came without the agent its gate authenticated");
            return Err(ErrorData::internal_error("The server failed to read the caller.", None));
        };
        tokio::select! {
            () = context.ct.cancelled() => {
                Err(ErrorData::internal_error("The request was stopped.", None))
            }
            answered = self.answer(request, &caller) => answered.map(CallToolResponse::from),
        }
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        ToolKind::named(name)?.definition().ok()
    }
}
