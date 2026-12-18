// SPDX-License-Identifier: AGPL-3.0-only
//! The record routes on [`Client`], untyped: records as JSON objects ([`Record`]). A record type
//! is named by the path the server routes it by (`companies`), a record by name or id
//! ([`RecordRef`]). Every call is signed; every write carries one idempotency key for all its
//! retries. A read of one record and every write that gives one back carry its version, and a
//! replace, update or delete may state the version it expects ([`WriteTarget`]).

use erpcraft_api::{ListQuery, Record, RecordVersion};
use reqwest::Method;

use crate::client::{Client, to_json};
use crate::error::ClientError;
use crate::key::IdempotencyKey;
use crate::path::{RecordRef, collection_path, list_query, record_path};
use crate::target::{Versioned, WriteTarget};
use crate::wire::{decode, decode_empty};

/// One page of a list.
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    /// The records, in id order.
    pub records: Vec<T>,
    /// Where the next page starts (`ListQuery::cursor`); `None` on the last page.
    pub cursor: Option<String>,
}

impl<T> Page<T> {
    /// Whether more records follow.
    pub fn has_more(&self) -> bool {
        self.cursor.is_some()
    }
}

/// What a write gave back.
#[derive(Debug, Clone, PartialEq)]
pub struct Written<T> {
    /// The record as stored (`()` for a delete).
    pub data: T,
    /// Whether the server had already done this write for the same idempotency key and sent its
    /// answer again (`idempotency-replayed: true`), as after a retry whose first answer was lost.
    pub replayed: bool,
    /// The record's version after the write, from the answer's `ETag` (`None` for a delete, or
    /// when the server sent none): state it on the next write to the record.
    pub version: Option<RecordVersion>,
    /// The idempotency key the write was sent with.
    pub idempotency_key: Option<IdempotencyKey>,
}

impl Client {
    /// One page of `record_type`'s records the caller may read (`GET /api/v1/<path>`), only
    /// those that meet every one of `query.filters` when it has any
    /// ([`ListQuery::filtered`]): the same filters a list subscription takes
    /// ([`crate::ChangeFeed::subscribe_list`]), so a screen reads and watches its rows with one
    /// value. For the next page send the same query with [`Page::cursor`] set.
    ///
    /// # Errors
    /// [`ClientError::InvalidPath`], [`ClientError::NotSignedIn`], [`ClientError::Convert`]
    /// (filters that can't be written as JSON; nothing sent), and the server's refusals
    /// ([`ClientError::Api`]: a bad cursor or limit, a filter on a field the record type lacks,
    /// a table field or a secret, or with a value not of the field's type, all `BAD_REQUEST`;
    /// no permission).
    pub async fn list(
        &self,
        record_type: &str,
        query: &ListQuery,
    ) -> Result<Page<Record>, ClientError> {
        let path = format!("{}{}", collection_path(record_type)?, list_query(query)?);
        let call = self.call(Method::GET, &path, (self.signed()?, None));
        let reply = decode::<Vec<Record>>(self.exchange_record(call).await?)?;
        let cursor = reply.meta.and_then(|meta| meta.cursor);
        Ok(Page { records: reply.data, cursor })
    }

    /// Creates a record (`POST /api/v1/<path>`); links are given by the target's name, or by
    /// its id in `_links` (`erpcraft_api::LINKS_KEY`).
    ///
    /// # Errors
    /// As [`Client::list`], and the server's refusals of the body ([`ClientError::Api`] with
    /// `VALIDATION_FAILED` naming the fields, or `CONFLICT`).
    pub async fn create(
        &self,
        record_type: &str,
        record: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let path = collection_path(record_type)?;
        self.write_record(Method::POST, &path, (record, None)).await
    }

    /// Reads one record (`GET /api/v1/<path>/<name>` or `/by-id/<id>`).
    ///
    /// # Errors
    /// As [`Client::list`]; `NOT_FOUND` for a record the tenant lacks.
    pub async fn read(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
    ) -> Result<Record, ClientError> {
        Ok(self.read_versioned(record_type, record).await?.data)
    }

    /// Reads one record with its version, as [`Client::read`].
    ///
    /// # Errors
    /// As [`Client::read`].
    pub async fn read_versioned(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
    ) -> Result<Versioned<Record>, ClientError> {
        let path = record_path(record_type, record)?;
        self.read_record(&path).await
    }

    /// Replaces a record with `body`, the whole record (`PUT`). `target` is the record, or the
    /// record and the version it must still have ([`RecordRef::expecting`]). A `body` read
    /// earlier and sent back with its `_links` links to the records it was read with, even if
    /// one has been renamed since (a rename does not move the version).
    ///
    /// # Errors
    /// As [`Client::create`]; `NOT_FOUND` for a record the tenant lacks;
    /// `PRECONDITION_FAILED` (`412`) when the record no longer has the expected version.
    pub async fn replace(
        &self,
        record_type: &str,
        target: impl Into<WriteTarget<'_>>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let WriteTarget { record, expected } = target.into();
        let path = record_path(record_type, record)?;
        self.write_record(Method::PUT, &path, (body, expected)).await
    }

    /// Changes the fields of a record that `body` holds (`PATCH`); a table field in it replaces
    /// all its rows. `target` as for [`Client::replace`].
    ///
    /// # Errors
    /// As [`Client::replace`].
    pub async fn update(
        &self,
        record_type: &str,
        target: impl Into<WriteTarget<'_>>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let WriteTarget { record, expected } = target.into();
        let path = record_path(record_type, record)?;
        self.write_record(Method::PATCH, &path, (body, expected)).await
    }

    /// Deletes a record (`DELETE`). `target` as for [`Client::replace`].
    ///
    /// # Errors
    /// As [`Client::read`]; `CONFLICT` while other records link to it; `PRECONDITION_FAILED`
    /// as for [`Client::replace`].
    pub async fn delete(
        &self,
        record_type: &str,
        target: impl Into<WriteTarget<'_>>,
    ) -> Result<Written<()>, ClientError> {
        let WriteTarget { record, expected } = target.into();
        let path = record_path(record_type, record)?;
        let mut call = self.call(Method::DELETE, &path, (self.signed()?, None));
        call.precondition = expected.cloned();
        let reply = decode_empty(self.exchange_record(call).await?)?;
        let (replayed, idempotency_key) = (reply.replayed, reply.key);
        Ok(Written { data: (), replayed, version: None, idempotency_key })
    }

    /// Reads the record of a single record type (`GET /api/v1/<path>`), such as the tenant's
    /// settings.
    ///
    /// # Errors
    /// As [`Client::read`].
    pub async fn read_single(&self, record_type: &str) -> Result<Record, ClientError> {
        Ok(self.read_single_versioned(record_type).await?.data)
    }

    /// Reads the record of a single record type with its version, as [`Client::read_single`].
    ///
    /// # Errors
    /// As [`Client::read`].
    pub async fn read_single_versioned(
        &self,
        record_type: &str,
    ) -> Result<Versioned<Record>, ClientError> {
        let path = collection_path(record_type)?;
        self.read_record(&path).await
    }

    /// Replaces the record of a single record type (`PUT /api/v1/<path>`), unchecked.
    ///
    /// # Errors
    /// As [`Client::replace`].
    pub async fn replace_single(
        &self,
        record_type: &str,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        self.replace_single_expecting(record_type, None, body).await
    }

    /// Replaces the record of a single record type, only if it still has version `expected`
    /// (when one is given).
    ///
    /// # Errors
    /// As [`Client::replace`].
    pub async fn replace_single_expecting(
        &self,
        record_type: &str,
        expected: Option<&RecordVersion>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let path = collection_path(record_type)?;
        self.write_record(Method::PUT, &path, (body, expected)).await
    }

    async fn read_record(&self, path: &str) -> Result<Versioned<Record>, ClientError> {
        let call = self.call(Method::GET, path, (self.signed()?, None));
        let reply = decode::<Record>(self.exchange_record(call).await?)?;
        Ok(Versioned { data: reply.data, version: reply.version })
    }

    /// Sends `body` with `method` to `path`, stating the version `expected` when one is given.
    async fn write_record(
        &self,
        method: Method,
        path: &str,
        (body, expected): (&Record, Option<&RecordVersion>),
    ) -> Result<Written<Record>, ClientError> {
        let body = to_json(body)?;
        let mut call = self.call(method, path, (self.signed()?, body));
        call.precondition = expected.cloned();
        let reply = decode::<Record>(self.exchange_record(call).await?)?;
        let (replayed, version, idempotency_key) = (reply.replayed, reply.version, reply.key);
        Ok(Written { data: reply.data, replayed, version, idempotency_key })
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "records_tests.rs"]
mod records_tests;
