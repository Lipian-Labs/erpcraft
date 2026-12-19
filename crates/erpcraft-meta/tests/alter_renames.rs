// SPDX-License-Identifier: AGPL-3.0-only
//! The migration between two versions of a schema when a record type or field was renamed, or a
//! new required column is filled by copying another column: one snapshot per case, each read
//! against the two versions, and the refusals. The other kinds of change are in `tests/alter.rs`;
//! `erpcraft-db/tests/alter_apply.rs` runs a rename and a copy on Postgres with rows in the tables.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers outside #[test] functions may panic"
)]

use erpcraft_meta::{
    AlterOptions, DataLoss, Field, FieldKind, FillValue, Literal, MetaError, NamingRule,
    RecordType, Rename, Schema, alter_tables,
};

/// A standalone record type `name` with `fields` after a required `title`.
fn standalone(name: &str, fields: Vec<Field>) -> RecordType {
    let mut all = vec![Field::data("title", "Title").required()];
    all.extend(fields);
    RecordType::standalone(name, "Item", NamingRule::Custom).section(None, all)
}

fn item(fields: Vec<Field>) -> RecordType {
    standalone("item", fields)
}

/// A child record type `row` with one int field.
fn row() -> RecordType {
    RecordType::child("row", "Row").section(None, vec![Field::int("qty", "Qty")])
}

/// A standalone `sale` that links to `target`.
fn sale(target: &str) -> RecordType {
    RecordType::standalone("sale", "Sale", NamingRule::Custom)
        .section(None, vec![Field::link("item", "Item", target)])
}

fn data(name: &str, length: u16) -> Field {
    Field::new(name, "Data", FieldKind::Data { max_length: length })
}

fn schema(record_types: Vec<RecordType>) -> Schema {
    Schema::new(record_types).unwrap()
}

fn alter_with(old: Vec<RecordType>, new: Vec<RecordType>, options: &AlterOptions) -> String {
    alter_tables(&schema(old), &schema(new), options).unwrap()
}

fn refusal(old: Vec<RecordType>, new: Vec<RecordType>, options: &AlterOptions) -> MetaError {
    alter_tables(&schema(old), &schema(new), options).unwrap_err()
}

/// The reason of a refused rename.
fn rename_refusal(old: Vec<RecordType>, new: Vec<RecordType>, options: &AlterOptions) -> String {
    match refusal(old, new, options) {
        MetaError::InvalidRename { reason, .. } => reason.to_owned(),
        other => panic!("expected a refused rename, got {other:?}"),
    }
}

/// The reason of a refused copy into `item.sku`.
fn copy_refusal(old: Vec<RecordType>, new: Vec<RecordType>, source: &str) -> String {
    let copy = FillValue::CopyFrom { field: source.to_owned() };
    let options = AlterOptions::new().fill("item", "sku", copy);
    match refusal(old, new, &options) {
        MetaError::InvalidFill { record_type, field, reason } => {
            assert_eq!((record_type.as_str(), field.as_str()), ("item", "sku"));
            reason.to_owned()
        }
        other => panic!("expected a refused copy, got {other:?}"),
    }
}

#[test]
fn renamed_field_keeps_its_column_and_constraints() {
    let old = vec![item(vec![data("code", 10).unique()])];
    let new = vec![item(vec![data("sku", 10).unique()])];
    let options = AlterOptions::new().rename_field("item", "code", "sku");
    insta::assert_snapshot!(alter_with(old, new, &options));
}

#[test]
fn renamed_record_type_takes_its_child_table_and_keeps_links_into_it() {
    let rows = || Field::table("rows", "Rows", "row");
    let old = vec![row(), item(vec![rows()]), sale("item")];
    let new = vec![row(), standalone("goods", vec![rows()]), sale("goods")];
    let options = AlterOptions::new().rename_record_type("item", "goods");
    insta::assert_snapshot!(alter_with(old, new, &options));
}

/// The trigger that deletes attachments with their records has one name on every table and
/// finds the record type by the table it fires on, so a renamed table keeps it untouched: the
/// migration is the table's rename and the names derived from it, and no trigger statement.
#[test]
fn renamed_record_type_keeps_its_attachments_trigger_as_it_is() {
    let options = AlterOptions::new().rename_record_type("item", "goods");
    let migration = alter_with(vec![item(vec![])], vec![standalone("goods", vec![])], &options);
    assert!(migration.starts_with("ALTER TABLE \"item\" RENAME TO \"goods\";"), "{migration}");
    assert!(!migration.contains("TRIGGER"), "{migration}");
}

#[test]
fn rename_and_other_changes_on_the_same_table() {
    let kind = |options: &[&str]| Field::select("kind", "Kind", options);
    let old = vec![item(vec![data("code", 10).unique(), Field::int("qty", "Qty"), kind(&["A"])])];
    let new = vec![standalone(
        "goods",
        vec![data("sku", 20).unique(), Field::int("qty", "Qty").required(), kind(&["A", "B"])],
    )];
    let options = AlterOptions::new()
        .rename_record_type("item", "goods")
        .rename_field("goods", "code", "sku")
        .fill("goods", "qty", FillValue::Backfill(Literal::Int(0)));
    insta::assert_snapshot!(alter_with(old, new, &options));
}

#[test]
fn renamed_table_field_renames_its_child_table() {
    let old = vec![row(), item(vec![Field::table("rows", "Rows", "row")])];
    let new = vec![row(), item(vec![Field::table("lines", "Lines", "row")])];
    let options = AlterOptions::new().rename_field("item", "rows", "lines");
    insta::assert_snapshot!(alter_with(old, new, &options));
}

#[test]
fn new_required_column_filled_by_a_copy() {
    let old = vec![item(vec![data("code", 10).required()])];
    let new = vec![item(vec![data("code", 10).required(), data("sku", 20).required()])];
    let copy = FillValue::CopyFrom { field: "code".to_owned() };
    let options = AlterOptions::new().fill("item", "sku", copy);
    insta::assert_snapshot!(alter_with(old, new, &options));
}

#[test]
fn field_becoming_required_is_filled_by_a_copy() {
    let old = vec![item(vec![data("code", 10).required(), data("sku", 20)])];
    let new = vec![item(vec![data("code", 10).required(), data("sku", 20).required()])];
    let copy = FillValue::CopyFrom { field: "code".to_owned() };
    let options = AlterOptions::new().fill("item", "sku", copy);
    let migration = alter_with(old, new, &options);
    let expected = "UPDATE \"item\" SET \"sku\" = \"code\" WHERE \"sku\" IS NULL;\n\n\
                    ALTER TABLE \"item\" ALTER COLUMN \"sku\" SET NOT NULL;\n";
    assert_eq!(migration, expected);
}

#[test]
fn renamed_child_record_type_writes_nothing() {
    let line = RecordType::child("line", "Line").section(None, vec![Field::int("qty", "Qty")]);
    let old = vec![row(), item(vec![Field::table("rows", "Rows", "row")])];
    let new = vec![line, item(vec![Field::table("rows", "Rows", "line")])];
    let options = AlterOptions::new().rename_record_type("row", "line");
    assert_eq!(alter_with(old, new, &options), "");
}

#[test]
fn a_rename_whose_names_are_missing_is_refused() {
    let old = || vec![item(vec![data("code", 10)])];
    let new = || vec![item(vec![data("sku", 10)])];
    let cases = [
        (AlterOptions::new().rename_field("item", "nope", "sku"), "names a field the old schema"),
        (AlterOptions::new().rename_field("item", "code", "nope"), "names a field the new schema"),
        (AlterOptions::new().rename_record_type("other", "item"), "names a record type the old"),
        (AlterOptions::new().rename_field("other", "code", "sku"), "names a record type the new"),
    ];
    for (options, expected) in cases {
        let reason = rename_refusal(old(), new(), &options);
        assert!(reason.starts_with(expected), "{reason}");
    }
}

#[test]
fn a_rename_onto_a_name_in_use_is_refused() {
    let both = || vec![item(vec![data("code", 10), data("sku", 10)])];
    let options = AlterOptions::new().rename_field("item", "code", "sku");
    let rename = Rename::Field {
        record_type: "item".to_owned(),
        from: "code".to_owned(),
        to: "sku".to_owned(),
    };
    let reason = "leaves the old name in the new schema";
    assert_eq!(refusal(both(), both(), &options), MetaError::InvalidRename { rename, reason });
}

#[test]
fn a_rename_onto_a_name_the_old_schema_holds_is_refused() {
    let old = vec![item(vec![data("code", 10), data("sku", 10)])];
    let new = vec![item(vec![data("sku", 10)])];
    let options = AlterOptions::new().rename_field("item", "code", "sku");
    let reason = rename_refusal(old, new, &options);
    assert_eq!(reason, "takes a name the old schema already has");
}

#[test]
fn a_rename_between_a_table_field_and_a_column_is_refused() {
    let old = vec![row(), item(vec![Field::table("rows", "Rows", "row")])];
    let new = vec![row(), item(vec![Field::int("lines", "Lines")])];
    let options = AlterOptions::new().rename_field("item", "rows", "lines");
    let reason = rename_refusal(old, new, &options);
    assert_eq!(reason, "is between a table field and a field with a column");
}

/// A rename across types is the rename plus the type change, which loses data like any other.
#[test]
fn a_rename_with_a_lossy_type_change_needs_its_loss_allowed() {
    let old = || vec![item(vec![data("code", 10)])];
    let new = || vec![item(vec![Field::int("sku", "SKU")])];
    let options = AlterOptions::new().rename_field("item", "code", "sku");
    let loss =
        DataLoss::ChangeFieldType { record_type: "item".to_owned(), field: "sku".to_owned() };
    assert_eq!(refusal(old(), new(), &options), MetaError::LossNotAllowed(loss.clone()));
    let migration = alter_with(old(), new(), &options.allow(loss));
    assert!(migration.starts_with("ALTER TABLE \"item\" RENAME COLUMN \"code\" TO \"sku\";"));
    assert!(migration.contains("ALTER TABLE \"item\" DROP COLUMN \"sku\";"), "{migration}");
}

#[test]
fn a_rename_into_another_kind_is_refused() {
    let as_child = RecordType::child("goods", "Goods")
        .section(None, vec![Field::data("title", "Title").required()]);
    let options = AlterOptions::new().rename_record_type("item", "goods");
    let error = refusal(vec![item(vec![])], vec![as_child], &options);
    let change = "its kind changed";
    assert_eq!(error, MetaError::UnsupportedChange { record_type: "goods".to_owned(), change });
}

#[test]
fn a_copy_from_a_column_that_cannot_fill_every_row_is_refused() {
    let new = |source: Field| vec![item(vec![source, data("sku", 20).required()])];
    let cases = [
        (data("code", 10), "code", "copies a column that may be empty"),
        (data("code", 30).required(), "code", "copies a column whose values do not all fit"),
        (data("code", 10).required(), "nope", "copies a field the record type does not have"),
        (data("code", 10).required(), "sku", "copies the field it fills"),
    ];
    for (source, name, expected) in cases {
        let old = vec![item(vec![source.clone()])];
        let reason = copy_refusal(old, new(source), name);
        assert!(reason.starts_with(expected), "{reason}");
    }
}

#[test]
fn a_copy_from_a_column_added_in_the_same_migration_is_refused() {
    let new = vec![item(vec![data("code", 10).required(), data("sku", 20).required()])];
    let options = AlterOptions::new().fill(
        "item",
        "code",
        FillValue::Backfill(Literal::Text("x".to_owned())),
    );
    let copy = FillValue::CopyFrom { field: "code".to_owned() };
    let error = refusal(vec![item(vec![])], new, &options.fill("item", "sku", copy));
    let reason = "copies a column the table does not hold yet";
    let expected =
        MetaError::InvalidFill { record_type: "item".to_owned(), field: "sku".to_owned(), reason };
    assert_eq!(error, expected);
}
