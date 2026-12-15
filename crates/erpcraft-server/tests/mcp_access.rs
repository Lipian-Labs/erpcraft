// SPDX-License-Identifier: AGPL-3.0-only
//! Who gets in at `/mcp` and how it speaks HTTP, against a real Postgres (#98): an agent key and
//! nothing else, and an agent key nowhere else (not on the HTTP API, not on the change feed); a
//! key that may only read writes nothing, whatever tool it tries; an agent shares its user's
//! limits; the endpoint absent unless it is switched on; any `Origin` refused; and the MCP
//! library's own answers passed on with the server's headers. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use erpcraft_api::{CHANGES_PATH, ClientMessage, ErrorCode, REQUEST_ID_HEADER, ServerMessage};
use erpcraft_server::{Config, RateLimits};
use futures_util::{SinkExt, StreamExt};
use rmcp::model::{CallToolRequestParams, ProtocolVersion};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{ClientLifecycleMode, ClientServiceExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use common::mcp::{Agent, RawReply, client_config, list_tools_message, mcp_config, raw, send_raw};
use common::{Fixture, PASSWORD, TENANT_NAME, US, User, request, serve};

const SYSTEM_MANAGER: &str = "System Manager";
const TEST_CO: &str = "/api/v1/companies/Test%20Co";

/// The longest the change feed may take to answer.
const WAIT: Duration = Duration::from_secs(15);

/// Tries of a rate-limit sequence, which a minute boundary in the middle starts afresh.
const WINDOW_TRIES: u8 = 3;

async fn manager(fixture: &Fixture) -> User {
    fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await
}

/// Lists the tools as `key`, raw.
async fn list_tools(fixture: &Fixture, key: Option<&str>) -> RawReply {
    send_raw(fixture, raw(Method::POST, key, &list_tools_message())).await
}

/// An access token of `user`, from signing in.
async fn access_token(fixture: &Fixture, user: &User) -> String {
    let body = json!({ "tenant": TENANT_NAME, "email": user.email, "password": PASSWORD });
    let target = (Method::POST, "/api/v1/auth/sign-in");
    let reply = fixture.send(request(None, target, (Some(&body), None))).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    reply.body["data"]["access_token"].as_str().expect("an access token").to_owned()
}

/// Rows of the audit log and stored idempotency keys: what any write leaves behind.
async fn traces(fixture: &Fixture) -> (i64, i64) {
    (fixture.db.count("audit_log").await, fixture.db.count("api_idempotency_keys").await)
}

#[tokio::test]
async fn only_a_live_agent_key_signs_in() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (key_id, key) = fixture.agent_key(&user, true).await;
    assert_eq!(list_tools(&fixture, Some(&key)).await.status, StatusCode::OK);

    let access = access_token(&fixture, &user).await;
    let (revoked_id, revoked) = fixture.agent_key(&user, true).await;
    assert_ne!(key_id, revoked_id);
    fixture.revoke_agent_key(revoked_id).await;
    let unknown = format!("kag_{}", "0".repeat(64));
    let refused = [None, Some(&access), Some(&user.api_key), Some(&revoked), Some(&unknown)];
    let mut messages = Vec::new();
    for credential in refused {
        let reply = list_tools(&fixture, credential.map(String::as_str)).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{reply:?}");
        assert_eq!(reply.header("www-authenticate"), Some("Bearer"), "{reply:?}");
        let body = reply.json();
        assert_eq!(body["error"]["code"], json!("UNAUTHENTICATED"));
        assert_eq!(body["meta"]["request_id"].as_str(), reply.header(REQUEST_ID_HEADER));
        messages.push(body["error"]["message"].clone());
    }
    assert!(messages.iter().all(|message| *message == messages[0]), "{messages:?}");
    assert_eq!(list_tools(&fixture, Some(&key)).await.status, StatusCode::OK, "still good");
    fixture.finish().await;
}

#[tokio::test]
async fn an_agent_key_without_its_tenant_is_refused() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, true).await;
    let mut no_tenant = raw(Method::POST, Some(&key), &list_tools_message());
    no_tenant.headers_mut().remove(erpcraft_server::TENANT_HEADER);
    assert_eq!(send_raw(&fixture, no_tenant).await.status, StatusCode::UNAUTHORIZED);
    fixture.finish().await;
}

#[tokio::test]
async fn an_agent_key_is_refused_by_the_http_api() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, true).await;
    let as_agent = User { api_key: key, ..user };
    let patch = json!({ "tax_id": "T-1" });
    for uri in [TEST_CO, "/api/v1/companies", "/api/v1/meta/record-types"] {
        let reply = fixture.call(&as_agent, (Method::GET, uri), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{uri}: {reply:?}");
        assert_eq!(reply.code(), Some("UNAUTHENTICATED"));
    }
    let write = fixture.write(&as_agent, (Method::PATCH, TEST_CO), (Some(&patch), "w")).await;
    assert_eq!(write.status, StatusCode::UNAUTHORIZED, "{write:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn an_agent_key_is_refused_by_the_change_feed() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (_, token) = fixture.agent_key(&user, true).await;
    let url = format!("ws://{}{CHANGES_PATH}", serve(&fixture).await);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.expect("connect");
    let auth = ClientMessage::Auth { tenant: TENANT_NAME.to_owned(), token };
    let text = serde_json::to_string(&auth).expect("write the message");
    socket.send(Message::text(text)).await.expect("send");
    let frame = tokio::time::timeout(WAIT, socket.next()).await.expect("an answer in time");
    let Some(Ok(Message::Text(text))) = &frame else { panic!("expected a message: {frame:?}") };
    let answer: ServerMessage = serde_json::from_str(text.as_str()).expect("a server message");
    let ServerMessage::Error { error, .. } = &answer else { panic!("not refused: {answer:?}") };
    assert_eq!(error.code, ErrorCode::Unauthenticated);
    fixture.finish().await;
}

#[tokio::test]
async fn a_read_only_key_writes_nothing_with_any_tool() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let agent = Agent::connect(&fixture, &user, false).await;
    let test_co = json!({ "record_type": "company", "name": "Test Co" });
    let version = agent.done("read_record", test_co.clone()).await.version().to_owned();
    let before = traces(&fixture).await;
    let fields = json!({ "company_name": "Acme", "abbr": "AC", "country": US });
    let change = json!({
        "record_type": "company", "name": "Test Co", "version": version,
        "fields": { "tax_id": "T-1" },
    });
    let unknown = json!({ "record_type": "no_such_type", "fields": {} });
    let mut messages = Vec::new();
    for (tool, arguments) in [
        ("create_record", json!({ "record_type": "company", "fields": fields })),
        ("update_record", change.clone()),
        ("replace_record", change),
        ("delete_record", json!({ "record_type": "company", "id": 1, "version": version })),
        // Refused before anything is looked up: what the call names makes no difference.
        ("create_record", unknown),
        ("delete_record", json!({})),
    ] {
        let reply = agent.call(tool, arguments).await;
        assert_eq!((reply.is_error, reply.code()), (true, Some("FORBIDDEN")), "{tool}: {reply:?}");
        messages.push(reply.content["error"]["message"].as_str().unwrap().to_owned());
    }
    assert!(messages.iter().all(|message| message.contains("may only read")), "{messages:?}");
    assert_eq!(traces(&fixture).await, before);
    assert_eq!(agent.done("read_record", test_co).await.version(), version);
    assert_eq!(fixture.company_id("Acme").await, None);
    fixture.finish().await;
}

#[tokio::test]
async fn an_agents_writes_count_against_its_users_limit() {
    let rate_limits = RateLimits { writes_per_minute: 1, ..RateLimits::default() };
    let fixture = Fixture::with_config(Config { rate_limits, ..mcp_config() }).await;
    let patch = json!({ "tax_id": "T-1" });
    for attempt in 0..WINDOW_TRIES {
        let email = format!("manager{attempt}@example.com");
        let user = fixture.user(&email, &[SYSTEM_MANAGER]).await;
        let agent = Agent::connect(&fixture, &user, true).await;
        let direct = fixture.write(&user, (Method::PATCH, TEST_CO), (Some(&patch), "w")).await;
        assert_eq!(direct.status, StatusCode::OK, "{direct:?}");
        let version = direct.header("etag").unwrap().trim_matches('"').to_owned();
        let change = json!({
            "record_type": "company", "name": "Test Co", "version": version,
            "fields": { "tax_id": "T-2" },
        });
        let reply = agent.call("update_record", change).await;
        if !reply.is_error {
            continue; // A new minute began between the two writes.
        }
        assert_eq!(reply.code(), Some("RATE_LIMITED"), "{reply:?}");
        let wait = reply.content["retry_after_secs"].as_u64().expect("seconds to wait");
        assert!((1..=60).contains(&wait), "{wait}");
        fixture.finish().await;
        return;
    }
    panic!("every try straddled a minute boundary");
}

/// Calls `tool` as `key`, raw: the HTTP response's remaining requests, and the refusal's code.
async fn call_raw(fixture: &Fixture, key: &str, call: (&str, Value)) -> (String, Value) {
    let (tool, arguments) = call;
    let message = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let reply = send_raw(fixture, raw(Method::POST, Some(key), &message)).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    let remaining = reply.header("x-ratelimit-remaining").expect("the limit's headers").to_owned();
    (remaining, reply.json()["result"]["structuredContent"]["error"]["code"].clone())
}

#[tokio::test]
async fn the_write_limit_tells_nothing_of_a_hidden_record_type() {
    let rate_limits = RateLimits { writes_per_minute: 2, ..RateLimits::default() };
    let fixture = Fixture::with_config(Config { rate_limits, ..mcp_config() }).await;
    let (not_found, limited) = (json!("NOT_FOUND"), json!("RATE_LIMITED"));
    // `user` exists and the clerk has no right on it. Each has a user of its own, so both start
    // with every write left.
    let mut seen = Vec::new();
    for record_type in ["user", "no_such_type"] {
        for attempt in 0..WINDOW_TRIES {
            let email = format!("{record_type}{attempt}@example.com");
            let clerk = fixture.user(&email, &["Accounts User"]).await;
            let (_, key) = fixture.agent_key(&clerk, true).await;
            let change = json!({
                "record_type": record_type, "name": "x", "version": "1", "fields": {},
            });
            let mut answers = Vec::new();
            for tool in ["update_record", "replace_record", "update_record"] {
                answers.push(call_raw(&fixture, &key, (tool, change.clone())).await);
            }
            if answers.last().is_some_and(|(_, code)| *code == limited) {
                seen.push(answers);
                break; // No new minute began between the three writes.
            }
        }
    }
    let expected = vec![
        ("1".to_owned(), not_found.clone()),
        ("0".to_owned(), not_found),
        ("0".to_owned(), limited),
    ];
    assert_eq!(seen, [expected.clone(), expected]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_read_leaves_the_users_writes_alone() {
    let rate_limits = RateLimits { writes_per_minute: 1, ..RateLimits::default() };
    let fixture = Fixture::with_config(Config { rate_limits, ..mcp_config() }).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, true).await;
    let read = json!({ "record_type": "company", "name": "Test Co" });
    for _ in 0..2 {
        let (remaining, code) = call_raw(&fixture, &key, ("read_record", read.clone())).await;
        assert_eq!(code, Value::Null);
        assert!(remaining.parse::<u32>().unwrap() > 1, "the user's own limit: {remaining}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn refused_keys_count_against_the_client_address() {
    let rate_limits = RateLimits { unauthenticated_per_minute: 1, ..RateLimits::default() };
    let fixture = Fixture::with_config(Config { rate_limits, ..mcp_config() }).await;
    for _ in 0..WINDOW_TRIES {
        let _ = list_tools(&fixture, None).await;
        let reply = list_tools(&fixture, None).await;
        if reply.status == StatusCode::UNAUTHORIZED {
            continue; // A new minute began between the two requests.
        }
        assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS, "{reply:?}");
        assert_eq!(reply.json()["error"]["code"], json!("RATE_LIMITED"));
        assert_eq!(reply.header("www-authenticate"), None);
        fixture.finish().await;
        return;
    }
    panic!("every try straddled a minute boundary");
}

#[tokio::test]
async fn the_endpoint_is_an_ordinary_404_when_off() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, true).await;
    for credential in [None, Some(key.as_str())] {
        let reply = list_tools(&fixture, credential).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{reply:?}");
        assert_eq!(reply.json()["error"]["message"], json!("No such route."));
    }
    fixture.finish().await;
}

#[tokio::test]
async fn a_request_with_an_origin_is_refused_whatever_the_host() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, true).await;
    for origin in ["https://evil.example", "http://erp.example", "http://localhost", "null"] {
        let mut sent = raw(Method::POST, Some(&key), &list_tools_message());
        sent.headers_mut().insert(header::ORIGIN, origin.parse().unwrap());
        let reply = send_raw(&fixture, sent).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{origin}: {reply:?}");
    }
    // `raw` names a host that is not loopback, which is fine without an origin.
    assert_eq!(list_tools(&fixture, Some(&key)).await.status, StatusCode::OK);
    fixture.finish().await;
}

#[tokio::test]
async fn the_protocols_own_answers_pass_the_edge_with_its_headers() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, true).await;
    let key = Some(key.as_str());
    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let accepted = send_raw(&fixture, raw(Method::POST, key, &initialized)).await;
    assert_eq!((accepted.status, accepted.text.as_str()), (StatusCode::ACCEPTED, ""));

    let no_stream = send_raw(&fixture, raw(Method::GET, key, &Value::Null)).await;
    assert_eq!(no_stream.status, StatusCode::METHOD_NOT_ALLOWED, "{no_stream:?}");
    assert_eq!(no_stream.header("allow"), Some("POST"));

    let malformed = send_raw(&fixture, raw(Method::POST, key, &json!("not a message"))).await;
    assert!(malformed.status.is_client_error(), "{malformed:?}");
    assert!(!malformed.text.contains("\"meta\""), "not rewritten: {malformed:?}");

    let listed = list_tools(&fixture, key).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert!(listed.header("content-type").is_some_and(|kind| kind.contains("json")), "{listed:?}");
    assert_eq!(listed.header("mcp-session-id"), None, "no session is kept");
    assert_eq!(listed.json()["jsonrpc"], json!("2.0"));
    for reply in [&accepted, &no_stream, &malformed, &listed] {
        assert!(reply.header(REQUEST_ID_HEADER).is_some(), "{reply:?}");
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"), "{reply:?}");
        assert!(reply.header("x-ratelimit-limit").is_some(), "{reply:?}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn a_tool_result_carries_the_request_id_of_its_http_request() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, false).await;
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "list_record_types", "arguments": {} },
    });
    let mut sent = raw(Method::POST, Some(&key), &call);
    sent.headers_mut().insert(REQUEST_ID_HEADER, "agent-7".parse().unwrap());
    let reply = send_raw(&fixture, sent).await;
    assert_eq!(reply.header(REQUEST_ID_HEADER), Some("agent-7"));
    let result = &reply.json()["result"]["structuredContent"];
    assert_eq!(result["request_id"], json!("agent-7"), "{reply:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_body_over_the_limit_is_refused() {
    let fixture = Fixture::with_config(Config { body_limit: 256, ..mcp_config() }).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, true).await;
    let mut message = list_tools_message();
    message["params"] = json!({ "cursor": "x".repeat(500) });
    let reply = send_raw(&fixture, raw(Method::POST, Some(&key), &message)).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE, "{reply:?}");
    fixture.finish().await;
}

/// The protocol's newest revision has no handshake: each request says all it needs, and reaches
/// the tools by another way through the library.
#[tokio::test]
async fn the_protocol_without_a_handshake_works_too() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let user = manager(&fixture).await;
    let (_, key) = fixture.agent_key(&user, false).await;
    let config = client_config(serve(&fixture).await, &key);
    let lifecycle =
        ClientLifecycleMode::Discover { preferred_versions: vec![ProtocolVersion::LATEST] };
    let transport = StreamableHttpClientTransport::from_config(config);
    let service = ().serve_with_lifecycle(transport, lifecycle).await.expect("connect");
    assert_eq!(service.list_all_tools().await.expect("list the tools").len(), 9);
    let arguments = json!({ "record_type": "company", "name": "Test Co" });
    let call = CallToolRequestParams::new("read_record")
        .with_arguments(arguments.as_object().unwrap().clone());
    let result = service.call_tool(call).await.expect("a result");
    let content = result.structured_content.expect("structured content");
    assert_eq!(content["data"]["name"], json!("Test Co"));
    fixture.finish().await;
}
