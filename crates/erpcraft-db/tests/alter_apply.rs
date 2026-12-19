// SPDX-License-Identifier: AGPL-3.0-only
//! Each kind of change `erpcraft_meta::alter_tables` generates, applied on Postgres (#75): the old
//! version's tables are created with `create_tables`, given a few rows where the change must cope
//! with them, migrated, and must then hold what the rows should hold and have the same catalogue
//! as `create_tables` of the new version, triggers included. A new record type generated on top
//! of every migration deletes its records' attachments with them (#27). The snapshots of the same
//! kinds of change are in `erpcraft-meta/tests/alter.rs`, and of renames and copy fills (#20) in
//! `erpcraft-meta/tests/alter_renames.rs`. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod catalogue;
mod common;

use erpcraft_meta::{
    AlterOptions, DataLoss, Field, FieldKind, FillValue, Literal, NamingRule, RecordType, Schema,
    alter_tables, create_tables,
};

use catalogue::{Catalogue, MINIMAL_TENANTS, assert_same, record_tables, run};
use common::{TENANT, TestDb};

/// Two rows of the plain `item`, in tenant 1.
const TWO_ITEMS: &str =
    "INSERT INTO item (tenant_id, name, title) VALUES (1, 'a', 'A'), (1, 'b', 'B')";

/// One change: two versions of a schema, the options, rows for the old tables, and a query
/// that must return `true` after the migration.
struct Case {
    old: Vec<RecordType>,
    new: Vec<RecordType>,
    options: AlterOptions,
    rows: &'static str,
    holds: &'static str,
}

impl Case {
    fn new(old: Vec<RecordType>, new: Vec<RecordType>) -> Self {
        Self { old, new, options: AlterOptions::new(), rows: TWO_ITEMS, holds: "SELECT true" }
    }

    fn options(mut self, options: AlterOptions) -> Self {
        self.options = options;
        self
    }

    fn rows(mut self, rows: &'static str) -> Self {
        self.rows = rows;
        self
    }

    fn holds(mut self, query: &'static str) -> Self {
        self.holds = query;
        self
    }

    /// Migrates the old tables with their rows, checks the rows, and compares the catalogue with
    /// a fresh database holding `create_tables` of the new version.
    async fn apply(self) {
        let old = Schema::new(self.old).expect("the old version is accepted");
        let new = Schema::new(self.new).expect("the new version is accepted");
        let migration = alter_tables(&old, &new, &self.options).expect("generate the migration");

        let migrated_db = TestDb::empty().await;
        let old_ddl = create_tables(&old).expect("generate the old tables");
        run(
            &migrated_db.pool,
            format!("{MINIMAL_TENANTS}\nINSERT INTO tenants DEFAULT VALUES;\n{old_ddl}"),
        )
        .await;
        run(&migrated_db.pool, self.rows.to_owned()).await;
        run(&migrated_db.pool, migration).await;
        let holds: bool = sqlx::query_scalar(self.holds)
            .fetch_one(&migrated_db.pool)
            .await
            .expect("run the check on the rows");
        assert!(holds, "the rows do not hold after the migration: {}", self.holds);

        let expected_db = TestDb::empty().await;
        let new_ddl = create_tables(&new).expect("generate the new tables");
        run(&expected_db.pool, format!("{MINIMAL_TENANTS}\n{new_ddl}")).await;
        let tables = record_tables(&expected_db.pool).await;
        assert_eq!(record_tables(&migrated_db.pool).await, tables, "the same tables");
        let migrated = Catalogue::read_with_triggers(&migrated_db.pool, &tables).await;
        let expected = Catalogue::read_with_triggers(&expected_db.pool, &tables).await;
        assert_same(("after the migration", &migrated), ("from create_tables", &expected));

        migrated_db.drop_db().await;
        expected_db.drop_db().await;
    }
}

/// A standalone record type `name` with `fields` after a required `title`.
fn standalone(name: &str, fields: Vec<Field>) -> RecordType {
    let mut all = vec![Field::data("title", "Title").required()];
    all.extend(fields);
    RecordType::standalone(name, "Item", NamingRule::Custom).section(None, all)
}

/// A standalone `item` with `fields` after a required `title`.
fn item(fields: Vec<Field>) -> RecordType {
    standalone("item", fields)
}

/// A child record type `row` with `fields`.
fn row(fields: Vec<Field>) -> RecordType {
    RecordType::child("row", "Row").section(None, fields)
}

fn rows_field() -> Field {
    Field::table("rows", "Rows", "row")
}

fn data(name: &str, length: u16) -> Field {
    Field::new(name, "Data", FieldKind::Data { max_length: length })
}

fn item_field(field: &str) -> (String, String) {
    ("item".to_owned(), field.to_owned())
}

#[tokio::test]
async fn new_record_types_and_child_table() {
    let warehouse = RecordType::standalone("warehouse", "Warehouse", NamingRule::Custom)
        .section(None, vec![Field::link("default_item", "Default Item", "item").unique()]);
    let child = row(vec![Field::int("qty", "Qty").required(), Field::link("item", "Item", "item")]);
    Case::new(vec![item(vec![])], vec![child, item(vec![rows_field()]), warehouse]).apply().await;
}

#[tokio::test]
async fn new_nullable_and_check_and_link_columns() {
    let fields = vec![
        Field::select("kind", "Kind", &["A", "B"]).unique(),
        Field::check("enabled", "Enabled", true),
        Field::link("parent_item", "Parent", "item"),
    ];
    Case::new(vec![item(vec![])], vec![item(fields)])
        .holds("SELECT count(*) = 2 FROM item WHERE enabled AND kind IS NULL")
        .apply()
        .await;
}

#[tokio::test]
async fn new_required_column_filled_by_a_default() {
    Case::new(vec![item(vec![])], vec![item(vec![Field::int("qty", "Qty").required()])])
        .options(AlterOptions::new().fill("item", "qty", FillValue::Default(Literal::Int(1))))
        .holds("SELECT count(*) = 2 FROM item WHERE qty = 1")
        .apply()
        .await;
}

#[tokio::test]
async fn new_required_column_filled_by_a_backfill() {
    let value = FillValue::Backfill(Literal::Text("O'Brien".to_owned()));
    Case::new(vec![item(vec![])], vec![item(vec![data("code", 10).required()])])
        .options(AlterOptions::new().fill("item", "code", value))
        .holds("SELECT count(*) = 2 FROM item WHERE code = 'O''Brien'")
        .apply()
        .await;
}

#[tokio::test]
async fn new_column_of_a_child_record_type() {
    let old = vec![row(vec![Field::int("qty", "Qty")]), item(vec![rows_field()])];
    let new = vec![
        row(vec![Field::int("qty", "Qty"), Field::check("done", "Done", false)]),
        item(vec![rows_field()]),
    ];
    Case::new(old, new)
        .rows(
            "INSERT INTO item (tenant_id, name, title) VALUES (1, 'a', 'A'); \
             INSERT INTO item__rows (tenant_id, parent, idx, qty) \
             SELECT 1, id, 1, 5 FROM item",
        )
        .holds("SELECT count(*) = 1 FROM item__rows WHERE NOT done")
        .apply()
        .await;
}

#[tokio::test]
async fn widened_data_field() {
    Case::new(vec![item(vec![data("code", 3)])], vec![item(vec![data("code", 140)])])
        .rows("INSERT INTO item (tenant_id, name, title, code) VALUES (1, 'a', 'A', 'abc')")
        .holds("SELECT count(*) = 1 FROM item WHERE code = 'abc'")
        .apply()
        .await;
}

#[tokio::test]
async fn narrowed_data_field_cuts_longer_values() {
    let (record_type, field) = item_field("code");
    Case::new(vec![item(vec![data("code", 140)])], vec![item(vec![data("code", 3)])])
        .options(AlterOptions::new().allow(DataLoss::NarrowField { record_type, field }))
        .rows("INSERT INTO item (tenant_id, name, title, code) VALUES (1, 'a', 'A', 'abcdef')")
        .holds("SELECT count(*) = 1 FROM item WHERE code = 'abc'")
        .apply()
        .await;
}

#[tokio::test]
async fn unique_key_added_and_dropped() {
    let old = vec![item(vec![data("code", 10).unique(), Field::int("qty", "Qty")])];
    let new = vec![item(vec![data("code", 10), Field::int("qty", "Qty").unique()])];
    Case::new(old, new)
        .rows(
            "INSERT INTO item (tenant_id, name, title, code, qty) \
             VALUES (1, 'a', 'A', 'x', 1), (1, 'b', 'B', 'y', 2)",
        )
        .apply()
        .await;
}

/// Long names, so the constraint names Postgres chose were shortened: dropping them by the names
/// `erpcraft-meta` works out proves the two shorten the same way.
#[tokio::test]
async fn constraints_with_shortened_names_are_dropped() {
    let table = "a_record_type_with_quite_a_long_name_for_names";
    let long = |unique: bool, options: &[&str]| {
        let mut field = Field::select("a_select_field_with_a_long_name_too", "Long", options);
        field.unique = unique;
        RecordType::standalone(table, "Long", NamingRule::Custom).section(None, vec![field])
    };
    Case::new(vec![long(true, &["A"])], vec![long(false, &["A", "B"])])
        .rows("SELECT 1")
        .apply()
        .await;
}

#[tokio::test]
async fn select_options_changed_in_a_table_and_a_child_table() {
    let kind = |options: &[&str]| Field::select("kind", "Kind", options);
    let old = vec![row(vec![kind(&["A"])]), item(vec![kind(&["A"]), rows_field()])];
    let new = vec![row(vec![kind(&["A", "B"])]), item(vec![kind(&["A", "C"]), rows_field()])];
    Case::new(old, new)
        .rows("INSERT INTO item (tenant_id, name, title, kind) VALUES (1, 'a', 'A', 'A')")
        .apply()
        .await;
}

#[tokio::test]
async fn check_default_changed() {
    let enabled = |default| Field::check("enabled", "Enabled", default);
    Case::new(vec![item(vec![enabled(true)])], vec![item(vec![enabled(false)])])
        .holds("SELECT count(*) = 2 FROM item WHERE enabled")
        .apply()
        .await;
}

#[tokio::test]
async fn field_becomes_required_and_another_optional() {
    let old = vec![item(vec![Field::int("qty", "Qty"), data("code", 10).required()])];
    let new = vec![item(vec![Field::int("qty", "Qty").required(), data("code", 10)])];
    Case::new(old, new)
        .options(AlterOptions::new().fill("item", "qty", FillValue::Backfill(Literal::Int(0))))
        .rows(
            "INSERT INTO item (tenant_id, name, title, code, qty) \
             VALUES (1, 'a', 'A', 'x', NULL), (1, 'b', 'B', 'y', 5)",
        )
        .holds("SELECT count(*) = 1 FROM item WHERE qty = 0")
        .apply()
        .await;
}

#[tokio::test]
async fn dropped_column() {
    let (record_type, field) = item_field("code");
    Case::new(vec![item(vec![data("code", 10).unique()])], vec![item(vec![])])
        .options(AlterOptions::new().allow(DataLoss::DropField { record_type, field }))
        .apply()
        .await;
}

#[tokio::test]
async fn dropped_record_type_with_its_child_table() {
    let other = RecordType::standalone("other", "Other", NamingRule::Custom)
        .section(None, vec![Field::int("n", "N")]);
    let old = vec![row(vec![Field::int("qty", "Qty")]), item(vec![rows_field()]), other.clone()];
    let drop = DataLoss::DropRecordType { record_type: "item".to_owned() };
    Case::new(old, vec![other]).options(AlterOptions::new().allow(drop)).apply().await;
}

#[tokio::test]
async fn changed_field_type() {
    let (record_type, field) = item_field("code");
    let options = AlterOptions::new().allow(DataLoss::ChangeFieldType { record_type, field });
    Case::new(vec![item(vec![data("code", 10)])], vec![item(vec![Field::int("code", "Code")])])
        .options(options)
        .apply()
        .await;
}

/// A standalone `sale` that links to `target`.
fn sale(target: &str) -> RecordType {
    RecordType::standalone("sale", "Sale", NamingRule::Custom)
        .section(None, vec![Field::link("item", "Item", target)])
}

/// A renamed record type and field keep their rows, the child rows and the link from another
/// table, and end with the constraint names a fresh `create_tables` gives the new names.
#[tokio::test]
async fn renamed_record_type_and_field_keep_their_rows() {
    let kind = |options: &[&str]| Field::select("kind", "Kind", options);
    let old_fields = vec![data("code", 10).unique(), kind(&["A"]), rows_field()];
    let new_fields = vec![data("sku", 10).unique(), kind(&["A"]), rows_field()];
    let qty = || row(vec![Field::int("qty", "Qty")]);
    let old = vec![qty(), standalone("item", old_fields), sale("item")];
    let new = vec![qty(), standalone("goods", new_fields), sale("goods")];
    let options = AlterOptions::new()
        .rename_record_type("item", "goods")
        .rename_field("goods", "code", "sku");
    Case::new(old, new)
        .options(options)
        .rows(
            "INSERT INTO item (tenant_id, name, title, code, kind) \
             VALUES (1, 'a', 'A', 'x', 'A'), (1, 'b', 'B', 'y', NULL); \
             INSERT INTO item__rows (tenant_id, parent, idx, qty) \
             SELECT 1, id, 1, 5 FROM item WHERE name = 'a'; \
             INSERT INTO sale (tenant_id, name, item) SELECT 1, 's', id FROM item WHERE name = 'b'",
        )
        .holds(
            "SELECT (SELECT count(*) FROM goods WHERE sku IN ('x', 'y')) = 2 \
               AND (SELECT count(*) FROM goods__rows AS r JOIN goods AS g ON g.id = r.parent \
                    WHERE g.sku = 'x' AND r.qty = 5) = 1 \
               AND (SELECT g.sku FROM sale AS s JOIN goods AS g ON g.id = s.item) = 'y'",
        )
        .apply()
        .await;
}

/// A new required column filled from another column of each row.
#[tokio::test]
async fn new_required_column_filled_by_a_copy() {
    let old = vec![item(vec![data("code", 10).required()])];
    let new = vec![item(vec![data("code", 10).required(), data("sku", 20).required()])];
    let copy = FillValue::CopyFrom { field: "code".to_owned() };
    Case::new(old, new)
        .options(AlterOptions::new().fill("item", "sku", copy))
        .rows(
            "INSERT INTO item (tenant_id, name, title, code) \
             VALUES (1, 'a', 'A', 'x'), (1, 'b', 'B', 'y')",
        )
        .holds("SELECT count(*) = 2 FROM item WHERE sku = code")
        .apply()
        .await;
}

/// Two `widget` records of [`TENANT`], `a` and `b`, each with one attachment row: the check
/// trigger on `attachment` accepts a row only if the record type's table carries the trigger that
/// deletes attachments with their records and the record is there.
fn widgets_with_attachments() -> String {
    format!(
        "INSERT INTO widget (tenant_id, name, title) \
         VALUES ({TENANT}, 'a', 'A'), ({TENANT}, 'b', 'B'); \
         INSERT INTO attachment (tenant_id, name, file_name, file_size, content_type, sha256, \
                                 storage_key, attached_to_record_type, attached_to_id) \
         SELECT {TENANT}, 'file ' || w.name, w.name || '.pdf', 10, 'application/pdf', \
                repeat('a', 64), 'tenants/{TENANT}/sha256/aa/' || repeat('a', 64), 'widget', w.id \
           FROM widget AS w"
    )
}

/// The names of the widgets that still have an attachment row.
async fn widgets_with_attachment_rows(db: &TestDb) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT w.name::text FROM attachment AS a JOIN widget AS w \
             ON w.tenant_id = a.tenant_id AND w.id = a.attached_to_id \
          WHERE a.attached_to_record_type = 'widget' ORDER BY 1",
    )
    .fetch_all(&db.pool)
    .await
    .expect("read the widgets' attachments")
}

/// A new standalone record type, its migration generated from the platform's definitions and
/// applied on top of every migration: its table carries the attachments trigger, so its records
/// take attachments, and deleting a record deletes its attachment rows in the same statement.
#[tokio::test]
async fn a_new_record_types_records_take_their_attachments_with_them() {
    let platform = erpcraft_core::platform_schema().expect("the platform schema is accepted");
    let mut record_types = platform.record_types().to_vec();
    record_types.push(standalone("widget", vec![]));
    let with_widgets = Schema::new(record_types).expect("the schema with widgets is accepted");
    let migration =
        alter_tables(&platform, &with_widgets, &AlterOptions::new()).expect("generate it");

    let db = TestDb::new().await;
    // As the migration runner applies it: the owner must own the table, since the attachment
    // check runs as the owner and reads the table the attachment names.
    let as_owner = format!("BEGIN; SET LOCAL ROLE erpcraft_owner; {migration}; COMMIT;");
    run(&db.pool, as_owner).await;
    run(&db.pool, widgets_with_attachments()).await;
    assert_eq!(widgets_with_attachment_rows(&db).await, ["a", "b"]);
    run(&db.pool, format!("DELETE FROM widget WHERE tenant_id = {TENANT} AND name = 'a'")).await;
    assert_eq!(widgets_with_attachment_rows(&db).await, ["b"]);
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM attachment WHERE attached_to_record_type = 'widget'",
    )
    .fetch_one(&db.pool)
    .await
    .expect("count the widgets' attachments");
    assert_eq!(rows, 1, "the deleted widget's attachment row is gone, not left dangling");
    db.drop_db().await;
}
