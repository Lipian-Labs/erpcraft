// SPDX-License-Identifier: AGPL-3.0-only
//! Which records a reader may read now, decided for many audit rows at once: the per-row check of
//! a user's activity (`activity.rs`), whose rows name records of every record type.
//!
//! - The decision is the one [`crate::history`] and [`crate::single_history`] make for one
//!   record, so a row is shown exactly when the reader could read that record's history: read on
//!   the stored record by id (`erpcraft_permissions::authorize` with `Subject::Stored`), or for a
//!   single record type read on its record's link values, loaded by the tenant (`Subject::New`).
//!   Here the reader's [`Policy`] is loaded once per record type (`load_policy`, the three queries
//!   `authorize` makes first) and the records' facts once per record type and batch
//!   (`load_stored_facts`, one query), then [`Policy::decide`] answers each in memory, as
//!   `authorize` would.
//! - **A record that is gone** (deleted since the row was written) has no facts and is refused,
//!   as `history` refuses the history of a deleted record: reading that needs a permission of its
//!   own (#26). So is a record type the schema no longer has (renamed or removed), and a row of a
//!   single record type that does not carry the tenant's id.
//! - Each record is decided once per request, however many of its rows the scan meets, and each
//!   record type's policy is loaded once per request, a record type the schema lacks included;
//!   only the facts of records not decided yet are loaded batch by batch.

use std::collections::{BTreeMap, BTreeSet};

use erpcraft_auth::Principal;
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{PermissionError, Policy, load_policy, load_stored_facts};
use sqlx::PgConnection;

use crate::error::AuditLogError;
use crate::single::single_facts;

/// A record an audit row is about: its record type, by name, and its id.
pub(crate) type RowRecord = (String, i64);

/// The read decisions of one reader for one request.
pub(crate) struct Sight<'s> {
    schema: &'s Schema,
    principal: Principal,
    decided: BTreeMap<RowRecord, bool>,
    /// The reader's policy per record type, `None` for one the schema lacks.
    policies: BTreeMap<String, Option<Policy<'s>>>,
}

impl<'s> Sight<'s> {
    /// No decision made yet, for `principal` over `schema`.
    pub(crate) fn new(schema: &'s Schema, principal: Principal) -> Self {
        Self { schema, principal, decided: BTreeMap::new(), policies: BTreeMap::new() }
    }

    /// Whether the reader may read each of `records` now, in their order; the records not
    /// decided yet are decided with one policy and one query of facts per record type.
    ///
    /// # Errors
    /// [`AuditLogError::Permission`] or [`AuditLogError::Database`] for a check that failed (a
    /// refusal is `false`, not an error).
    pub(crate) async fn decide(
        &mut self,
        conn: &mut PgConnection,
        records: &[RowRecord],
    ) -> Result<Vec<bool>, AuditLogError> {
        let mut pending: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
        for record in records {
            if !self.decided.contains_key(record) {
                pending.entry(record.0.as_str()).or_default().insert(record.1);
            }
        }
        for (record_type, ids) in pending {
            let ids: Vec<i64> = ids.into_iter().collect();
            let allowed = self.readable(conn, (record_type, &ids)).await?;
            for id in ids {
                self.decided.insert((record_type.to_owned(), id), allowed.contains(&id));
            }
        }
        let shown = |record: &RowRecord| self.decided.get(record).copied().unwrap_or(false);
        Ok(records.iter().map(shown).collect())
    }

    /// Which of `ids`, records of `record_type`, the reader may read now.
    async fn readable(
        &mut self,
        conn: &mut PgConnection,
        (record_type, ids): (&str, &[i64]),
    ) -> Result<BTreeSet<i64>, AuditLogError> {
        self.load_policy_once(conn, record_type).await?;
        let Some(Some(policy)) = self.policies.get(record_type) else {
            return Ok(BTreeSet::new());
        };
        let facts = self.facts_of(conn, (record_type, ids)).await?;
        let mut allowed = BTreeSet::new();
        for (id, facts) in &facts {
            if may_read(policy, facts)? {
                allowed.insert(*id);
            }
        }
        Ok(allowed)
    }

    /// Loads the reader's policy on `record_type` unless it is loaded already: `None` for a
    /// record type the schema lacks (or a child one), whose rows nobody may read.
    async fn load_policy_once(
        &mut self,
        conn: &mut PgConnection,
        record_type: &str,
    ) -> Result<(), AuditLogError> {
        if self.policies.contains_key(record_type) {
            return Ok(());
        }
        let policy = match load_policy(conn, self.schema, (self.principal, record_type)).await {
            Ok(policy) => Some(policy),
            Err(PermissionError::Schema(_)) => None,
            Err(error) => return Err(AuditLogError::Permission(error)),
        };
        self.policies.insert(record_type.to_owned(), policy);
        Ok(())
    }

    /// The facts of those of `ids`, records of `record_type`, that exist, by id.
    async fn facts_of(
        &self,
        conn: &mut PgConnection,
        (record_type, ids): (&str, &[i64]),
    ) -> Result<BTreeMap<i64, RecordFacts>, AuditLogError> {
        if self.schema.get(record_type).is_some_and(|found| found.is_single()) {
            return self.single_facts_of(conn, (record_type, ids)).await;
        }
        let tenant = self.principal.tenant_id;
        Ok(load_stored_facts(conn, self.schema, (tenant, record_type, ids)).await?)
    }

    /// The facts of the tenant's record of single record type `record_type`, keyed by the
    /// tenant's id (the record id its rows carry), if `ids` holds that id and the record exists.
    async fn single_facts_of(
        &self,
        conn: &mut PgConnection,
        (record_type, ids): (&str, &[i64]),
    ) -> Result<BTreeMap<i64, RecordFacts>, AuditLogError> {
        let tenant = self.principal.tenant_id;
        if !ids.contains(&tenant.0) {
            return Ok(BTreeMap::new());
        }
        match single_facts(conn, self.schema, (tenant, record_type)).await {
            Ok(facts) => Ok(BTreeMap::from([(tenant.0, facts)])),
            Err(AuditLogError::Permission(PermissionError::NotFound)) => Ok(BTreeMap::new()),
            Err(error) => Err(error),
        }
    }
}

/// Whether `policy` lets its user read the record `facts` describes.
fn may_read(policy: &Policy<'_>, facts: &RecordFacts) -> Result<bool, AuditLogError> {
    match policy.decide(PermissionType::Read, facts) {
        Ok(()) => Ok(true),
        Err(PermissionError::Refused(_)) => Ok(false),
        Err(error) => Err(AuditLogError::Permission(error)),
    }
}
