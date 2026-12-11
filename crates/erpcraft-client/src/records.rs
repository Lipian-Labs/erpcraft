// SPDX-License-Identifier: AGPL-3.0-only
//! The record routes on [`Client`], untyped: records as JSON objects ([`Record`]). A record type
//! is named by the path the server routes it by (`companies`), a record by name or id
//! ([`RecordRef`]). Every call is signed; every write carries one idempotency key for all its
//! retries.

use erpcraft_api::{ListQuery, Record};
use reqwest::Method;

use crate::client::{Client, to_json};
use crate::error::ClientError;
use crate::key::IdempotencyKey;
use crate::path::{RecordRef, collection_path, list_query, record_path};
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
    /// The idempotency key the write was sent with.
    pub idempotency_key: Option<IdempotencyKey>,
}

impl Client {
    /// One page of `record_type`'s records the caller may read (`GET /api/v1/<path>`).
    ///
    /// # Errors
    /// [`ClientError::InvalidPath`], [`ClientError::NotSignedIn`], and the server's refusals
    /// ([`ClientError::Api`]: a bad cursor or limit, no permission).
    pub async fn list(
        &self,
        record_type: &str,
        query: &ListQuery,
    ) -> Result<Page<Record>, ClientError> {
        let path = format!("{}{}", collection_path(record_type)?, list_query(query));
        let call = self.call(Method::GET, &path, (self.signed()?, None));
        let reply = decode::<Vec<Record>>(self.exchange_record(call).await?)?;
        let cursor = reply.meta.and_then(|meta| meta.cursor);
        Ok(Page { records: reply.data, cursor })
    }

    /// Creates a record (`POST /api/v1/<path>`); links are given by the target's name.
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
        self.write_record(Method::POST, &path, record).await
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
        let path = record_path(record_type, record)?;
        self.read_record(&path).await
    }

    /// Replaces a record with `body`, the whole record (`PUT`).
    ///
    /// # Errors
    /// As [`Client::create`]; `NOT_FOUND` for a record the tenant lacks.
    pub async fn replace(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let path = record_path(record_type, record)?;
        self.write_record(Method::PUT, &path, body).await
    }

    /// Changes the fields of a record that `body` holds (`PATCH`); a table field in it replaces
    /// all its rows.
    ///
    /// # Errors
    /// As [`Client::replace`].
    pub async fn update(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let path = record_path(record_type, record)?;
        self.write_record(Method::PATCH, &path, body).await
    }

    /// Deletes a record (`DELETE`).
    ///
    /// # Errors
    /// As [`Client::read`]; `CONFLICT` while other records link to it.
    pub async fn delete(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
    ) -> Result<Written<()>, ClientError> {
        let path = record_path(record_type, record)?;
        let call = self.call(Method::DELETE, &path, (self.signed()?, None));
        let reply = decode_empty(self.exchange_record(call).await?)?;
        Ok(Written { data: (), replayed: reply.replayed, idempotency_key: reply.key })
    }

    /// Reads the record of a single record type (`GET /api/v1/<path>`), such as the tenant's
    /// settings.
    ///
    /// # Errors
    /// As [`Client::read`].
    pub async fn read_single(&self, record_type: &str) -> Result<Record, ClientError> {
        let path = collection_path(record_type)?;
        self.read_record(&path).await
    }

    /// Replaces the record of a single record type (`PUT /api/v1/<path>`).
    ///
    /// # Errors
    /// As [`Client::replace`].
    pub async fn replace_single(
        &self,
        record_type: &str,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let path = collection_path(record_type)?;
        self.write_record(Method::PUT, &path, body).await
    }

    async fn read_record(&self, path: &str) -> Result<Record, ClientError> {
        let call = self.call(Method::GET, path, (self.signed()?, None));
        Ok(decode::<Record>(self.exchange_record(call).await?)?.data)
    }

    async fn write_record(
        &self,
        method: Method,
        path: &str,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        let body = to_json(body)?;
        let call = self.call(method, path, (self.signed()?, body));
        let reply = decode::<Record>(self.exchange_record(call).await?)?;
        Ok(Written { data: reply.data, replayed: reply.replayed, idempotency_key: reply.key })
    }
}
