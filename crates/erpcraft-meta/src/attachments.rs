// SPDX-License-Identifier: AGPL-3.0-only
//! Which record types take attachments, and the trigger that deletes a record's attachment rows
//! with the record (#27).
//!
//! An attachment (`erpcraft-files`) names its record by record type and id, a polymorphic link
//! no foreign key can hold. `erpcraft-db`'s `20261215100000_attachments.sql` stands in for one
//! with two triggers: `attachment_check_record` on the attachment table refuses a row unless its
//! record type's table carries [`ATTACHMENT_DELETE_TRIGGER`], and that trigger, on every table
//! that takes attachments, deletes the attachment rows of the records a statement deleted. The
//! migration created the trigger function and added the trigger to every standalone table there
//! was; every table generated after it gets the trigger from the generator
//! ([`crate::create_tables`] and [`crate::alter_tables`] alike), always, as it gets its row-level
//! security: an option would be one more thing to forget, and `erpcraft-db`'s
//! `tests/attachments.rs` only sees the platform's own record types, not a module's.
//!
//! The generator does not depend on `erpcraft-files`: it only writes SQL that calls the function
//! by name, which the migration created. Generated SQL therefore runs after that migration, and a
//! database built without the migrations (a test's) must create a function of that name first.
//!
//! The trigger's name is the same on every table (Postgres scopes a trigger's name to its table),
//! so renaming a table keeps it as it is, and a dropped table takes it with it.

use crate::ddl::INDENT;
use crate::definition::{RecordKind, RecordType};
use crate::ident::SqlIdent;

/// The record type of attachments themselves: it takes none (an attachment of an attachment
/// would be refused by the check trigger anyway, and nothing deletes it with its row).
pub const ATTACHMENT_RECORD_TYPE: &str = "attachment";

/// The name of the trigger on every table that takes attachments, and of the trigger function it
/// runs, which `erpcraft-db`'s `20261215100000_attachments.sql` creates.
pub const ATTACHMENT_DELETE_TRIGGER: &str = "attachment_delete_with_record";

/// The transition table of the deleted rows: the trigger function reads it by this name.
const DELETED_ROWS: &str = "gone";

impl RecordType {
    /// `true` if records of this type take attachments, so its table carries
    /// [`ATTACHMENT_DELETE_TRIGGER`]: a standalone record type other than
    /// [`ATTACHMENT_RECORD_TYPE`]. A single record type has no id to attach to, and a child
    /// record type's rows are attached through their parent.
    pub fn takes_attachments(&self) -> bool {
        matches!(self.kind, RecordKind::Standalone { .. }) && self.name != ATTACHMENT_RECORD_TYPE
    }
}

/// `CREATE TRIGGER` of [`ATTACHMENT_DELETE_TRIGGER`] on `table`, exactly as
/// `20261215100000_attachments.sql` writes it: after a delete, once per statement, with the
/// deleted rows as [`DELETED_ROWS`].
pub(crate) fn delete_with_record_trigger(table: &SqlIdent) -> String {
    let table = table.quoted();
    format!(
        "CREATE TRIGGER {ATTACHMENT_DELETE_TRIGGER}\n\
         {INDENT}AFTER DELETE ON {table} REFERENCING OLD TABLE AS {DELETED_ROWS}\n\
         {INDENT}FOR EACH STATEMENT EXECUTE FUNCTION {ATTACHMENT_DELETE_TRIGGER}();"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::NamingRule;

    #[test]
    fn the_trigger_is_written_as_the_attachments_migration_writes_it() {
        let table = SqlIdent::new("record type", "currency").unwrap();
        let expected = "CREATE TRIGGER attachment_delete_with_record\n    \
                        AFTER DELETE ON \"currency\" REFERENCING OLD TABLE AS gone\n    \
                        FOR EACH STATEMENT EXECUTE FUNCTION attachment_delete_with_record();";
        assert_eq!(delete_with_record_trigger(&table), expected);
    }

    #[test]
    fn only_standalone_record_types_but_attachment_take_attachments() {
        let standalone = RecordType::standalone("item", "Item", NamingRule::Custom);
        let attachment = RecordType::standalone(ATTACHMENT_RECORD_TYPE, "File", NamingRule::Custom);
        assert!(standalone.takes_attachments());
        assert!(!attachment.takes_attachments());
        assert!(!RecordType::single("settings", "Settings").takes_attachments());
        assert!(!RecordType::child("row", "Row").takes_attachments());
    }
}
