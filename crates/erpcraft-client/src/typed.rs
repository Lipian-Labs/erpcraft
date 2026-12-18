// SPDX-License-Identifier: AGPL-3.0-only
//! The typed layer: `client.records::<Company>()` reads and writes a record type as a struct of
//! the caller's, through JSON. The struct names its fields as the record type does (serde's
//! renames apply), carries links as the target's name and money as a decimal string; the
//! record type's path comes from [`ApiRecord::PATH`].
//!
//! Links' ids (`_links`, #77) need no field in the struct: the client remembers those of every
//! record read with its version or given back by a write, and a replace or update that states
//! that version puts them back for each link still holding the name it was read under
//! (`crate::links`), so a read-modify-write links to the records read even if one was renamed
//! since. A write that states no version, or one older than the client remembers, sends names
//! only, as before. A link two reads at that version gave different ids for (linked records
//! that exchanged names) refuses the write before anything is sent
//! ([`ClientError::AmbiguousLink`], #93).

use std::marker::PhantomData;

use erpcraft_api::{ListQuery, Record, RecordVersion};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::client::Client;
use crate::error::ClientError;
use crate::key::IdempotencyKey;
use crate::links::ReadAt;
use crate::path::RecordRef;
use crate::records::{Page, Written};
use crate::target::{Versioned, WriteTarget};

/// A record type as a struct: what it is written as and read back into, and where it lives.
pub trait ApiRecord: Serialize + DeserializeOwned {
    /// The path the server routes the record type by (`companies`).
    const PATH: &'static str;
}

/// The record routes of one record type, typed. Made by [`Client::records`].
#[derive(Debug)]
pub struct TypedRecords<'c, T> {
    client: &'c Client,
    record_type: PhantomData<fn() -> T>,
}

impl Client {
    /// The record routes of `T`, typed.
    pub fn records<T: ApiRecord>(&self) -> TypedRecords<'_, T> {
        TypedRecords { client: self, record_type: PhantomData }
    }
}

impl<T: ApiRecord> TypedRecords<'_, T> {
    /// One page of records, as [`Client::list`].
    ///
    /// # Errors
    /// As [`Client::list`]; [`ClientError::Convert`] for a record that does not read as `T`.
    pub async fn list(&self, query: &ListQuery) -> Result<Page<T>, ClientError> {
        let page = self.client.list(T::PATH, query).await?;
        let records = page.records.into_iter().map(from_record).collect::<Result<_, _>>()?;
        Ok(Page { records, cursor: page.cursor })
    }

    /// Creates `record`, as [`Client::create`].
    ///
    /// # Errors
    /// As [`Client::create`]; [`ClientError::Convert`] when `record` is not a JSON object or the
    /// answer does not read as `T`.
    pub async fn create(&self, record: &T) -> Result<Written<T>, ClientError> {
        self.written(self.client.create(T::PATH, &to_record(record)?).await?)
    }

    /// Reads one record, as [`Client::read`].
    ///
    /// # Errors
    /// As [`Client::read`]; [`ClientError::Convert`] when it does not read as `T`.
    pub async fn read(&self, record: RecordRef<'_>) -> Result<T, ClientError> {
        from_record(self.client.read(T::PATH, record).await?)
    }

    /// Reads one record with its version, as [`Client::read_versioned`].
    ///
    /// # Errors
    /// As [`TypedRecords::read`].
    pub async fn read_versioned(&self, record: RecordRef<'_>) -> Result<Versioned<T>, ClientError> {
        let read = self.client.read_versioned(T::PATH, record).await?;
        self.remember(read.version.as_ref(), &read.data);
        versioned(read)
    }

    /// Replaces one record with `body`, as [`Client::replace`].
    ///
    /// # Errors
    /// As [`TypedRecords::create`] and [`Client::replace`]; [`ClientError::AmbiguousLink`],
    /// with nothing sent, for a link the remembered reads at the stated version disagree on.
    pub async fn replace(
        &self,
        target: impl Into<WriteTarget<'_>>,
        body: &T,
    ) -> Result<Written<T>, ClientError> {
        let target: WriteTarget<'_> = target.into();
        let mut record = to_record(body)?;
        self.attach_links(target.expected, &mut record)?;
        self.written(self.client.replace(T::PATH, target, &record).await?)
    }

    /// Changes the fields `changes` holds, as [`Client::update`]: untyped, since a change names
    /// only some fields.
    ///
    /// # Errors
    /// As [`Client::update`]; [`ClientError::Convert`] when the answer does not read as `T`;
    /// [`ClientError::AmbiguousLink`] as for [`TypedRecords::replace`].
    pub async fn update(
        &self,
        target: impl Into<WriteTarget<'_>>,
        changes: &Record,
    ) -> Result<Written<T>, ClientError> {
        let target: WriteTarget<'_> = target.into();
        let mut changes = changes.clone();
        self.attach_links(target.expected, &mut changes)?;
        self.written(self.client.update(T::PATH, target, &changes).await?)
    }

    /// Deletes one record, as [`Client::delete`].
    ///
    /// # Errors
    /// As [`Client::delete`].
    pub async fn delete(
        &self,
        target: impl Into<WriteTarget<'_>>,
    ) -> Result<Written<()>, ClientError> {
        self.client.delete(T::PATH, target).await
    }

    /// Reads the record of a single record type, as [`Client::read_single`].
    ///
    /// # Errors
    /// As [`Client::read_single`]; [`ClientError::Convert`] when it does not read as `T`.
    pub async fn read_single(&self) -> Result<T, ClientError> {
        from_record(self.client.read_single(T::PATH).await?)
    }

    /// Reads the record of a single record type with its version, as
    /// [`Client::read_single_versioned`].
    ///
    /// # Errors
    /// As [`TypedRecords::read_single`].
    pub async fn read_single_versioned(&self) -> Result<Versioned<T>, ClientError> {
        let read = self.client.read_single_versioned(T::PATH).await?;
        self.remember(read.version.as_ref(), &read.data);
        versioned(read)
    }

    /// Replaces the record of a single record type, as [`Client::replace_single`].
    ///
    /// # Errors
    /// As [`Client::replace_single`]; [`ClientError::Convert`] as for
    /// [`TypedRecords::create`].
    pub async fn replace_single(&self, body: &T) -> Result<Written<T>, ClientError> {
        self.written(self.client.replace_single(T::PATH, &to_record(body)?).await?)
    }

    /// Replaces the record of a single record type if it still has version `expected`, as
    /// [`Client::replace_single_expecting`].
    ///
    /// # Errors
    /// As [`TypedRecords::replace_single`]; [`ClientError::AmbiguousLink`] as for
    /// [`TypedRecords::replace`].
    pub async fn replace_single_expecting(
        &self,
        expected: Option<&RecordVersion>,
        body: &T,
    ) -> Result<Written<T>, ClientError> {
        let mut record = to_record(body)?;
        self.attach_links(expected, &mut record)?;
        self.written(self.client.replace_single_expecting(T::PATH, expected, &record).await?)
    }

    /// Keeps the link ids of `record`, read or written at `version`, for a later write.
    fn remember(&self, version: Option<&RecordVersion>, record: &Record) {
        if let Some(version) = version {
            self.client.link_memory().remember(ReadAt { path: T::PATH, version }, record);
        }
    }

    /// Puts back into `record` the link ids of the record read at `expected`, when the write
    /// states a version the client remembers.
    ///
    /// # Errors
    /// [`ClientError::AmbiguousLink`] for a link with no single id at that version.
    fn attach_links(
        &self,
        expected: Option<&RecordVersion>,
        record: &mut Record,
    ) -> Result<(), ClientError> {
        match expected {
            Some(version) => {
                self.client.link_memory().attach(ReadAt { path: T::PATH, version }, record)
            }
            None => Ok(()),
        }
    }

    /// A write's answer, its link ids kept, read as `T`.
    fn written(&self, written: Written<Record>) -> Result<Written<T>, ClientError> {
        self.remember(written.version.as_ref(), &written.data);
        typed(written)
    }
}

/// Why a typed record could not be sent.
const NOT_AN_OBJECT: &str = "a record must serialize as a JSON object";

/// `value` as a record.
fn to_record<T: Serialize>(value: &T) -> Result<Record, ClientError> {
    let unsent = |source| ClientError::Convert { source, idempotency_key: None };
    match serde_json::to_value(value).map_err(unsent)? {
        serde_json::Value::Object(record) => Ok(record),
        _ => Err(unsent(<serde_json::Error as serde::ser::Error>::custom(NOT_AN_OBJECT))),
    }
}

/// `record` read as `T`.
fn from_record<T: DeserializeOwned>(record: Record) -> Result<T, ClientError> {
    read_as(record, None)
}

/// `record`, given back by the call sent with `key`, read as `T`; a failure carries `key`.
fn read_as<T: DeserializeOwned>(
    record: Record,
    key: Option<&IdempotencyKey>,
) -> Result<T, ClientError> {
    serde_json::from_value(serde_json::Value::Object(record))
        .map_err(|source| ClientError::Convert { source, idempotency_key: key.cloned() })
}

/// A write's answer read as `T`. The change is committed by now, so a failure keeps the
/// write's key: sending it again with that key gives back the same answer.
fn typed<T: DeserializeOwned>(written: Written<Record>) -> Result<Written<T>, ClientError> {
    let Written { data, replayed, version, idempotency_key } = written;
    let data = read_as(data, idempotency_key.as_ref())?;
    Ok(Written { data, replayed, version, idempotency_key })
}

/// A record read with its version, read as `T`.
fn versioned<T: DeserializeOwned>(read: Versioned<Record>) -> Result<Versioned<T>, ClientError> {
    Ok(Versioned { data: from_record(read.data)?, version: read.version })
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Company {
        name: Option<String>,
        company_name: String,
        abbr: Option<String>,
    }

    impl ApiRecord for Company {
        const PATH: &'static str = "companies";
    }

    #[test]
    fn a_struct_goes_to_a_record_and_back() {
        let abbr = Some("LL".to_owned());
        let company = Company { name: None, company_name: "Lipian Labs".to_owned(), abbr };
        let record = to_record(&company).unwrap();
        assert_eq!(record.get("company_name"), Some(&json!("Lipian Labs")));
        assert_eq!(record.get("name"), Some(&json!(null)));
        assert_eq!(from_record::<Company>(record).unwrap(), company);
    }

    #[test]
    fn a_value_that_is_not_an_object_is_refused() {
        let unsent = to_record(&[1, 2]);
        assert!(matches!(unsent, Err(ClientError::Convert { idempotency_key: None, .. })));
        let wrong = json!({"company_name": 7}).as_object().cloned().unwrap();
        assert!(matches!(from_record::<Company>(wrong), Err(ClientError::Convert { .. })));
        let client = Client::new("https://erp.example").unwrap();
        let typed = client.records::<Company>();
        assert_eq!(Company::PATH, "companies");
        assert!(format!("{typed:?}").contains("TypedRecords"));
    }
}
