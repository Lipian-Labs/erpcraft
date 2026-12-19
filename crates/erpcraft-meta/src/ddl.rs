// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres DDL from a checked schema.
//!
//! Every standalone record type gets a table keyed by `(tenant_id, id)`, with `id` a `BIGINT`
//! identity that never changes; its `name` stays unique per tenant (`UNIQUE (tenant_id, name)`) and
//! may be renamed. Every table field gets a table of its own (`parent__field`) keyed by
//! `(tenant_id, parent, idx)`, where `parent` is the parent's id. Links store the target's id and
//! become composite foreign keys on `(tenant_id, column)` referencing `(tenant_id, id)`, so a
//! record can only link within its own tenant, and a rename changes one row and no link (no key
//! cascades an update: the insert-only ledger points at these ids). Every standalone table's
//! `tenant_id` references [`TENANTS_TABLE`], which `erpcraft-db` creates before any record type, so
//! no record can belong to a tenant that does not exist. A single record type's table has no `id`
//! and no `name`: `tenant_id` alone is its primary key, so a tenant has at most one row. All tables
//! are created first and the link foreign keys added after, so the order of record types and links
//! that point both ways (or at their own table) never matter.
//!
//! Every table, standalone, single and child alike, is followed by its row-level security:
//! enabled, with the policy [`ISOLATION_POLICY`] for every command, so a transaction sees and
//! writes only the rows of the tenant it acts for ([`CURRENT_TENANT_FUNCTION`], which
//! `erpcraft-db` creates), and none when it acts for none. It is not forced, so the tables' owner
//! (migrations, the set-up program) is exempt. A record type added later gets it without anyone
//! remembering.
//!
//! The table of a record type that takes attachments (a standalone one, except attachments
//! themselves) is followed, after its row-level security, by the trigger that deletes a record's
//! attachment rows with the record (`attachments.rs`), for the same reason.

use crate::attachments::delete_with_record_trigger;
use crate::definition::{DEFAULT_DATA_LENGTH, Field, FieldKind, RecordType};
use crate::error::MetaError;
use crate::ident::{SqlIdent, sql_literal};
use crate::schema::Schema;

/// Indentation of the lines inside `CREATE TABLE` and of a statement's continuation lines.
pub(crate) const INDENT: &str = "    ";

/// The type of a record id, and of every column holding one (a child row's parent, a link).
const ID_TYPE: &str = "BIGINT";

/// The table of tenants, keyed by `id`, that every standalone table's `tenant_id` references. It is
/// not a record type (a tenant is not inside a tenant): `erpcraft-db` creates it.
pub const TENANTS_TABLE: &str = "tenants";

/// The SQL function every generated table's row-level security policy compares `tenant_id` with:
/// the tenant the current transaction acts for (the `erpcraft.tenant_id` setting), or NULL when it
/// acts for none, so no row is visible or writable. `erpcraft-db` creates it
/// (`20261227090000_tenant_isolation.sql`) before any table generated after it.
pub const CURRENT_TENANT_FUNCTION: &str = "current_tenant_id";

/// The name of the one row-level security policy on every per-tenant table.
pub const ISOLATION_POLICY: &str = "tenant_isolation";

/// `CREATE TABLE` statements for every record type, then the link foreign keys.
///
/// The output is plain DDL for one migration; the migration runner wraps it in a transaction.
///
/// # Errors
/// [`MetaError`] if a name fails the identifier check again or a child record type is missing;
/// neither can happen for a schema built by [`Schema::new`].
pub fn create_tables(schema: &Schema) -> Result<String, MetaError> {
    let mut statements = Vec::new();
    let mut foreign_keys = Vec::new();
    for record_type in schema.record_types().iter().filter(|record_type| !record_type.is_child()) {
        let table = SqlIdent::new("record type", &record_type.name)?;
        let mut builder = if record_type.is_single() {
            TableBuilder::single(table.clone())
        } else {
            TableBuilder::standalone(table.clone()).attachments_of(record_type)
        };
        builder.add_fields(record_type, &mut foreign_keys)?;
        statements.push(builder.finish());
        for field in record_type.fields() {
            if let FieldKind::Table { child } = &field.kind {
                let field_ident = SqlIdent::new("field", &field.name)?;
                let child_table = SqlIdent::child_table(&table, &field_ident)?;
                let mut builder = TableBuilder::child(child_table, &table);
                builder.add_fields(schema.require(child)?, &mut foreign_keys)?;
                statements.push(builder.finish());
            }
        }
    }
    statements.extend(foreign_keys);
    let mut ddl = statements.join("\n\n");
    ddl.push('\n');
    Ok(ddl)
}

/// The lines of one `CREATE TABLE` statement.
pub(crate) struct TableBuilder {
    pub(crate) table: SqlIdent,
    pub(crate) columns: Vec<String>,
    pub(crate) constraints: Vec<String>,
    /// The table is followed by the trigger that deletes its records' attachments.
    pub(crate) takes_attachments: bool,
}

impl TableBuilder {
    pub(crate) fn standalone(table: SqlIdent) -> Self {
        let columns = vec![
            "\"tenant_id\" BIGINT NOT NULL".to_owned(),
            format!("\"id\" {ID_TYPE} GENERATED ALWAYS AS IDENTITY"),
            format!("\"name\" VARCHAR({DEFAULT_DATA_LENGTH}) NOT NULL"),
            "\"created_at\" TIMESTAMPTZ NOT NULL DEFAULT now()".to_owned(),
            "\"modified_at\" TIMESTAMPTZ NOT NULL DEFAULT now()".to_owned(),
        ];
        let constraints = vec![
            "PRIMARY KEY (\"tenant_id\", \"id\")".to_owned(),
            "UNIQUE (\"tenant_id\", \"name\")".to_owned(),
            format!("FOREIGN KEY (\"tenant_id\") REFERENCES \"{TENANTS_TABLE}\" (\"id\")"),
        ];
        Self { table, columns, constraints, takes_attachments: false }
    }

    /// A single record type's table: one row per tenant, keyed by the tenant alone.
    pub(crate) fn single(table: SqlIdent) -> Self {
        let columns = vec![
            "\"tenant_id\" BIGINT NOT NULL".to_owned(),
            "\"created_at\" TIMESTAMPTZ NOT NULL DEFAULT now()".to_owned(),
            "\"modified_at\" TIMESTAMPTZ NOT NULL DEFAULT now()".to_owned(),
        ];
        let constraints = vec![
            "PRIMARY KEY (\"tenant_id\")".to_owned(),
            format!("FOREIGN KEY (\"tenant_id\") REFERENCES \"{TENANTS_TABLE}\" (\"id\")"),
        ];
        Self { table, columns, constraints, takes_attachments: false }
    }

    pub(crate) fn child(table: SqlIdent, parent: &SqlIdent) -> Self {
        let columns = vec![
            "\"tenant_id\" BIGINT NOT NULL".to_owned(),
            format!("\"parent\" {ID_TYPE} NOT NULL"),
            "\"idx\" INTEGER NOT NULL CHECK (\"idx\" > 0)".to_owned(),
        ];
        let constraints = vec![
            "PRIMARY KEY (\"tenant_id\", \"parent\", \"idx\")".to_owned(),
            format!(
                "FOREIGN KEY (\"tenant_id\", \"parent\") REFERENCES {} (\"tenant_id\", \"id\") \
                 ON DELETE CASCADE",
                parent.quoted()
            ),
        ];
        Self { table, columns, constraints, takes_attachments: false }
    }

    /// Follows a standalone table with the trigger that deletes its records' attachments when
    /// `record_type` takes attachments ([`RecordType::takes_attachments`]).
    #[must_use]
    pub(crate) fn attachments_of(mut self, record_type: &RecordType) -> Self {
        self.takes_attachments = record_type.takes_attachments();
        self
    }

    pub(crate) fn add_fields(
        &mut self,
        record_type: &RecordType,
        foreign_keys: &mut Vec<String>,
    ) -> Result<(), MetaError> {
        for field in record_type.fields() {
            self.add_field(field, foreign_keys)?;
        }
        Ok(())
    }

    pub(crate) fn add_field(
        &mut self,
        field: &Field,
        foreign_keys: &mut Vec<String>,
    ) -> Result<(), MetaError> {
        let Some(sql_type) = column_type(&field.kind) else {
            return Ok(());
        };
        let column = SqlIdent::new("field", &field.name)?.quoted();
        let mut definition = format!("{column} {sql_type}");
        if let FieldKind::Check { default } = field.kind {
            definition.push_str(&format!(" NOT NULL DEFAULT {default}"));
        } else if field.required {
            definition.push_str(" NOT NULL");
        }
        self.columns.push(definition);
        if field.unique {
            self.constraints.push(format!("UNIQUE (\"tenant_id\", {column})"));
        }
        match &field.kind {
            FieldKind::Select { options } => {
                let values: Vec<String> =
                    options.iter().map(|option| sql_literal(option)).collect();
                self.constraints.push(format!("CHECK ({column} IN ({}))", values.join(", ")));
            }
            FieldKind::Link { target } => {
                let target = SqlIdent::new("record type", target)?.quoted();
                foreign_keys.push(format!(
                    "ALTER TABLE {} ADD FOREIGN KEY (\"tenant_id\", {column})\n{INDENT}REFERENCES \
                     {target} (\"tenant_id\", \"id\");",
                    self.table.quoted()
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// The `CREATE TABLE` statement, then the table's row-level security: enabled, with the one
    /// policy that lets a transaction see and write only its own tenant's rows
    /// ([`tenant_isolation`]), then, for a table that takes attachments, the trigger that deletes
    /// them with their records.
    pub(crate) fn finish(self) -> String {
        let attachments = self.takes_attachments.then(|| delete_with_record_trigger(&self.table));
        let table = self.table.quoted();
        let lines: Vec<String> = self
            .columns
            .into_iter()
            .chain(self.constraints)
            .map(|line| format!("{INDENT}{line}"))
            .collect();
        let create = format!("CREATE TABLE {table} (\n{}\n);", lines.join(",\n"));
        let statements: Vec<String> =
            [create, tenant_isolation(&table)].into_iter().chain(attachments).collect();
        statements.join("\n\n")
    }
}

/// Row-level security for a per-tenant table, `table` already quoted: enabled (not forced, so
/// the tables' owner keeps working across tenants), and [`ISOLATION_POLICY`] for every command,
/// comparing `tenant_id` with [`CURRENT_TENANT_FUNCTION`].
fn tenant_isolation(table: &str) -> String {
    let check = format!("(\"tenant_id\" = {CURRENT_TENANT_FUNCTION}())");
    let enable = format!("ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;");
    let policy = format!("CREATE POLICY \"{ISOLATION_POLICY}\" ON {table}");
    format!("{enable}\n\n{policy}\n{INDENT}USING {check}\n{INDENT}WITH CHECK {check};")
}

/// The Postgres type of a field's column; `None` for a table field, which has no column.
pub(crate) fn column_type(kind: &FieldKind) -> Option<String> {
    match kind {
        FieldKind::Data { max_length } => Some(format!("VARCHAR({max_length})")),
        FieldKind::Text => Some("TEXT".to_owned()),
        FieldKind::Select { .. } => Some(format!("VARCHAR({DEFAULT_DATA_LENGTH})")),
        // A link holds the target's id, never its name, so renaming the target changes no link.
        FieldKind::Link { .. } => Some(ID_TYPE.to_owned()),
        // Money is integer minor units of the record's currency: never NUMERIC or float here.
        FieldKind::Int | FieldKind::Currency { .. } => Some("BIGINT".to_owned()),
        FieldKind::Date => Some("DATE".to_owned()),
        FieldKind::Check { .. } => Some("BOOLEAN".to_owned()),
        FieldKind::Table { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::NamingRule;

    #[test]
    fn single_record_type_table() {
        let uom = RecordType::standalone(
            "uom",
            "UOM",
            NamingRule::Field { field: "uom_name".to_owned() },
        )
        .section(
            None,
            vec![
                Field::data("uom_name", "UOM Name").required().unique(),
                Field::check("enabled", "Enabled", true),
                Field::select("kind", "Kind", &["Each", "Rock 'n' Roll"]),
            ],
        );
        let ddl = create_tables(&Schema::new(vec![uom]).unwrap()).unwrap();
        let expected = r#"CREATE TABLE "uom" (
    "tenant_id" BIGINT NOT NULL,
    "id" BIGINT GENERATED ALWAYS AS IDENTITY,
    "name" VARCHAR(140) NOT NULL,
    "created_at" TIMESTAMPTZ NOT NULL DEFAULT now(),
    "modified_at" TIMESTAMPTZ NOT NULL DEFAULT now(),
    "uom_name" VARCHAR(140) NOT NULL,
    "enabled" BOOLEAN NOT NULL DEFAULT true,
    "kind" VARCHAR(140),
    PRIMARY KEY ("tenant_id", "id"),
    UNIQUE ("tenant_id", "name"),
    FOREIGN KEY ("tenant_id") REFERENCES "tenants" ("id"),
    UNIQUE ("tenant_id", "uom_name"),
    CHECK ("kind" IN ('Each', 'Rock ''n'' Roll'))
);

ALTER TABLE "uom" ENABLE ROW LEVEL SECURITY;

CREATE POLICY "tenant_isolation" ON "uom"
    USING ("tenant_id" = current_tenant_id())
    WITH CHECK ("tenant_id" = current_tenant_id());

CREATE TRIGGER attachment_delete_with_record
    AFTER DELETE ON "uom" REFERENCING OLD TABLE AS gone
    FOR EACH STATEMENT EXECUTE FUNCTION attachment_delete_with_record();
"#;
        assert_eq!(ddl, expected);
    }

    #[test]
    fn money_is_bigint() {
        assert_eq!(
            column_type(&FieldKind::Currency { currency_field: "c".to_owned() }).as_deref(),
            Some("BIGINT")
        );
    }

    #[test]
    fn self_link_becomes_foreign_key_after_the_table() {
        let node = RecordType::standalone("node", "Node", NamingRule::Custom)
            .section(None, vec![Field::link("parent_node", "Parent", "node")]);
        let ddl = create_tables(&Schema::new(vec![node]).unwrap()).unwrap();
        let table_end = ddl.find(");").unwrap();
        let foreign_key = ddl
            .find(
                "ALTER TABLE \"node\" ADD FOREIGN KEY (\"tenant_id\", \"parent_node\")\n    \
                 REFERENCES \"node\" (\"tenant_id\", \"id\");",
            )
            .unwrap();
        assert!(foreign_key > table_end);
    }

    #[test]
    fn link_column_holds_the_target_id() {
        assert_eq!(
            column_type(&FieldKind::Link { target: "company".to_owned() }).as_deref(),
            Some("BIGINT")
        );
    }

    #[test]
    fn child_rows_reference_the_parent_id_and_go_with_it() {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("qty", "Qty")]);
        let order = RecordType::standalone("order", "Order", NamingRule::Custom)
            .section(None, vec![Field::table("rows", "Rows", "row")]);
        let ddl = create_tables(&Schema::new(vec![row, order]).unwrap()).unwrap();
        let expected = r#"CREATE TABLE "order__rows" (
    "tenant_id" BIGINT NOT NULL,
    "parent" BIGINT NOT NULL,
    "idx" INTEGER NOT NULL CHECK ("idx" > 0),
    "qty" BIGINT,
    PRIMARY KEY ("tenant_id", "parent", "idx"),
    FOREIGN KEY ("tenant_id", "parent") REFERENCES "order" ("tenant_id", "id") ON DELETE CASCADE
);

ALTER TABLE "order__rows" ENABLE ROW LEVEL SECURITY;

CREATE POLICY "tenant_isolation" ON "order__rows"
    USING ("tenant_id" = current_tenant_id())
    WITH CHECK ("tenant_id" = current_tenant_id());
"#;
        assert!(ddl.ends_with(expected), "{ddl}");
    }

    #[test]
    fn every_table_gets_its_tenant_policy_right_after_it() {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("qty", "Qty")]);
        let rows = Field::table("rows", "Rows", "row");
        let next = Field::link("next", "Next", "order");
        let order = RecordType::standalone("order", "Order", NamingRule::Custom)
            .section(None, vec![rows, next]);
        let settings = RecordType::single("settings", "Settings")
            .section(None, vec![Field::text("note", "Note")]);
        let ddl = create_tables(&Schema::new(vec![row, order, settings]).unwrap()).unwrap();
        let statements: Vec<&str> = ddl.split("\n\n").collect();
        let creates: Vec<usize> = statements
            .iter()
            .enumerate()
            .filter(|(_, statement)| statement.starts_with("CREATE TABLE"))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(creates.len(), 3, "{ddl}");
        for at in creates {
            let table = statements[at].split(' ').nth(2).unwrap();
            let enable = format!("ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;");
            let policy = format!("CREATE POLICY \"{ISOLATION_POLICY}\" ON {table}\n");
            assert_eq!(statements[at + 1], enable);
            assert!(statements[at + 2].starts_with(&policy), "{ddl}");
        }
        assert!(statements.last().unwrap().starts_with("ALTER TABLE \"order\" ADD FOREIGN KEY"));
    }

    #[test]
    fn only_a_table_that_takes_attachments_gets_the_trigger_right_after_its_policy() {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("qty", "Qty")]);
        let order = RecordType::standalone("order", "Order", NamingRule::Custom)
            .section(None, vec![Field::table("rows", "Rows", "row")]);
        let settings = RecordType::single("settings", "Settings")
            .section(None, vec![Field::text("note", "Note")]);
        let attachment = RecordType::standalone("attachment", "Attachment", NamingRule::Custom)
            .section(None, vec![Field::text("note", "Note")]);
        let schema = Schema::new(vec![row, order, settings, attachment]).unwrap();
        let ddl = create_tables(&schema).unwrap();
        let statements: Vec<&str> = ddl.split("\n\n").collect();
        let triggers: Vec<usize> = statements
            .iter()
            .enumerate()
            .filter(|(_, statement)| statement.starts_with("CREATE TRIGGER"))
            .map(|(at, _)| at)
            .collect();
        let order_table = SqlIdent::new("record type", "order").unwrap();
        assert_eq!(triggers.len(), 1, "{ddl}");
        assert_eq!(statements[triggers[0]], delete_with_record_trigger(&order_table));
        let policy = "CREATE POLICY \"tenant_isolation\" ON \"order\"\n";
        assert!(statements[triggers[0] - 1].starts_with(policy), "{ddl}");
    }
}
