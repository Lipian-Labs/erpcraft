// SPDX-License-Identifier: AGPL-3.0-only
//! The generators run on record types ported from ERPNext. Each snapshot was read line by line
//! against the definitions in `record_types/` before it was accepted; the snapshots carry the
//! licence of those definitions (GPL-3.0-only, see the crate README).

mod record_types;

use erpcraft_meta::{create_tables, form_view, list_view, routes};

/// Every standalone table's key to its tenant: an id too, in the tenants table.
const TENANT_KEY: &str = "FOREIGN KEY (\"tenant_id\") REFERENCES \"tenants\" (\"id\")";

fn pretty_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|error| error.to_string())
}

#[test]
fn ddl_for_sample_record_types() {
    insta::assert_snapshot!(create_tables(&record_types::schema().unwrap()).unwrap());
}

/// A rename is `UPDATE <table> SET name = ... WHERE tenant_id = ... AND id = ...`: one row. It
/// touches no other row only if no foreign key points at `name` and none cascades an update, which
/// is what this checks on the whole generated schema.
#[test]
fn a_rename_touches_one_row_and_no_link() {
    let ddl = create_tables(&record_types::schema().unwrap()).unwrap();
    assert!(!ddl.contains("ON UPDATE"), "no foreign key may cascade an update");
    let references: Vec<&str> = ddl.lines().filter(|line| line.contains("REFERENCES")).collect();
    assert!(!references.is_empty());
    for line in references {
        let to_id = line.ends_with("(\"tenant_id\", \"id\");")
            || line.ends_with("(\"tenant_id\", \"id\") ON DELETE CASCADE")
            || line.trim().trim_end_matches(',') == TENANT_KEY;
        assert!(to_id, "a foreign key must reference the target's id: {line}");
    }
    let name_lines = ddl
        .lines()
        .map(|line| line.trim().trim_end_matches(','))
        .filter(|line| line.contains("\"name\""));
    for line in name_lines {
        let allowed =
            line == "\"name\" VARCHAR(140) NOT NULL" || line == "UNIQUE (\"tenant_id\", \"name\")";
        assert!(allowed, "`name` may only be a column and its unique key: {line}");
    }
}

#[test]
fn routes_for_sample_record_types() {
    insta::assert_snapshot!(pretty_json(&routes(&record_types::schema().unwrap()).unwrap()));
}

#[test]
fn company_list_and_form() {
    let schema = record_types::schema().unwrap();
    insta::assert_snapshot!("company_list", pretty_json(&list_view(&schema, "company").unwrap()));
    insta::assert_snapshot!("company_form", pretty_json(&form_view(&schema, "company").unwrap()));
}

#[test]
fn mode_of_payment_form_has_account_grid() {
    let schema = record_types::schema().unwrap();
    insta::assert_snapshot!(pretty_json(&form_view(&schema, "mode_of_payment").unwrap()));
}

#[test]
fn definitions_survive_a_json_round_trip() {
    let json = serde_json::to_string(&record_types::all()).unwrap();
    let read: Vec<erpcraft_meta::RecordType> = serde_json::from_str(&json).unwrap();
    assert_eq!(read, record_types::all());
}
