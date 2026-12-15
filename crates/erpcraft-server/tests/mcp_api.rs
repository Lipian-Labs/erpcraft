// SPDX-License-Identifier: AGPL-3.0-only
//! The agents' tools against a real Postgres, through the MCP library's own client and the
//! served `/mcp` (#98): what each tool returns, the refusals a tool passes on in the API's words
//! (a missing right, a stale version, a hidden record type, an operation no agent has), a retried
//! write applied once, names that look like paths, and which agent key a history names. How an
//! agent gets in is `mcp_access.rs`. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::mcp::{Agent, ToolReply, mcp_config};
use common::{Fixture, US, User};

const SYSTEM_MANAGER: &str = "System Manager";
const ACCOUNTS_USER: &str = "Accounts User";

fn company(name: &str, abbr: &str) -> Value {
    json!({ "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD" })
}

/// A fixture with the endpoint on, and a System Manager.
async fn managed() -> (Fixture, User) {
    let fixture = Fixture::with_config(mcp_config()).await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    (fixture, manager)
}

/// The names in a list tool's data.
fn names(reply: &ToolReply) -> Vec<&str> {
    let rows = reply.content["data"].as_array().expect("a list");
    rows.iter().map(|row| row["name"].as_str().expect("a name")).collect()
}

/// Creates company `name` through `agent`.
async fn create(agent: &Agent, (name, abbr): (&str, &str)) -> ToolReply {
    let arguments = json!({ "record_type": "company", "fields": company(name, abbr) });
    agent.done("create_record", arguments).await
}

#[tokio::test]
async fn the_nine_tools_are_listed() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, false).await;
    let tools = agent.tools().await;
    let listed: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(
        listed,
        [
            "list_record_types",
            "describe_record_type",
            "list_records",
            "read_record",
            "create_record",
            "update_record",
            "replace_record",
            "delete_record",
            "record_history",
        ]
    );
    fixture.finish().await;
}

#[tokio::test]
async fn record_types_are_listed_and_described() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, false).await;
    let types = agent.done("list_record_types", json!({})).await;
    assert!(names(&types).contains(&"company"), "{types:?}");
    assert!(types.content["request_id"].as_str().is_some_and(|id| !id.is_empty()), "{types:?}");
    let described = agent.done("describe_record_type", json!({ "name": "company" })).await;
    assert!(described.content["data"].to_string().contains("company_name"), "{described:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_list_pages_by_cursor_and_a_limit_out_of_range_is_the_apis_refusal() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, false).await;
    let first = agent.done("list_records", json!({ "record_type": "company", "limit": 1 })).await;
    assert_eq!((names(&first).len(), &first.content["has_more"]), (1, &json!(true)), "{first:?}");
    let cursor = first.content["cursor"].clone();
    let next = json!({ "record_type": "company", "limit": 1, "cursor": cursor });
    let second = agent.done("list_records", next).await;
    assert_eq!((names(&second).len(), &second.content["has_more"]), (1, &json!(false)));
    assert_ne!(names(&first), names(&second));
    let wrong = agent.call("list_records", json!({ "record_type": "company", "limit": 101 })).await;
    assert_eq!((wrong.is_error, wrong.code()), (true, Some("BAD_REQUEST")), "{wrong:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_record_is_created_read_changed_replaced_and_deleted() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let created = create(&agent, ("Acme", "AC")).await;
    let id = created.content["data"]["id"].as_i64().expect("an id");

    let by_name =
        agent.done("read_record", json!({ "record_type": "company", "name": "Acme" })).await;
    let by_id = agent.done("read_record", json!({ "record_type": "company", "id": id })).await;
    assert_eq!(by_name.content["data"], by_id.content["data"]);
    assert_eq!(by_name.version(), created.version());

    let update = json!({
        "record_type": "company", "name": "Acme", "version": by_name.version(),
        "fields": { "tax_id": "T-1" },
    });
    let updated = agent.done("update_record", update).await;
    assert_eq!(updated.content["data"]["tax_id"], json!("T-1"));
    assert_eq!(updated.content["data"]["abbr"], json!("AC"), "other fields stay");
    assert_ne!(updated.version(), by_name.version());

    let replace = json!({
        "record_type": "company", "id": id, "version": updated.version(),
        "fields": company("Acme", "AC"),
    });
    let replaced = agent.done("replace_record", replace).await;
    assert_eq!(replaced.content["data"]["tax_id"], Value::Null, "a field left out is cleared");

    let delete = json!({ "record_type": "company", "id": id, "version": replaced.version() });
    let deleted = agent.done("delete_record", delete).await;
    assert_eq!(
        (&deleted.content["data"], &deleted.content["version"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(fixture.company_id("Acme").await, None);
    let gone = agent.call("read_record", json!({ "record_type": "company", "id": id })).await;
    assert_eq!(gone.code(), Some("NOT_FOUND"), "{gone:?}");
    assert_eq!(gone.content["error"]["message"], json!("No such record."));
    fixture.finish().await;
}

#[tokio::test]
async fn a_single_record_is_read_with_neither_a_name_nor_an_id() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let single = json!({ "record_type": "tenant_settings" });
    let settings = agent.done("read_record", single.clone()).await;
    assert!(!settings.version().is_empty());
    agent.done("record_history", single).await;
    let named = json!({ "record_type": "tenant_settings", "name": "x" });
    assert_eq!(agent.call("read_record", named).await.code(), Some("BAD_REQUEST"));
    let delete = json!({ "record_type": "tenant_settings", "version": settings.version() });
    let refused = agent.call("delete_record", delete).await;
    assert_eq!(refused.code(), Some("METHOD_NOT_ALLOWED"), "{refused:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_right_the_user_lacks_is_refused_in_the_apis_words() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let clerk = fixture.user("clerk@example.com", &[ACCOUNTS_USER]).await;
    let agent = Agent::connect(&fixture, &clerk, true).await;
    let body = company("Acme", "AC");
    let arguments = json!({ "record_type": "company", "fields": body });
    let refused = agent.call("create_record", arguments).await;
    assert_eq!((refused.is_error, refused.code()), (true, Some("FORBIDDEN")), "{refused:?}");
    let target = (Method::POST, "/api/v1/companies");
    let direct = fixture.write(&clerk, target, (Some(&body), "direct")).await;
    assert_eq!(direct.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.content["error"], direct.body["error"]);
    assert_eq!(fixture.company_id("Acme").await, None);
    fixture.finish().await;
}

#[tokio::test]
async fn a_stale_version_changes_nothing() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let test_co = json!({ "record_type": "company", "name": "Test Co" });
    let read = agent.done("read_record", test_co.clone()).await;
    let change = |tax_id: &str| {
        json!({
            "record_type": "company", "name": "Test Co", "version": read.version(),
            "fields": { "tax_id": tax_id },
        })
    };
    agent.done("update_record", change("first")).await;
    let stale = agent.call("update_record", change("second")).await;
    assert_eq!((stale.is_error, stale.code()), (true, Some("PRECONDITION_FAILED")), "{stale:?}");
    let delete = json!({ "record_type": "company", "name": "Test Co", "version": read.version() });
    assert_eq!(agent.call("delete_record", delete).await.code(), Some("PRECONDITION_FAILED"));
    let kept = agent.done("read_record", test_co).await;
    assert_eq!(kept.content["data"]["tax_id"], json!("first"));
    fixture.finish().await;
}

#[tokio::test]
async fn a_record_type_the_user_may_not_see_reads_as_unknown_in_every_tool() {
    let fixture = Fixture::with_config(mcp_config()).await;
    let clerk = fixture.user("clerk@example.com", &[ACCOUNTS_USER]).await;
    let agent = Agent::connect(&fixture, &clerk, true).await;
    let types = agent.done("list_record_types", json!({})).await;
    assert!(!names(&types).contains(&"user"), "{types:?}");
    let expected = json!({ "code": "NOT_FOUND", "message": "No such record type.", "details": [] });
    // `user` exists and the clerk has no right on it; its create is one no agent has at all.
    for record_type in ["user", "no_such_type", "has_role", ""] {
        let one = json!({ "record_type": record_type, "name": "clerk@example.com" });
        let changed = json!({
            "record_type": record_type, "name": "clerk@example.com", "version": "1", "fields": {},
        });
        let deleted =
            json!({ "record_type": record_type, "name": "clerk@example.com", "version": "1" });
        let unnamed = json!({ "record_type": record_type });
        for (tool, arguments) in [
            ("describe_record_type", json!({ "name": record_type })),
            ("list_records", unnamed.clone()),
            ("read_record", one.clone()),
            ("read_record", unnamed),
            ("create_record", json!({ "record_type": record_type, "fields": {} })),
            ("update_record", changed.clone()),
            ("replace_record", changed),
            ("delete_record", deleted),
            ("record_history", one),
        ] {
            let reply = agent.call(tool, arguments).await;
            assert!(reply.is_error, "{tool} {record_type:?}: {reply:?}");
            assert_eq!(reply.content["error"], expected, "{tool} {record_type:?}");
        }
    }
    fixture.finish().await;
}

#[tokio::test]
async fn users_can_be_read_but_never_created_or_given_a_password() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let one = json!({ "record_type": "user", "name": "manager@example.com" });
    let read = agent.done("read_record", one).await;
    let fields = json!({ "email": "eve@example.com", "full_name": "Eve", "password": "x" });
    let create = json!({ "record_type": "user", "fields": fields });
    let refused = agent.call("create_record", create).await;
    assert_eq!(refused.code(), Some("METHOD_NOT_ALLOWED"), "{refused:?}");
    let change = json!({
        "record_type": "user", "name": "manager@example.com", "version": read.version(),
        "fields": { "full_name": "Eve" },
    });
    for tool in ["update_record", "replace_record"] {
        let refused = agent.call(tool, change.clone()).await;
        assert_eq!(refused.code(), Some("METHOD_NOT_ALLOWED"), "{tool}: {refused:?}");
    }
    // The name of the password route, as a record name, is only a record that is not there.
    let sneaky = json!({
        "record_type": "user", "name": "manager@example.com/password", "version": "1",
        "fields": { "password": "a new pass phrase" },
    });
    let refused = agent.call("replace_record", sneaky).await;
    assert!(refused.is_error, "{refused:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_retried_write_with_the_same_key_is_applied_once() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let arguments = json!({
        "record_type": "company", "fields": company("Once Ltd", "OL"),
        "idempotency_key": "create-once",
    });
    let first = agent.done("create_record", arguments.clone()).await;
    let again = agent.done("create_record", arguments.clone()).await;
    assert_eq!(again.content["data"], first.content["data"]);
    assert_eq!(again.version(), first.version());
    let history = json!({ "record_type": "company", "name": "Once Ltd" });
    let history = agent.done("record_history", history).await;
    assert_eq!(history.content["data"].as_array().map(Vec::len), Some(1), "{history:?}");
    // The same key for another change is a mistake the API names.
    let mut other = arguments.clone();
    other["fields"] = company("Twice Ltd", "TL");
    let reused = agent.call("create_record", other).await;
    assert_eq!(reused.code(), Some("IDEMPOTENCY_KEY_REUSED"), "{reused:?}");
    // Without a key every call is a change of its own: the second finds the name taken.
    let mut keyless = arguments;
    keyless.as_object_mut().unwrap().remove("idempotency_key");
    assert_eq!(agent.call("create_record", keyless).await.code(), Some("CONFLICT"));
    fixture.finish().await;
}

#[tokio::test]
async fn a_stored_answer_is_hidden_once_the_user_may_not_see_the_record_type() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let arguments = json!({
        "record_type": "company", "fields": company("Once Ltd", "OL"),
        "idempotency_key": "create-once",
    });
    agent.done("create_record", arguments.clone()).await;
    fixture.remove_roles(&manager).await;
    let again = agent.call("create_record", arguments).await;
    assert_eq!(again.code(), Some("NOT_FOUND"), "{again:?}");
    assert_eq!(again.content["error"]["message"], json!("No such record type."));
    assert!(!format!("{again:?}").contains("Once Ltd"), "{again:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_stored_answer_is_hidden_once_the_user_may_not_read_its_record() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let create = json!({
        "record_type": "company", "fields": company("Once Ltd", "OL"),
        "idempotency_key": "create-once",
    });
    let created = agent.done("create_record", create.clone()).await;
    let one = json!({ "record_type": "company", "id": created.content["data"]["id"] });
    let update = json!({
        "record_type": "company", "name": "Once Ltd", "version": created.version(),
        "fields": { "tax_id": "T-1" }, "idempotency_key": "update-once",
    });
    let updated = agent.done("update_record", update.clone()).await;
    assert_eq!(agent.done("update_record", update.clone()).await.version(), updated.version());

    // Companies stay in reach, this one does not.
    let test_co = fixture.company_id("Test Co").await.unwrap();
    fixture.restrict_to_company(&manager, test_co).await;
    let read = agent.call("read_record", one).await;
    assert_eq!(read.code(), Some("NOT_FOUND"), "{read:?}");
    for (tool, arguments) in [("create_record", create), ("update_record", update)] {
        let again = agent.call(tool, arguments).await;
        assert!(again.is_error, "{tool}: {again:?}");
        assert_eq!(again.content["error"], read.content["error"], "{tool}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn a_write_sent_again_is_answered_with_the_record_as_it_is_now() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let version = create(&agent, ("Once Ltd", "OL")).await.version().to_owned();
    let change = |version: &str, tax_id: &str, key: &str| {
        json!({
            "record_type": "company", "name": "Once Ltd", "version": version,
            "fields": { "tax_id": tax_id }, "idempotency_key": key,
        })
    };
    let first = change(&version, "T-OLD", "first");
    let written = agent.done("update_record", first.clone()).await;
    let second = change(written.version(), "T-NEW", "second");
    let newest = agent.done("update_record", second).await;

    let again = agent.done("update_record", first).await;
    assert_eq!(again.content["data"]["tax_id"], json!("T-NEW"));
    assert_eq!(again.version(), newest.version());
    assert!(!format!("{again:?}").contains("T-OLD"), "{again:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_delete_sent_again_is_still_done() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let created = create(&agent, ("Gone Ltd", "GL")).await;
    let delete = json!({
        "record_type": "company", "name": "Gone Ltd", "version": created.version(),
        "idempotency_key": "delete-once",
    });
    for _ in 0..2 {
        let deleted = agent.done("delete_record", delete.clone()).await;
        assert_eq!(deleted.content["data"], Value::Null);
    }
    fixture.finish().await;
}

#[tokio::test]
async fn an_agents_retry_key_never_answers_for_its_users_own_program() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let first = create(&agent, ("Twice Ltd", "TW")).await;
    let delete = json!({
        "record_type": "company", "name": "Twice Ltd", "version": first.version(),
        "idempotency_key": "same-words",
    });
    agent.done("delete_record", delete).await;
    create(&agent, ("Twice Ltd", "TW")).await;

    let path = "/api/v1/companies/Twice%20Ltd";
    let deleted = fixture.write(&manager, (Method::DELETE, path), (None, "same-words")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    let one = json!({ "record_type": "company", "name": "Twice Ltd" });
    let gone = agent.call("read_record", one).await;
    assert_eq!(gone.code(), Some("NOT_FOUND"), "{gone:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn names_that_look_like_paths_reach_their_own_record_and_no_other_route() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    let awkward = [
        "a/b",
        "50%",
        "%2F",
        "why?x=1",
        "#1",
        "..",
        "by-id",
        "by-id/1",
        "Café 株式会社",
        "history",
    ];
    let mut made = Vec::new();
    for (step, name) in awkward.into_iter().enumerate() {
        let created = create(&agent, (name, &format!("W{step}"))).await;
        made.push((name, created.content["data"]["id"].clone()));
    }
    for (name, id) in made {
        let one = json!({ "record_type": "company", "name": name });
        let read = agent.done("read_record", one.clone()).await;
        let data = &read.content["data"];
        assert_eq!((&data["name"], &data["id"]), (&json!(name), &id), "{read:?}");
        let history = agent.done("record_history", one).await;
        let rows = history.content["data"].as_array().expect("a history");
        assert_eq!(rows.len(), 1, "{name:?}: {history:?}");
        assert_eq!(rows[0]["record_name"], json!(name), "{history:?}");
    }
    // None of these is a record; none may become the list, another type or another route.
    for name in ["", ".", "../currencies/USD", "Test Co/history", "Test%20Co"] {
        let one = json!({ "record_type": "company", "name": name });
        let reply = agent.call("read_record", one).await;
        let expected = if name.is_empty() { "BAD_REQUEST" } else { "NOT_FOUND" };
        assert_eq!((reply.is_error, reply.code()), (true, Some(expected)), "{name:?}: {reply:?}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn a_history_names_the_agent_key_of_a_change_and_null_for_a_direct_one() {
    let (fixture, manager) = managed().await;
    let (key_id, key) = fixture.agent_key(&manager, true).await;
    let agent = Agent::with_key(common::serve(&fixture).await, &key).await;
    create(&agent, ("Audited", "AU")).await;
    let patch = json!({ "tax_id": "T-1" });
    let target = (Method::PATCH, "/api/v1/companies/Audited");
    let direct = fixture.write(&manager, target, (Some(&patch), "direct")).await;
    assert_eq!(direct.status, StatusCode::OK, "{direct:?}");
    let one = json!({ "record_type": "company", "name": "Audited" });
    let history = agent.done("record_history", one).await;
    let rows = history.content["data"].as_array().expect("a history");
    let keys: Vec<&Value> =
        rows.iter().map(|row| row.get("agent_key_id").expect("every row says it")).collect();
    assert_eq!(keys, [&Value::Null, &json!(key_id.0)], "{history:?}");
    let user = json!({ "kind": "user", "user_id": manager.principal.user_id.0 });
    assert!(rows.iter().all(|row| row["actor"] == user), "both are the user's: {history:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn malformed_calls_are_protocol_errors() {
    let (fixture, manager) = managed().await;
    let agent = Agent::connect(&fixture, &manager, true).await;
    for (tool, arguments) in [
        ("drop_database", json!({})),
        ("read_record", json!({ "name": "Test Co" })),
        ("delete_record", json!({ "record_type": "company", "name": "Test Co" })),
        ("list_records", json!({ "record_type": "company", "filter": "x" })),
    ] {
        let answered = agent.try_call(tool, arguments).await;
        assert!(matches!(answered, Err(rmcp::ServiceError::McpError(_))), "{tool}: {answered:?}");
    }
    assert!(fixture.company_id("Test Co").await.is_some());
    fixture.finish().await;
}
