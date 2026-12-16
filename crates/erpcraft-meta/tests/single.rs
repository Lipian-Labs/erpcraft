// SPDX-License-Identifier: AGPL-3.0-only
//! Single record types (one record per tenant): the DDL, routes and views generated for the small
//! sample in `record_types/settings.rs`, and every refusal that only a single has. The sample is
//! checked in a schema of its own with the sample currency, so the snapshots of `generate.rs` stay
//! as they are; the expected values here are written out by hand from the definitions.

#![allow(clippy::unwrap_used, reason = "test helpers outside #[test] functions may panic")]

#[path = "record_types/currency.rs"]
mod currency;
#[path = "record_types/settings.rs"]
mod settings;

use erpcraft_meta::{
    Field, FormView, HttpMethod, ItemKey, LinkField, MetaError, NamingRule, Operation, RecordKind,
    RecordType, RouteSet, Schema, create_tables, form_view, list_view, routes,
};

const SETTINGS: &str = "sample_settings";

fn schema_of(record_types: Vec<RecordType>) -> Result<Schema, MetaError> {
    Schema::new(record_types)
}

fn sample_schema() -> Schema {
    schema_of(vec![currency::currency(), settings::sample_settings()]).unwrap()
}

fn settings_routes() -> RouteSet {
    routes(&sample_schema()).unwrap().into_iter().find(|set| set.record_type == SETTINGS).unwrap()
}

/// A single with the given fields, for the refusals.
fn single_with(fields: Vec<Field>) -> RecordType {
    RecordType::single("settings", "Settings").section(None, fields)
}

#[test]
fn should_key_a_single_by_the_tenant_alone_with_no_id_or_name() {
    let ddl = create_tables(&sample_schema()).unwrap();
    let expected = r#"

CREATE TABLE "sample_settings" (
    "tenant_id" BIGINT NOT NULL,
    "created_at" TIMESTAMPTZ NOT NULL DEFAULT now(),
    "modified_at" TIMESTAMPTZ NOT NULL DEFAULT now(),
    "time_zone" VARCHAR(140) NOT NULL,
    "week_start" VARCHAR(140) NOT NULL,
    "default_currency" BIGINT,
    PRIMARY KEY ("tenant_id"),
    FOREIGN KEY ("tenant_id") REFERENCES "tenants" ("id"),
    CHECK ("week_start" IN ('Sunday', 'Monday'))
);

ALTER TABLE "sample_settings" ENABLE ROW LEVEL SECURITY;

CREATE POLICY "tenant_isolation" ON "sample_settings"
    USING ("tenant_id" = current_tenant_id())
    WITH CHECK ("tenant_id" = current_tenant_id());

ALTER TABLE "sample_settings" ADD FOREIGN KEY ("tenant_id", "default_currency")
    REFERENCES "currency" ("tenant_id", "id");
"#;
    assert!(ddl.ends_with(expected), "{ddl}");
}

#[test]
fn should_route_a_single_to_one_path_read_and_replaced() {
    let set = settings_routes();
    let path = "/api/v1/sample-settings";
    assert_eq!((set.collection_path, set.id_item_path), (None, None));
    assert_eq!(set.item_path, path);
    assert!(set.routes.iter().all(|route| route.path == path));
    let routes: Vec<(HttpMethod, Operation, Option<ItemKey>, u16)> = set
        .routes
        .iter()
        .map(|route| (route.method, route.operation, route.item_key, route.success_status))
        .collect();
    assert_eq!(
        routes,
        [
            (HttpMethod::Get, Operation::Read, Some(ItemKey::Single), 200),
            (HttpMethod::Put, Operation::Replace, Some(ItemKey::Single), 200),
        ]
    );
}

#[test]
fn should_list_a_singles_writable_fields_and_links() {
    let set = settings_routes();
    assert_eq!(set.writable_fields, ["time_zone", "week_start", "default_currency"]);
    assert!(set.child_tables.is_empty());
    assert_eq!(
        set.links,
        [LinkField { field: "default_currency".to_owned(), target: "currency".to_owned() }]
    );
}

#[test]
fn should_serialise_a_singles_missing_paths_as_null() {
    let json = serde_json::to_value(settings_routes()).unwrap();
    assert_eq!(json["collection_path"], serde_json::Value::Null);
    assert_eq!(json["id_item_path"], serde_json::Value::Null);
    assert_eq!(json["routes"][0]["item_key"], serde_json::json!("single"));
}

#[test]
fn should_give_a_single_a_form() {
    let view: FormView = form_view(&sample_schema(), SETTINGS).unwrap();
    assert_eq!(view.label, "Sample Settings");
    let labels: Vec<Option<&str>> =
        view.sections.iter().map(|section| section.label.as_deref()).collect();
    assert_eq!(labels, [Some("Localization")]);
    let fields: Vec<(&str, bool)> = view
        .sections
        .iter()
        .flat_map(|section| section.fields.iter())
        .map(|field| (field.name.as_str(), field.required))
        .collect();
    assert_eq!(fields, [("time_zone", true), ("week_start", true), ("default_currency", false)]);
}

#[test]
fn should_refuse_a_list_view_of_a_single() {
    assert_eq!(
        list_view(&sample_schema(), SETTINGS),
        Err(MetaError::SingleHasNoListView(SETTINGS.to_owned()))
    );
}

#[test]
fn should_refuse_a_link_to_a_single() {
    let thing = RecordType::standalone("thing", "Thing", NamingRule::Custom)
        .section(None, vec![Field::link("settings", "Settings", SETTINGS)]);
    let result = schema_of(vec![settings::sample_settings(), currency::currency(), thing]);
    assert_eq!(
        result,
        Err(MetaError::LinkToSingle {
            record_type: "thing".to_owned(),
            field: "settings".to_owned(),
            target: SETTINGS.to_owned(),
        })
    );
}

#[test]
fn should_refuse_a_table_field_on_a_single() {
    let row = RecordType::child("row", "Row").section(None, vec![Field::int("n", "N")]);
    let single = single_with(vec![Field::table("rows", "Rows", "row")]);
    assert_eq!(
        schema_of(vec![row, single]),
        Err(MetaError::TableOnSingle {
            record_type: "settings".to_owned(),
            field: "rows".to_owned(),
        })
    );
}

#[test]
fn should_refuse_a_unique_field_on_a_single() {
    let single = single_with(vec![Field::data("code", "Code").unique()]);
    assert_eq!(
        schema_of(vec![single]),
        Err(MetaError::UniqueOnSingle {
            record_type: "settings".to_owned(),
            field: "code".to_owned(),
        })
    );
}

#[test]
fn should_refuse_a_plural_on_a_single() {
    let single = single_with(vec![Field::int("n", "N")]).plural("settings_list");
    assert_eq!(schema_of(vec![single]), Err(MetaError::PluralOnSingle("settings".to_owned())));
}

#[test]
fn should_refuse_a_single_whose_path_is_another_record_types_plural() {
    // The sample currency's plural is `currencies`; a single named that would share its path.
    let single =
        RecordType::single("currencies", "Currencies").section(None, vec![Field::int("n", "N")]);
    assert_eq!(
        schema_of(vec![currency::currency(), single]),
        Err(MetaError::DuplicatePlural {
            record_type: "currencies".to_owned(),
            plural: "currencies".to_owned(),
        })
    );
}

#[test]
fn should_read_a_single_from_json_and_write_it_back() {
    let json = r#"{
        "name": "sample_settings", "label": "Sample Settings",
        "kind": {"kind": "single"},
        "sections": [{"label": "Localization", "fields": [
            {"name": "time_zone", "label": "Time Zone", "kind": {"type": "data", "max_length": 140},
             "required": true}
        ]}]
    }"#;
    let read: RecordType = serde_json::from_str(json).unwrap();
    assert_eq!(read.kind, RecordKind::Single);
    assert!(read.is_single());
    let again: RecordType = serde_json::from_str(&serde_json::to_string(&read).unwrap()).unwrap();
    assert_eq!(again, read);
    assert_eq!(serde_json::to_value(&read.kind).unwrap(), serde_json::json!({"kind": "single"}));
}
