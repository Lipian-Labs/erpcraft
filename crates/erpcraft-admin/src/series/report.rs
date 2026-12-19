// SPDX-License-Identifier: AGPL-3.0-only
//! Running a `series` command and writing its result lines.

use super::store::{SeriesCounter, SetCounter, list_series, set_series_next};
use crate::cli::{SeriesCommand, SeriesSetRequest};
use crate::error::AdminError;
use crate::exit::Exit;
use crate::operator::Admin;
use crate::output::Output;

/// What `series list` shows as the next number of a counter at its largest.
const NO_NEXT: &str = "none";

/// Runs `command` and writes its result to `output`.
///
/// # Errors
/// As the command's own function, or [`AdminError::Output`].
pub(crate) async fn run(
    admin: &Admin,
    command: &SeriesCommand,
    output: &mut Output<'_>,
) -> Result<Exit, AdminError> {
    match command {
        SeriesCommand::List { tenant } => {
            for counter in list_series(admin, tenant).await? {
                output.line(&listed_line(&counter)).map_err(AdminError::Output)?;
            }
        }
        SeriesCommand::Set(request) => {
            let set = set_series_next(admin, request).await?;
            output.line(&set_line(request, &set)).map_err(AdminError::Output)?;
        }
    }
    Ok(Exit::Success)
}

/// One line of `series list`: the last number given out, the next number, the pattern and the
/// prefix, tab-separated. The prefix comes last: it holds what the record's own fields put in it.
fn listed_line(counter: &SeriesCounter) -> String {
    let next = counter.next().map_or_else(|| NO_NEXT.to_owned(), |next| next.to_string());
    format!("{}\t{next}\t{}\t{}", counter.current, counter.series, counter.prefix)
}

/// The line `series set` ends with.
fn set_line(request: &SeriesSetRequest, set: &SetCounter) -> String {
    let (prefix, series) = (&set.counter.prefix, &set.counter.series);
    let (next, tenant) = (request.next.get(), &request.tenant);
    if set.changed {
        format!(
            "set the counter of the prefix {prefix:?} of the series {series:?} in tenant \
             {tenant}: the next record gets {next}; it had given out numbers up to {}",
            set.from
        )
    } else {
        format!(
            "the counter of the prefix {prefix:?} of the series {series:?} in tenant {tenant} \
             gives {next} next already; nothing changed"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::NextNumber;

    fn counter(current: i64) -> SeriesCounter {
        SeriesCounter {
            series: "SINV-.YYYY.-.#####".to_owned(),
            prefix: "SINV-2026-".to_owned(),
            current,
        }
    }

    #[test]
    fn a_listed_counter_says_its_last_and_next_numbers_then_its_pattern_and_prefix() {
        assert_eq!(listed_line(&counter(41)), "41\t42\tSINV-.YYYY.-.#####\tSINV-2026-");
        assert_eq!(
            listed_line(&counter(i64::MAX)),
            "9223372036854775807\tnone\tSINV-.YYYY.-.#####\tSINV-2026-"
        );
    }

    #[test]
    fn a_set_says_what_it_did_or_that_nothing_changed() {
        let request = SeriesSetRequest {
            tenant: "Acme".to_owned(),
            prefix: "SINV-2026-".to_owned(),
            series: None,
            next: NextNumber::new(1_000).expect("a next number"),
        };
        let done = SetCounter { counter: counter(999), from: 41, changed: true };
        assert_eq!(
            set_line(&request, &done),
            "set the counter of the prefix \"SINV-2026-\" of the series \"SINV-.YYYY.-.#####\" in \
             tenant Acme: the next record gets 1000; it had given out numbers up to 41"
        );
        let same = SetCounter { counter: counter(999), from: 999, changed: false };
        assert_eq!(
            set_line(&request, &same),
            "the counter of the prefix \"SINV-2026-\" of the series \"SINV-.YYYY.-.#####\" in \
             tenant Acme gives 1000 next already; nothing changed"
        );
    }
}
