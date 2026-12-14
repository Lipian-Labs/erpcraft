// SPDX-License-Identifier: AGPL-3.0-only
//! A link's id next to its name (#77). A record's link field shows the linked record's name;
//! names change, ids do not. So every record object, the record itself and each of its child
//! rows, carries one more key, [`LINKS_KEY`], when its record type has link fields: an object
//! keyed by link field, each entry `{"id": <id>, "name": <name>}` (the linked record's id and its
//! name as read), or `null` for an empty link.
//!
//! ```json
//! {"id": 7, "name": "Brackets", "company": "Test Co", "currency": null,
//!  "_links": {"company": {"id": 1, "name": "Test Co"}, "currency": null},
//!  "lines": [{"company": "Other Co", "qty": 4,
//!             "_links": {"company": {"id": 2, "name": "Other Co"}}}]}
//! ```
//!
//! A write may send the same key back, in the record and in each row, and need not:
//!
//! - An entry whose `name` is the field's value, or that has no `name` (`{"id": 5}`), links to
//!   its `id` when the stored record already links to that id in that place, whatever that
//!   record is called now: a body read, kept and sent back after the linked record was renamed
//!   (and its old name given to another) still links to the record it was read with. The field
//!   must still hold a value (an empty field empties the link).
//! - An entry whose `name` is not the field's value is ignored and the field's name is looked up,
//!   as without the entry: the caller changed the link since the read.
//! - An id the stored record does not hold there is used only if its record is currently called
//!   what the field says, which is what the name alone would link to. Otherwise it is ignored
//!   and the field's name looked up, so an id never answers more than a name would: ids cannot
//!   be tried in turn to learn which records exist or what they are called.
//! - Without an entry the field's name is looked up, as before.
//!
//! A link the caller may not have (a name with no record in their tenant, or, for the record's
//! own link fields, one their user permissions refuse) is refused the same way with or without
//! an id. A link in a row is checked only for a record in the tenant, not against the user
//! permissions. A record's version
//! covers its own stored state only: a linked record's rename changes the name a read shows
//! but not the version of the records linking to it.

/// The key, in a record and in each child row, of its link fields' ids. Field names start with
/// a letter, so it can never be a field.
pub const LINKS_KEY: &str = "_links";
