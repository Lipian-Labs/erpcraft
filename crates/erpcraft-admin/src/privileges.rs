// SPDX-License-Identifier: AGPL-3.0-only
//! What the connecting role may do, read once from the catalogue and checked against what each
//! command needs, so a role short of a privilege is told which one and how to grant it before
//! anything runs.
//!
//! The migrations need the migration runner (`erpcraft-db`'s
//! `migrations/20261210100000_ledger_roles.sql`): a superuser, or a role that owns the database
//! and its schema, holds `erpcraft_owner` WITH SET TRUE (granted by a superuser, who creates that
//! role first), and has CREATEROLE while `erpcraft_app` does not exist yet. Tenants and users are
//! written as `erpcraft_owner`, the role that owns their tables, so those commands need only to
//! be able to act as it. The migrations check all of this again themselves.

use sqlx::{FromRow, PgConnection};
use thiserror::Error;

use crate::error::AdminError;

/// What the connecting role holds.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Runner {
    /// The role's name.
    pub role: String,
    /// SUPERUSER.
    pub superuser: bool,
    /// CREATEROLE.
    pub create_role: bool,
    /// `erpcraft_owner` exists in the cluster.
    pub owner_exists: bool,
    /// `erpcraft_app` exists in the cluster.
    pub app_exists: bool,
    /// The role may `SET ROLE erpcraft_owner`.
    pub can_act_as_owner: bool,
    /// The role has the privileges of the database's owner.
    pub owns_database: bool,
    /// The role has the privileges of the owner of the schema the migrations run in.
    pub owns_schema: bool,
    /// That schema (the first of the search path that exists), if any.
    pub schema: Option<String>,
}

/// Reads the role's attributes and memberships. `pg_has_role(..., 'SET')` needs Postgres 16 or
/// later, as the roles migration's `WITH SET TRUE` does.
const READ_RUNNER: &str = "\
SELECT r.rolname::text AS role, r.rolsuper AS superuser, r.rolcreaterole AS create_role, \
       o.oid IS NOT NULL AS owner_exists, a.oid IS NOT NULL AS app_exists, \
       coalesce(pg_has_role(r.oid, o.oid, 'SET'), false) AS can_act_as_owner, \
       pg_has_role(r.oid, d.datdba, 'USAGE') AS owns_database, \
       coalesce(pg_has_role(r.oid, n.nspowner, 'USAGE'), false) AS owns_schema, \
       current_schema()::text AS schema \
  FROM pg_roles AS r \
  JOIN pg_database AS d ON d.datname = current_database() \
  LEFT JOIN pg_roles AS o ON o.rolname = 'erpcraft_owner' \
  LEFT JOIN pg_roles AS a ON a.rolname = 'erpcraft_app' \
  LEFT JOIN pg_namespace AS n ON n.nspname = current_schema() \
 WHERE r.rolname = current_user";

/// A privilege the connecting role lacks, with what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MissingPrivilege {
    /// The owner role does not exist yet.
    #[error(
        "role erpcraft_owner does not exist in this cluster: run `erpcraft-admin migrate` first"
    )]
    OwnerRoleMissing,
    /// The role cannot act as the owner role.
    #[error(
        "role {0} cannot act as erpcraft_owner. As a superuser: CREATE ROLE erpcraft_owner \
         NOLOGIN (if it does not exist yet); GRANT erpcraft_owner TO {0} WITH INHERIT FALSE, SET \
         TRUE; or connect as a superuser"
    )]
    CannotActAsOwner(String),
    /// The role would have to create `erpcraft_app` and cannot.
    #[error(
        "role erpcraft_app does not exist and role {0} cannot create it: as a superuser, CREATE \
         ROLE erpcraft_app NOLOGIN, or give {0} CREATEROLE for the first migration"
    )]
    CannotCreateRoles(String),
    /// The role does not own the database.
    #[error("role {0} does not own this database: ALTER DATABASE ... OWNER TO {0} as a superuser")]
    NotDatabaseOwner(String),
    /// The role does not own the schema the migrations run in.
    #[error(
        "role {role} does not own the schema {schema:?} the migrations run in: ALTER SCHEMA ... \
         OWNER TO {role} as a superuser, or put a schema it owns first in its search path"
    )]
    NotSchemaOwner {
        /// The role.
        role: String,
        /// The schema, or nothing when no schema of the search path exists.
        schema: Option<String>,
    },
}

impl Runner {
    /// Reads what the role on `conn` holds.
    ///
    /// # Errors
    /// [`AdminError::Database`].
    pub async fn read(conn: &mut PgConnection) -> Result<Self, AdminError> {
        sqlx::query_as(READ_RUNNER)
            .fetch_one(conn)
            .await
            .map_err(AdminError::database("reading the connecting role's privileges"))
    }

    /// Whether the role may run the migrations.
    ///
    /// # Errors
    /// The first privilege missing.
    pub fn check_can_migrate(&self) -> Result<(), MissingPrivilege> {
        if self.superuser {
            return Ok(());
        }
        if !self.owns_database {
            return Err(MissingPrivilege::NotDatabaseOwner(self.role.clone()));
        }
        if !self.owns_schema {
            let (role, schema) = (self.role.clone(), self.schema.clone());
            return Err(MissingPrivilege::NotSchemaOwner { role, schema });
        }
        if !self.can_act_as_owner {
            return Err(MissingPrivilege::CannotActAsOwner(self.role.clone()));
        }
        if !self.app_exists && !self.create_role {
            return Err(MissingPrivilege::CannotCreateRoles(self.role.clone()));
        }
        Ok(())
    }

    /// Whether the role may create tenants and users (as `erpcraft_owner`).
    ///
    /// # Errors
    /// The first privilege missing.
    pub fn check_can_set_up(&self) -> Result<(), MissingPrivilege> {
        if !self.owner_exists {
            return Err(MissingPrivilege::OwnerRoleMissing);
        }
        if !self.superuser && !self.can_act_as_owner {
            return Err(MissingPrivilege::CannotActAsOwner(self.role.clone()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A role that owns the database and schema and holds the owner role WITH SET.
    fn runner() -> Runner {
        Runner {
            role: "erp_runner".to_owned(),
            superuser: false,
            create_role: false,
            owner_exists: true,
            app_exists: true,
            can_act_as_owner: true,
            owns_database: true,
            owns_schema: true,
            schema: Some("public".to_owned()),
        }
    }

    fn plain() -> Runner {
        Runner { can_act_as_owner: false, owns_database: false, owns_schema: false, ..runner() }
    }

    #[test]
    fn a_superuser_may_do_everything() {
        let superuser =
            Runner { superuser: true, owner_exists: false, app_exists: false, ..plain() };
        assert_eq!(superuser.check_can_migrate(), Ok(()));
        let migrated = Runner { owner_exists: true, ..superuser };
        assert_eq!(migrated.check_can_set_up(), Ok(()));
    }

    #[test]
    fn the_least_runner_may_migrate_and_set_up() {
        assert_eq!(runner().check_can_migrate(), Ok(()));
        assert_eq!(runner().check_can_set_up(), Ok(()));
    }

    #[test]
    fn a_plain_role_is_told_what_it_lacks_first() {
        let role = "erp_runner".to_owned();
        assert_eq!(
            plain().check_can_migrate(),
            Err(MissingPrivilege::NotDatabaseOwner(role.clone()))
        );
        let no_schema = Runner { owns_schema: false, ..runner() };
        let schema = Some("public".to_owned());
        let expected = MissingPrivilege::NotSchemaOwner { role: role.clone(), schema };
        assert_eq!(no_schema.check_can_migrate(), Err(expected));
        assert_eq!(plain().check_can_set_up(), Err(MissingPrivilege::CannotActAsOwner(role)));
    }

    #[test]
    fn a_missing_application_role_needs_createrole() {
        let first_run = Runner { app_exists: false, ..runner() };
        let expected = MissingPrivilege::CannotCreateRoles("erp_runner".to_owned());
        assert_eq!(first_run.check_can_migrate(), Err(expected));
        assert_eq!(Runner { create_role: true, ..first_run }.check_can_migrate(), Ok(()));
    }

    #[test]
    fn tenants_need_the_migrated_owner_role() {
        let unmigrated = Runner { owner_exists: false, can_act_as_owner: false, ..runner() };
        assert_eq!(unmigrated.check_can_set_up(), Err(MissingPrivilege::OwnerRoleMissing));
    }

    #[test]
    fn the_message_says_how_to_grant_the_owner_role() {
        let message = MissingPrivilege::CannotActAsOwner("erp_runner".to_owned()).to_string();
        assert!(
            message.contains("GRANT erpcraft_owner TO erp_runner WITH INHERIT FALSE, SET TRUE")
        );
    }
}
