// SPDX-License-Identifier: AGPL-3.0-only
//! What the generic operations may do to a record type, and how a new record gets its name.
//!
//! Most record types need nothing here: every field is in the definition and the database
//! takes any row the definition allows. Some platform record types do not, and for them the
//! generic operation would write a half-made or unsafe row, so it is refused with
//! [`RecordError::NotAllowedHere`] (the migrations named are `erpcraft-db`'s):
//!
//! - **Currency** and **Country**: every tenant has ISO's whole list, made by the database; the
//!   application role may not insert or delete them, and may change only the names, the symbol,
//!   the formats and the enabled flag (`20261211100000_currencies.sql`,
//!   `20261214090000_countries.sql`). Create and delete are refused, and the ISO fields (a
//!   currency's code, numeric code and minor units, a country's code) are fixed.
//! - **User**: created, changed and disabled through `erpcraft-auth`, which normalises the email,
//!   checks the language and time zone, and revokes every session of a disabled user
//!   (`20261213100000_users_and_sign_in.sql`). A generic write would skip all three, so create,
//!   replace and update are refused; read, list and delete are generic.
//! - **Attachment**: added and removed only through `erpcraft-files`, which checks and stores the
//!   content its read-only fields describe (`20261215100000_attachments.sql`), asks for Write on
//!   the record it is attached to before a delete, and sweeps the stored content after. Create,
//!   replace, update and delete are refused; read and list are generic.
//! - **User Permission** and **Permission Rule**: named by the server with a random value
//!   (their definitions say so: Frappe names them by a random hash), here a UUID from Postgres.
//!
//! Generic refusals, for any record type: create, delete and list of a single record type (its
//! one record always exists), a key that does not fit the record type's kind, and create for a
//! record type named by its own module's code (`NamingRule::Custom`), or whose required fields
//! are all ERPCraft's to set (a required read-only field).
//!
//! A record type named by a numbering series (`NamingRule::Series`) is created generically: its
//! name is taken from the series' counter in the create's own transaction (`store::series`), the
//! date tokens filled from today in the tenant's time zone, `ABBR` from the company the record's
//! `company` link names, and `{field}` tokens from the checked body.

use erpcraft_meta::{FieldKind, NamingRule, RecordKind};

use crate::error::RecordError;
use crate::scope::Key;
use crate::shape::Shape;

/// The operations a policy can refuse; reading is never refused here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    /// Create a record.
    Create,
    /// Replace or update a record.
    Change,
    /// Delete a record.
    Delete,
    /// List records.
    List,
}

/// How a new record is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Naming<'s> {
    /// By the value of a field, known from the body.
    Field,
    /// By the database, with a random UUID.
    Random,
    /// By this numbering series pattern and the next number of its counter.
    Series(&'s str),
    /// Not at all: a single record type's record has no name.
    None,
}

/// What one platform record type's generic operations may not do.
struct Policy {
    record_type: &'static str,
    create: Option<&'static str>,
    change: Option<&'static str>,
    delete: Option<&'static str>,
    fixed: &'static [&'static str],
    random_name: bool,
}

const ISO_CURRENCIES: &str =
    "Currencies are ISO 4217's: every tenant has all of them, and none can be added or removed.";
const ISO_COUNTRIES: &str =
    "Countries are ISO 3166-1's: every tenant has all of them, and none can be added or removed.";
const USERS: &str = "Users are created and changed through user administration, which checks the \
     email and signs a disabled user out everywhere.";
const ATTACHMENTS: &str =
    "Attachments are added and removed through file upload, never through the record API.";
const SINGLE: &str = "A single record type has one record per tenant, which always exists: read it \
     and replace it.";
const KEY_ON_SINGLE: &str = "A single record type's record is addressed without a name or an id.";
const NO_KEY: &str = "This record type's records are addressed by name or by id.";
const CUSTOM: &str = "This record type's records are named by its own module, so they cannot be \
     created through the record API.";
const READ_ONLY: &str = "This record type has required fields only ERPCraft sets, so its records \
     cannot be created through the record API.";

/// The platform record types the generic operations treat apart (see the module documentation).
const PLATFORM: [Policy; 6] = [
    Policy {
        record_type: "currency",
        create: Some(ISO_CURRENCIES),
        change: None,
        delete: Some(ISO_CURRENCIES),
        fixed: &["code", "numeric_code", "minor_units"],
        random_name: false,
    },
    Policy {
        record_type: "country",
        create: Some(ISO_COUNTRIES),
        change: None,
        delete: Some(ISO_COUNTRIES),
        fixed: &["code"],
        random_name: false,
    },
    Policy {
        record_type: "user",
        create: Some(USERS),
        change: Some(USERS),
        delete: None,
        fixed: &[],
        random_name: false,
    },
    Policy {
        record_type: "attachment",
        create: Some(ATTACHMENTS),
        change: Some(ATTACHMENTS),
        delete: Some(ATTACHMENTS),
        fixed: &[],
        random_name: false,
    },
    Policy {
        record_type: "user_permission",
        create: None,
        change: None,
        delete: None,
        fixed: &[],
        random_name: true,
    },
    Policy {
        record_type: "permission_rule",
        create: None,
        change: None,
        delete: None,
        fixed: &[],
        random_name: true,
    },
];

fn policy_of(record_type: &str) -> Option<&'static Policy> {
    PLATFORM.iter().find(|policy| policy.record_type == record_type)
}

/// Refuses `operation` on `shape`'s record type when it may not be done generically.
///
/// # Errors
/// [`RecordError::NotAllowedHere`] saying why.
pub(crate) fn check_allowed(shape: &Shape<'_>, operation: Operation) -> Result<(), RecordError> {
    if shape.is_single() && operation != Operation::Change {
        return Err(RecordError::NotAllowedHere(SINGLE));
    }
    let policy = policy_of(shape.name());
    let refusal = policy.and_then(|policy| match operation {
        Operation::Create => policy.create,
        Operation::Change => policy.change,
        Operation::Delete => policy.delete,
        Operation::List => None,
    });
    if let Some(reason) = refusal {
        return Err(RecordError::NotAllowedHere(reason));
    }
    if operation == Operation::Create {
        naming(shape)?;
        let unsettable = shape.record_type.fields().any(|field| {
            field.read_only && field.required && !matches!(field.kind, FieldKind::Check { .. })
        });
        if unsettable {
            return Err(RecordError::NotAllowedHere(READ_ONLY));
        }
    }
    Ok(())
}

/// Refuses a key that does not fit the record type's kind.
///
/// # Errors
/// [`RecordError::NotAllowedHere`] saying why.
pub(crate) fn check_key(shape: &Shape<'_>, key: Key<'_>) -> Result<(), RecordError> {
    match (shape.is_single(), key) {
        (true, Key::Single) | (false, Key::Name(_) | Key::Id(_)) => Ok(()),
        (true, _) => Err(RecordError::NotAllowedHere(KEY_ON_SINGLE)),
        (false, Key::Single) => Err(RecordError::NotAllowedHere(NO_KEY)),
    }
}

/// How a new record of `shape`'s record type is named.
///
/// # Errors
/// [`RecordError::NotAllowedHere`] for a custom rule this crate does not know how to follow.
pub(crate) fn naming<'s>(shape: &Shape<'s>) -> Result<Naming<'s>, RecordError> {
    match &shape.record_type.kind {
        RecordKind::Single | RecordKind::Child => Ok(Naming::None),
        RecordKind::Standalone { naming: NamingRule::Field { .. } } => Ok(Naming::Field),
        RecordKind::Standalone { naming: NamingRule::Series { prefix } } => {
            Ok(Naming::Series(prefix))
        }
        RecordKind::Standalone { naming: NamingRule::Custom } => {
            if policy_of(shape.name()).is_some_and(|policy| policy.random_name) {
                Ok(Naming::Random)
            } else {
                Err(RecordError::NotAllowedHere(CUSTOM))
            }
        }
    }
}

/// The fields of `shape`'s record type that keep their stored value forever.
pub(crate) fn fixed_fields(shape: &Shape<'_>) -> &'static [&'static str] {
    match policy_of(shape.name()) {
        Some(policy) => policy.fixed,
        None => &[],
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_core::platform_schema;
    use erpcraft_meta::Schema;

    use super::*;
    use crate::shape::tests::{sample_schema, series_schema};

    fn refused(schema: &Schema, record_type: &str, operation: Operation) -> bool {
        let shape = Shape::of(schema, record_type).unwrap();
        matches!(check_allowed(&shape, operation), Err(RecordError::NotAllowedHere(_)))
    }

    #[test]
    fn platform_record_types_refuse_what_their_tables_or_crates_do_not_allow() {
        let schema = platform_schema().unwrap();
        for (record_type, operation) in [
            ("currency", Operation::Create),
            ("currency", Operation::Delete),
            ("country", Operation::Create),
            ("country", Operation::Delete),
            ("user", Operation::Create),
            ("user", Operation::Change),
            ("attachment", Operation::Create),
            ("attachment", Operation::Change),
            ("attachment", Operation::Delete),
            ("tenant_settings", Operation::Create),
            ("tenant_settings", Operation::Delete),
            ("tenant_settings", Operation::List),
        ] {
            assert!(refused(&schema, record_type, operation), "{record_type} {operation:?}");
        }
    }

    #[test]
    fn the_other_operations_are_generic() {
        let schema = platform_schema().unwrap();
        for (record_type, operation) in [
            ("company", Operation::Create),
            ("company", Operation::Delete),
            ("role", Operation::Create),
            ("user_permission", Operation::Create),
            ("permission_rule", Operation::Create),
            ("currency", Operation::Change),
            ("user", Operation::Delete),
            ("attachment", Operation::List),
            ("tenant_settings", Operation::Change),
        ] {
            assert!(!refused(&schema, record_type, operation), "{record_type} {operation:?}");
        }
    }

    #[test]
    fn naming_follows_the_rule_or_refuses() {
        let platform = platform_schema().unwrap();
        fn naming_of<'s>(schema: &'s Schema, name: &str) -> Result<Naming<'s>, RecordError> {
            naming(&Shape::of(schema, name).unwrap())
        }
        assert_eq!(naming_of(&platform, "company").unwrap(), Naming::Field);
        assert_eq!(naming_of(&platform, "permission_rule").unwrap(), Naming::Random);
        assert_eq!(naming_of(&platform, "tenant_settings").unwrap(), Naming::None);
        let sample = sample_schema();
        assert!(matches!(naming_of(&sample, "order"), Err(RecordError::NotAllowedHere(_))));
        let series = series_schema();
        assert_eq!(
            naming_of(&series, "voucher").unwrap(),
            Naming::Series("ABBR.-.{code}.-.{line}.-.{due}.-.####")
        );
        assert!(!refused(&series, "voucher", Operation::Create));
    }

    #[test]
    fn keys_fit_the_kind() {
        let schema = platform_schema().unwrap();
        let company = Shape::of(&schema, "company").unwrap();
        let settings = Shape::of(&schema, "tenant_settings").unwrap();
        assert!(check_key(&company, Key::Id(1)).is_ok());
        assert!(check_key(&company, Key::Single).is_err());
        assert!(check_key(&settings, Key::Single).is_ok());
        assert!(check_key(&settings, Key::Name("x")).is_err());
    }
}
