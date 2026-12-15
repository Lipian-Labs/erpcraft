// SPDX-License-Identifier: AGPL-3.0-only
//! An agent for the tests of `/mcp`: the MCP library's own client against the served app, and raw
//! HTTP requests for what that client hides (statuses, headers).

use std::collections::HashMap;
use std::net::SocketAddr;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header};
use erpcraft_server::{Config, McpConfig, TENANT_HEADER};
use rmcp::model::{CallToolRequestParams, CallToolResult, Tool};
use rmcp::service::RunningService;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{RoleClient, ServiceError, ServiceExt};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{Fixture, User, serve, tenant_header};

/// Where the server answers agents.
pub const MCP: &str = "/mcp";

/// The default configuration with the agents' endpoint on.
pub fn mcp_config() -> Config {
    Config { mcp: McpConfig { enabled: true }, ..Config::default() }
}

/// What a tool answered: whether it was refused, and its structured content.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolReply {
    pub is_error: bool,
    pub content: Value,
}

impl ToolReply {
    fn of(result: CallToolResult) -> Self {
        let content = result.structured_content.expect("every result has structured content");
        Self { is_error: result.is_error == Some(true), content }
    }

    /// The refusal's code, if it is one.
    pub fn code(&self) -> Option<&str> {
        self.content.pointer("/error/code").and_then(Value::as_str)
    }

    /// The record's version.
    pub fn version(&self) -> &str {
        self.content["version"].as_str().unwrap_or_else(|| panic!("a version: {self:?}"))
    }
}

/// A connected agent.
pub struct Agent {
    service: RunningService<RoleClient, ()>,
}

impl Agent {
    /// An agent of `user` with a fresh key, connected to `fixture`'s app served on loopback.
    pub async fn connect(fixture: &Fixture, user: &User, may_write: bool) -> Self {
        let (_, key) = fixture.agent_key(user, may_write).await;
        Self::with_key(serve(fixture).await, &key).await
    }

    /// An agent with `key`, connected to `address`.
    pub async fn with_key(address: SocketAddr, key: &str) -> Self {
        let transport = StreamableHttpClientTransport::from_config(client_config(address, key));
        let service = ().serve(transport).await.expect("connect the agent");
        Self { service }
    }

    /// Calls `tool`, which must answer with a result (a refusal included).
    pub async fn call(&self, tool: &str, arguments: Value) -> ToolReply {
        ToolReply::of(self.try_call(tool, arguments).await.expect("a tool result"))
    }

    /// Calls `tool`, which must succeed, and returns its content.
    pub async fn done(&self, tool: &str, arguments: Value) -> ToolReply {
        let reply = self.call(tool, arguments).await;
        assert!(!reply.is_error, "{tool}: {reply:?}");
        reply
    }

    /// Calls `tool`; a protocol error is an `Err`.
    pub async fn try_call(
        &self,
        tool: &str,
        arguments: Value,
    ) -> Result<CallToolResult, ServiceError> {
        let arguments = arguments.as_object().expect("arguments are an object").clone();
        let call = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
        self.service.call_tool(call).await
    }

    /// The tools the server lists.
    pub async fn tools(&self) -> Vec<Tool> {
        self.service.list_all_tools().await.expect("list the tools")
    }
}

/// The client's configuration for `address`, with `key` and the seeded tenant.
pub fn client_config(address: SocketAddr, key: &str) -> StreamableHttpClientTransportConfig {
    let tenant = HeaderValue::from_str(&tenant_header()).expect("the tenant is a header value");
    let headers = HashMap::from([(HeaderName::from_static(TENANT_HEADER), tenant)]);
    StreamableHttpClientTransportConfig::with_uri(format!("http://{address}{MCP}"))
        .auth_header(key)
        .custom_headers(headers)
}

/// A raw request to `/mcp` with `body`, as `key` if given, under a host name of its own.
pub fn raw(method: Method, key: Option<&str>, body: &Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(MCP)
        .header(header::HOST, "erp.example")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(TENANT_HEADER, tenant_header());
    if let Some(key) = key {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {key}"));
    }
    builder.body(Body::from(body.to_string())).expect("build the request")
}

/// What a raw request was answered: `/mcp` also answers text and nothing, not only JSON.
#[derive(Debug)]
pub struct RawReply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub text: String,
}

impl RawReply {
    /// The body as JSON.
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|error| panic!("{error}: {self:?}"))
    }

    /// A header's text.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

/// Sends `request` through `fixture`'s router.
pub async fn send_raw(fixture: &Fixture, request: Request<Body>) -> RawReply {
    let response = fixture.router.clone().oneshot(request).await.expect("the router answers");
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, usize::MAX).await.expect("read the body");
    let text = String::from_utf8(bytes.to_vec()).expect("the body is text");
    RawReply { status: parts.status, headers: parts.headers, text }
}

/// The JSON-RPC request that lists the tools, whole in itself.
pub fn list_tools_message() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })
}
