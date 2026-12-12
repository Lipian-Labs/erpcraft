// SPDX-License-Identifier: AGPL-3.0-only
//! Names from a numbering series, on the caller's connection and in its transaction.
//!
//! - **Prepared after the permission check on the new record** ([`prepare_series`]), so a caller
//!   refused for the record learns nothing from the company it links: the
//!   pattern's `{field}` tokens are filled from the checked body, `ABBR` from the abbreviation of
//!   the company the record's `company` link names, and the date tokens from today in the
//!   tenant's time zone (Tenant Settings' `time_zone`), read from the database in the create's
//!   own transaction, never from the server's clock. Only what the pattern's tokens use is read.
//!   Every value missing is reported at once as [`RecordError::Invalid`], naming its field.
//! - The company's abbreviation becomes part of the record's name, as the pattern says, for a
//!   caller allowed to create the record with that company linked; Read on Company is not asked,
//!   as it is not for the link itself, whose name the record shows too.
//! - **Taken immediately before the insert** ([`SeriesPlan::take_name`]), once the permission
//!   for the new record is granted, so a refused create takes no number. `numbering_series_next`
//!   (`erpcraft-db`) gives the next number of the tenant's counter for the pattern and prefix and
//!   holds the counter's row lock until the transaction ends: a transaction that rolls back gives
//!   its number back. Under `SERIALIZABLE` a second create on the same prefix fails with `40001`,
//!   which [`RecordError::is_serialization_failure`] reports and the caller retries; nothing here
//!   retries.
//! - A counter at its largest is a [`RecordError::Conflict`] (the database's `22003` kept as the
//!   source), and so is a name too long for the name column; neither is a 500.

use erpcraft_meta::MetaError;
use erpcraft_meta::naming::{NameError, SeriesContext, SeriesDate, SeriesPattern};
use sqlx::PgConnection;

use super::links::Resolved;
use crate::body::{CheckedBody, NEEDED_BY_SERIES, detail, series_fields, series_needs};
use crate::error::{RecordError, sqlstate};
use crate::shape::{ColumnKind, Shape};

/// The link field `ABBR` takes the company from.
const COMPANY_FIELD: &str = "company";
/// The table that link must point to: the Company record type's.
const COMPANY_TABLE: &str = "company";
/// The token named by a [`NameError::InvalidValue`] about the company's abbreviation.
const ABBR_TOKEN: &str = "ABBR";
/// The first number of a counter: what the values after the number are checked with.
const FIRST_NUMBER: u64 = 1;
/// Postgres's SQLSTATE for a number past what its type holds: the counter at its largest.
const NUMERIC_VALUE_OUT_OF_RANGE: &str = "22003";

/// Today in tenant `$1`'s time zone, as year, month and day. `now()` is the start of the
/// caller's transaction, so every name it writes has the same date.
const TODAY: &str = "SELECT EXTRACT(YEAR FROM today)::int4, EXTRACT(MONTH FROM today)::int4, \
     EXTRACT(DAY FROM today)::int4 \
     FROM (SELECT (now() AT TIME ZONE time_zone)::date AS today \
             FROM tenant_settings WHERE tenant_id = $1) AS settings";
/// The abbreviation of company `$2` of tenant `$1`.
const COMPANY_ABBR: &str = "SELECT abbr FROM company WHERE tenant_id = $1 AND id = $2";
/// The next number of tenant `$1`'s series `$2` under prefix `$3`.
const NEXT_NUMBER: &str = "SELECT numbering_series_next($1, $2, $3)";

/// The date handed to a pattern without date tokens, which never reads it.
const UNREAD_DATE: (u16, u8, u8) = (1, 1, 1);

const NO_COMPANY_LINK: &str = "This record type's numbering series writes the company's \
     abbreviation, but the record type has no `company` link to Company, so its records cannot \
     be created through the record API.";
const COMPANY_GONE: &str = "The company this record links to was removed meanwhile; try again.";
const SERIES_EXHAUSTED: &str = "The numbering series has no next number: its counter is at the \
     largest it can hold. Name new records of this record type with another series.";
const ABBR_UNUSABLE: &str = "has an abbreviation that cannot go into the record's name";
const VALUE_UNUSABLE: &str = "holds a character that cannot go into the record's name";

/// The values a series pattern's tokens are filled from, owned.
#[derive(Debug, Clone)]
struct TokenValues {
    date: SeriesDate,
    company_abbr: Option<String>,
    fields: Vec<(String, String)>,
}

impl TokenValues {
    /// What `write` returns given these values as a [`SeriesContext`].
    fn with_context<T>(&self, write: impl FnOnce(&SeriesContext<'_>) -> T) -> T {
        let fields: Vec<(&str, &str)> =
            self.fields.iter().map(|(field, text)| (field.as_str(), text.as_str())).collect();
        let context = SeriesContext {
            date: self.date,
            company_abbr: self.company_abbr.as_deref(),
            fields: &fields,
        };
        write(&context)
    }
}

/// A series name ready to be taken: the pattern, its tokens' values, and the prefix the number
/// is counted under.
#[derive(Debug, Clone)]
pub(crate) struct SeriesPlan {
    pattern: SeriesPattern,
    values: TokenValues,
    prefix: String,
}

/// Fills series `pattern` for a new record of `shape` in `tenant` from its checked body and
/// resolved links, reading today's date and the company's abbreviation only if the pattern
/// takes them. Takes no number.
///
/// # Errors
/// [`RecordError::Invalid`] naming every field a token needs and the body leaves empty
/// (`company` for `ABBR`); [`RecordError::NotAllowedHere`] for `ABBR` on a record type with no
/// `company` link to Company; [`RecordError::Conflict`] for a prefix too long or a company
/// removed meanwhile; [`RecordError::Schema`] for a pattern the schema should have refused;
/// [`RecordError::Database`].
pub(crate) async fn prepare_series(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, pattern, checked, resolved): (i64, &str, &CheckedBody, &Resolved),
) -> Result<SeriesPlan, RecordError> {
    let pattern = parse(shape, pattern)?;
    let needs = series_needs(&pattern);
    let (fields, mut details) = match series_fields(shape, checked, &pattern) {
        Ok(fields) => (fields, Vec::new()),
        Err(details) => (Vec::new(), details),
    };
    let company = if needs.company_abbr { company_id(shape, resolved)? } else { None };
    if needs.company_abbr && company.is_none() {
        details.push(detail(COMPANY_FIELD, NEEDED_BY_SERIES));
    }
    if !details.is_empty() {
        return Err(RecordError::Invalid(details));
    }
    let company_abbr = match company {
        Some(company) => Some(company_abbr(conn, (tenant, company)).await?),
        None => None,
    };
    let date = if needs.date { today(conn, tenant).await? } else { unread_date()? };
    let values = TokenValues { date, company_abbr, fields };
    let prefix = values.with_context(|context| pattern.prefix(context)).map_err(name_error)?;
    // The values after the number are checked now too, with the first number, so a value a name
    // cannot take is refused before a number is taken; the real number is formatted in
    // `take_name`, where only its width can still make the name too long.
    values.with_context(|context| pattern.format(context, FIRST_NUMBER)).map_err(name_error)?;
    Ok(SeriesPlan { pattern, values, prefix })
}

impl SeriesPlan {
    /// Takes the next number of the series' counter in `tenant`, on `conn` and in its
    /// transaction, and writes the record's name with it. Call it immediately before the insert.
    ///
    /// # Errors
    /// [`RecordError::Conflict`] when the counter has no next number or the name would be too
    /// long for the name column; [`RecordError::Database`] (a serialization failure among them).
    pub(crate) async fn take_name(
        &self,
        conn: &mut PgConnection,
        tenant: i64,
    ) -> Result<String, RecordError> {
        let number: i64 = sqlx::query_scalar(NEXT_NUMBER)
            .bind(tenant)
            .bind(self.pattern.as_str().to_owned())
            .bind(self.prefix.clone())
            .fetch_one(&mut *conn)
            .await
            .map_err(counter_error)?;
        let number = u64::try_from(number).map_err(undecodable)?;
        let name = self
            .values
            .with_context(|context| self.pattern.format(context, number))
            .map_err(name_error)?;
        Ok(name.name)
    }
}

/// `pattern`, the series of `shape`'s record type, parsed.
fn parse(shape: &Shape<'_>, pattern: &str) -> Result<SeriesPattern, RecordError> {
    SeriesPattern::parse(pattern).map_err(|reason| {
        RecordError::Schema(MetaError::InvalidSeries {
            record_type: shape.name().to_owned(),
            prefix: pattern.to_owned(),
            reason,
        })
    })
}

/// The id of the company the record's `company` link names, if it names one.
///
/// # Errors
/// [`RecordError::NotAllowedHere`] when the record type has no `company` link to Company.
fn company_id(shape: &Shape<'_>, resolved: &Resolved) -> Result<Option<i64>, RecordError> {
    let links_company = shape.columns.iter().any(|column| {
        column.field.name == COMPANY_FIELD
            && matches!(&column.kind, ColumnKind::Link(target) if target.as_str() == COMPANY_TABLE)
    });
    if !links_company {
        return Err(RecordError::NotAllowedHere(NO_COMPANY_LINK));
    }
    Ok(resolved.link_id(COMPANY_FIELD))
}

/// The abbreviation of `company` in `tenant`.
async fn company_abbr(
    conn: &mut PgConnection,
    (tenant, company): (i64, i64),
) -> Result<String, RecordError> {
    let abbr: Option<String> = sqlx::query_scalar(COMPANY_ABBR)
        .bind(tenant)
        .bind(company)
        .fetch_optional(&mut *conn)
        .await?;
    abbr.ok_or_else(|| RecordError::Conflict(COMPANY_GONE.to_owned()))
}

/// Today in `tenant`'s time zone, from the database.
async fn today(conn: &mut PgConnection, tenant: i64) -> Result<SeriesDate, RecordError> {
    let (year, month, day): (i32, i32, i32) =
        sqlx::query_as(TODAY).bind(tenant).fetch_one(&mut *conn).await?;
    let year = u16::try_from(year).map_err(undecodable)?;
    let month = u8::try_from(month).map_err(undecodable)?;
    let day = u8::try_from(day).map_err(undecodable)?;
    SeriesDate::new(year, month, day).map_err(name_error)
}

/// A value from the database that a series cannot take, kept as the source for the log.
fn undecodable(error: impl std::error::Error + Send + Sync + 'static) -> RecordError {
    RecordError::Database(sqlx::Error::Decode(Box::new(error)))
}

/// The date given to a pattern that has no date token.
fn unread_date() -> Result<SeriesDate, RecordError> {
    let (year, month, day) = UNREAD_DATE;
    SeriesDate::new(year, month, day).map_err(name_error)
}

/// A failure of `numbering_series_next`: the counter at its largest is a conflict.
fn counter_error(error: sqlx::Error) -> RecordError {
    if sqlstate(&error).as_deref() == Some(NUMERIC_VALUE_OUT_OF_RANGE) {
        let refusal = Box::new(RecordError::Conflict(SERIES_EXHAUSTED.to_owned()));
        RecordError::RefusedByDatabase { refusal, cause: error }
    } else {
        RecordError::Database(error)
    }
}

/// Why a series name could not be written, as a client is told it: a missing or unusable value
/// names its field, a name too long or a counter past its largest is a conflict. A date outside
/// years 1 to 9999 (only the database's today could be) and the errors of reading a name back,
/// which writing never gives, are kept for the log as an undecodable value.
fn name_error(error: NameError) -> RecordError {
    let invalid = |field: &str, issue: &str| RecordError::Invalid(vec![detail(field, issue)]);
    match error {
        NameError::MissingField { field } => invalid(&field, NEEDED_BY_SERIES),
        NameError::MissingAbbr => invalid(COMPANY_FIELD, NEEDED_BY_SERIES),
        NameError::AbbrTooLong { limit } => invalid(
            COMPANY_FIELD,
            &format!("has an abbreviation longer than the {limit} characters a name takes from it"),
        ),
        NameError::InvalidValue { token } if token == ABBR_TOKEN => {
            invalid(COMPANY_FIELD, ABBR_UNUSABLE)
        }
        NameError::InvalidValue { token } => invalid(&token, VALUE_UNUSABLE),
        NameError::NameTooLong { limit, .. } => RecordError::Conflict(format!(
            "The record's name would be longer than the {limit} characters a name may have: \
             shorten the values its numbering series takes from the record."
        )),
        NameError::CounterOutOfRange { .. } | NameError::CounterExhausted { .. } => {
            RecordError::Conflict(SERIES_EXHAUSTED.to_owned())
        }
        other @ (NameError::InvalidDate { .. }
        | NameError::PrefixMismatch
        | NameError::SuffixMismatch
        | NameError::NumberMismatch) => undecodable(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(error: &RecordError) -> Vec<(&str, &str)> {
        match error {
            RecordError::Invalid(details) => details
                .iter()
                .map(|detail| (detail.field.as_str(), detail.issue.as_str()))
                .collect(),
            other => panic!("expected invalid, got {other:?}"),
        }
    }

    #[test]
    fn a_missing_or_unusable_value_names_its_field() {
        let missing = name_error(NameError::MissingField { field: "branch".to_owned() });
        assert_eq!(fields(&missing), [("branch", NEEDED_BY_SERIES)]);
        assert_eq!(fields(&name_error(NameError::MissingAbbr)), [("company", NEEDED_BY_SERIES)]);
        let control = name_error(NameError::InvalidValue { token: "branch".to_owned() });
        assert_eq!(fields(&control), [("branch", VALUE_UNUSABLE)]);
        let abbr = name_error(NameError::InvalidValue { token: "ABBR".to_owned() });
        assert_eq!(fields(&abbr), [("company", ABBR_UNUSABLE)]);
        let long = name_error(NameError::AbbrTooLong { limit: 10 });
        assert_eq!(
            fields(&long),
            [("company", "has an abbreviation longer than the 10 characters a name takes from it")]
        );
    }

    #[test]
    fn a_name_too_long_or_a_counter_past_its_largest_is_a_conflict() {
        for error in [
            NameError::NameTooLong { length: 141, limit: 140 },
            NameError::CounterOutOfRange { number: 9_223_372_036_854_775_808 },
            NameError::CounterExhausted { current: 9_223_372_036_854_775_807 },
        ] {
            let mapped = name_error(error.clone());
            assert!(matches!(mapped, RecordError::Conflict(_)), "{error:?}: {mapped:?}");
        }
        let exhausted = counter_error(sqlx::Error::RowNotFound);
        assert!(matches!(exhausted, RecordError::Database(_)), "not a 22003: {exhausted:?}");
    }

    #[test]
    fn errors_writing_never_gives_are_kept_for_the_log() {
        let bad_date = name_error(NameError::InvalidDate { year: 0, month: 1, day: 1 });
        assert!(matches!(bad_date, RecordError::Database(sqlx::Error::Decode(_))));
        let mismatch = name_error(NameError::NumberMismatch);
        assert!(matches!(mismatch, RecordError::Database(sqlx::Error::Decode(_))));
        assert!(unread_date().is_ok());
    }
}
