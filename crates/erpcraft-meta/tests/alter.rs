// SPDX-License-Identifier: AGPL-3.0-only
//! The migration between two versions of a schema: one snapshot per kind of change, each on two
//! versions of a tiny schema, and the refusals. Each snapshot was read against the two versions
//! before it was accepted; `erpcraft-db/tests/alter_apply.rs` runs the same kinds of change on
//! Postgres and compares the catalogue with `create_tables` of the new version.

#![allow(clippy::unwrap_used, reason = "test helpers outside #[test] functions may panic")]

use erpcraft_meta::{
    AlterOptions, DataLoss, Field, FieldKind, FillValue, Literal, MetaError, NamingRule,
    RecordType, Schema, alter_tables,
};

/// A standalone `item` with `fields` after a required `title`.
fn item(fields: Vec<Field>) -> RecordType {
    let mut all = vec![Field::data("title", "Title").required()];
    all.extend(fields);
    RecordType::standalone("item", "Item", NamingRule::Custom).section(None, all)
}

/// A child record type `row` with `fields`.
fn row(fields: Vec<Field>) -> RecordType {
    RecordType::child("row", "Row").section(None, fields)
}

fn schema(record_types: Vec<RecordType>) -> Schema {
    Schema::new(record_types).unwrap()
}

/// The migration from `old` to `new` with `options`.
fn alter_with(old: Vec<RecordType>, new: Vec<RecordType>, options: &AlterOptions) -> String {
    alter_tables(&schema(old), &schema(new), options).unwrap()
}

fn alter(old: Vec<RecordType>, new: Vec<RecordType>) -> String {
    alter_with(old, new, &AlterOptions::new())
}

fn refusal(old: Vec<RecordType>, new: Vec<RecordType>, options: &AlterOptions) -> MetaError {
    alter_tables(&schema(old), &schema(new), options).unwrap_err()
}

fn data(length: u16) -> Field {
    Field::new("code", "Code", FieldKind::Data { max_length: length })
}

/// The record type and field the lossy cases change: `item.code`.
fn item_code() -> (String, String) {
    ("item".to_owned(), "code".to_owned())
}

#[test]
fn nothing_changed_gives_no_sql() {
    let relabelled = item(vec![]).plural("items_list");
    assert_eq!(alter(vec![item(vec![])], vec![relabelled]), "");
}

#[test]
fn new_record_type() {
    let warehouse = RecordType::standalone("warehouse", "Warehouse", NamingRule::Custom)
        .section(None, vec![Field::link("default_item", "Default Item", "item").unique()]);
    insta::assert_snapshot!(alter(vec![item(vec![])], vec![item(vec![]), warehouse]));
}

#[test]
fn new_single_record_type() {
    let settings = RecordType::single("settings", "Settings")
        .section(None, vec![Field::link("default_item", "Default Item", "item")]);
    insta::assert_snapshot!(alter(vec![item(vec![])], vec![item(vec![]), settings]));
}

#[test]
fn new_child_table() {
    let rows = Field::table("rows", "Rows", "row");
    let new = vec![row(vec![Field::int("qty", "Qty").required()]), item(vec![rows])];
    insta::assert_snapshot!(alter(vec![item(vec![])], new));
}

/// A new single record type, a new child table and a new `attachment` record type take no
/// attachments, so none of them gets the trigger that deletes attachments with their records
/// (`new_record_type` shows a standalone one getting it).
#[test]
fn only_a_new_table_that_takes_attachments_gets_the_attachments_trigger() {
    let settings = RecordType::single("settings", "Settings")
        .section(None, vec![Field::int("n", "N")]);
    let attachment = RecordType::standalone("attachment", "Attachment", NamingRule::Custom)
        .section(None, vec![Field::int("n", "N")]);
    let rows = Field::table("rows", "Rows", "row");
    let new = vec![row(vec![Field::int("qty", "Qty")]), item(vec![rows]), settings, attachment];
    let migration = alter(vec![item(vec![])], new);
    assert!(migration.contains("CREATE TABLE \"attachment\""), "{migration}");
    assert!(!migration.contains("CREATE TRIGGER"), "{migration}");
}

#[test]
fn new_nullable_column_with_its_constraints() {
    let kind = Field::select("kind", "Kind", &["A", "B"]).unique();
    insta::assert_snapshot!(alter(vec![item(vec![])], vec![item(vec![kind])]));
}

#[test]
fn new_check_column_brings_its_own_default() {
    let enabled = Field::check("enabled", "Enabled", true);
    insta::assert_snapshot!(alter(vec![item(vec![])], vec![item(vec![enabled])]));
}

#[test]
fn new_required_column_filled_by_a_default() {
    let options = AlterOptions::new().fill("item", "qty", FillValue::Default(Literal::Int(1)));
    let qty = Field::int("qty", "Qty").required();
    insta::assert_snapshot!(alter_with(vec![item(vec![])], vec![item(vec![qty])], &options));
}

#[test]
fn new_required_column_filled_by_a_backfill() {
    let value = FillValue::Backfill(Literal::Text("O'Brien".to_owned()));
    let options = AlterOptions::new().fill("item", "code", value);
    insta::assert_snapshot!(alter_with(
        vec![item(vec![])],
        vec![item(vec![data(10).required()])],
        &options
    ));
}

#[test]
fn new_column_of_a_child_record_type_reaches_its_table() {
    let old =
        vec![row(vec![Field::int("qty", "Qty")]), item(vec![Field::table("rows", "Rows", "row")])];
    let new = vec![
        row(vec![Field::int("qty", "Qty"), Field::date("due", "Due")]),
        item(vec![Field::table("rows", "Rows", "row")]),
    ];
    insta::assert_snapshot!(alter(old, new));
}

#[test]
fn new_link_gets_its_foreign_key_last() {
    let parent = Field::link("parent_item", "Parent", "item");
    insta::assert_snapshot!(alter(vec![item(vec![])], vec![item(vec![parent])]));
}

#[test]
fn widened_data_field() {
    insta::assert_snapshot!(alter(vec![item(vec![data(3)])], vec![item(vec![data(140)])]));
}

#[test]
fn narrowed_data_field_when_allowed() {
    let (record_type, field) = item_code();
    let options = AlterOptions::new().allow(DataLoss::NarrowField { record_type, field });
    insta::assert_snapshot!(alter_with(
        vec![item(vec![data(140)])],
        vec![item(vec![data(3)])],
        &options
    ));
}

#[test]
fn unique_key_added_and_dropped() {
    let old = vec![item(vec![data(10).unique(), Field::int("qty", "Qty")])];
    let new = vec![item(vec![data(10), Field::int("qty", "Qty").unique()])];
    insta::assert_snapshot!(alter(old, new));
}

#[test]
fn select_options_changed() {
    let old = vec![item(vec![Field::select("kind", "Kind", &["A", "B"])])];
    let new = vec![item(vec![Field::select("kind", "Kind", &["A", "B", "C"])])];
    insta::assert_snapshot!(alter(old, new));
}

#[test]
fn check_default_changed() {
    let old = vec![item(vec![Field::check("enabled", "Enabled", true)])];
    let new = vec![item(vec![Field::check("enabled", "Enabled", false)])];
    insta::assert_snapshot!(alter(old, new));
}

#[test]
fn field_becomes_required_and_another_optional() {
    let options = AlterOptions::new().fill("item", "qty", FillValue::Backfill(Literal::Int(0)));
    let old = vec![item(vec![Field::int("qty", "Qty"), data(10).required()])];
    let new = vec![item(vec![Field::int("qty", "Qty").required(), data(10)])];
    insta::assert_snapshot!(alter_with(old, new, &options));
}

#[test]
fn dropped_column_when_allowed() {
    let (record_type, field) = item_code();
    let options = AlterOptions::new().allow(DataLoss::DropField { record_type, field });
    insta::assert_snapshot!(alter_with(vec![item(vec![data(10)])], vec![item(vec![])], &options));
}

#[test]
fn dropped_record_type_when_allowed() {
    let rows = Field::table("rows", "Rows", "row");
    let old = vec![row(vec![Field::int("qty", "Qty")]), item(vec![rows])];
    let other = RecordType::standalone("other", "Other", NamingRule::Custom)
        .section(None, vec![Field::int("n", "N")]);
    let options =
        AlterOptions::new().allow(DataLoss::DropRecordType { record_type: "item".to_owned() });
    insta::assert_snapshot!(alter_with(old, vec![other], &options));
}

#[test]
fn changed_type_when_allowed() {
    let (record_type, field) = item_code();
    let options = AlterOptions::new().allow(DataLoss::ChangeFieldType { record_type, field });
    let code_as_int = Field::int("code", "Code").unique();
    insta::assert_snapshot!(alter_with(
        vec![item(vec![data(10)])],
        vec![item(vec![code_as_int])],
        &options
    ));
}

#[test]
fn new_required_column_without_a_value_is_refused() {
    let error = refusal(
        vec![item(vec![])],
        vec![item(vec![Field::int("qty", "Qty").required()])],
        &AlterOptions::new(),
    );
    let expected =
        MetaError::MissingFill { record_type: "item".to_owned(), field: "qty".to_owned() };
    assert_eq!(error, expected);
}

#[test]
fn field_becoming_required_without_a_value_is_refused() {
    let error = refusal(
        vec![item(vec![Field::int("qty", "Qty")])],
        vec![item(vec![Field::int("qty", "Qty").required()])],
        &AlterOptions::new(),
    );
    assert!(matches!(error, MetaError::MissingFill { .. }), "{error:?}");
}

#[test]
fn lossy_changes_are_refused_unless_allowed() {
    let cases = [
        (
            vec![item(vec![data(10)])],
            vec![item(vec![])],
            DataLoss::DropField { record_type: "item".to_owned(), field: "code".to_owned() },
        ),
        (
            vec![item(vec![data(10)])],
            vec![item(vec![data(5)])],
            DataLoss::NarrowField { record_type: "item".to_owned(), field: "code".to_owned() },
        ),
        (
            vec![item(vec![data(10)])],
            vec![item(vec![Field::text("code", "Code")])],
            DataLoss::ChangeFieldType { record_type: "item".to_owned(), field: "code".to_owned() },
        ),
    ];
    for (old, new, loss) in cases {
        assert_eq!(refusal(old, new, &AlterOptions::new()), MetaError::LossNotAllowed(loss));
    }
}

#[test]
fn dropped_record_type_is_refused_unless_allowed() {
    let other = RecordType::standalone("other", "Other", NamingRule::Custom)
        .section(None, vec![Field::int("n", "N")]);
    let error = refusal(vec![item(vec![]), other.clone()], vec![other], &AlterOptions::new());
    let loss = DataLoss::DropRecordType { record_type: "item".to_owned() };
    assert_eq!(error, MetaError::LossNotAllowed(loss));
}

#[test]
fn dropped_table_field_is_refused_unless_allowed() {
    let old =
        vec![row(vec![Field::int("qty", "Qty")]), item(vec![Field::table("rows", "Rows", "row")])];
    let error = refusal(old, vec![item(vec![])], &AlterOptions::new());
    let loss = DataLoss::DropField { record_type: "item".to_owned(), field: "rows".to_owned() };
    assert_eq!(error, MetaError::LossNotAllowed(loss));
}

#[test]
fn changed_naming_rule_is_refused() {
    let named =
        RecordType::standalone("item", "Item", NamingRule::Field { field: "title".to_owned() })
            .section(None, vec![Field::data("title", "Title").required()]);
    let error = refusal(vec![item(vec![])], vec![named], &AlterOptions::new());
    let expected = MetaError::UnsupportedChange {
        record_type: "item".to_owned(),
        change: "its naming rule changed",
    };
    assert_eq!(error, expected);
}

#[test]
fn changed_kind_is_refused() {
    let as_child = RecordType::child("item", "Item")
        .section(None, vec![Field::data("title", "Title").required()]);
    let error = refusal(vec![item(vec![])], vec![as_child], &AlterOptions::new());
    assert!(matches!(error, MetaError::UnsupportedChange { .. }), "{error:?}");
}

#[test]
fn an_option_the_migration_does_not_use_is_refused() {
    let options = AlterOptions::new().fill("item", "qty", FillValue::Default(Literal::Int(1)));
    let error = refusal(vec![item(vec![])], vec![item(vec![])], &options);
    let expected =
        MetaError::UnusedFill { record_type: "item".to_owned(), field: "qty".to_owned() };
    assert_eq!(error, expected);
}

/// Applying `create_tables` of the old version and then the migration must give the tables of
/// the new version; text cannot show that (Postgres can, in `erpcraft-db`), but the migration from
/// nothing to a schema must at least create exactly what `create_tables` creates.
#[test]
fn from_nothing_the_migration_is_create_tables() {
    let rows = Field::table("rows", "Rows", "row");
    let types = vec![row(vec![Field::link("item", "Item", "item")]), item(vec![rows])];
    let migration = alter(vec![], types.clone());
    assert_eq!(migration, erpcraft_meta::create_tables(&schema(types)).unwrap());
}
