// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/setup/doctype/company/company.py),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-11.
//! Server-side defaults the database cannot set: one hook per record type, run on a body before
//! it is checked, on create and on every save (as ERPNext's `validate` runs on every save).
//!
//! One default today: a Company saved without an abbreviation gets the initials of its name, and
//! a given one is trimmed (`erpcraft_core::default_company_abbr`, from ERPNext's
//! `validate_abbr`). An empty result is left for the `required` check to refuse, as ERPNext
//! refuses it ("Abbreviation is mandatory").

use erpcraft_api::Record;
use erpcraft_core::default_company_abbr;
use erpcraft_meta::RecordType;
use serde_json::Value;

/// A hook: fills in or tidies a body of its record type.
type Hook = fn(&mut Record);

/// Each record type with server-side defaults, and its hook.
const HOOKS: [(&str, Hook); 1] = [("company", company_abbr)];

/// Runs `record_type`'s hook on `body`, if it has one.
pub(crate) fn apply(record_type: &RecordType, body: &mut Record) {
    if let Some((_, hook)) = HOOKS.iter().find(|(name, _)| *name == record_type.name) {
        hook(body);
    }
}

/// Company's `abbr`: the initials of `company_name` when absent, `null` or `""`, as ERPNext's
/// `if not self.abbr` reads it; trimmed otherwise. A value of the wrong type is left for the
/// body check to refuse.
fn company_abbr(body: &mut Record) {
    let abbr = match body.get("abbr") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(given)) => given.clone(),
        Some(_) => return,
    };
    let abbr = if abbr.is_empty() {
        match body.get("company_name") {
            Some(Value::String(name)) => default_company_abbr(name),
            _ => return,
        }
    } else {
        abbr.trim().to_owned()
    };
    body.insert("abbr".to_owned(), Value::String(abbr));
}

#[cfg(test)]
mod tests {
    use erpcraft_core::company;
    use serde_json::json;

    use super::*;

    fn applied(value: Value) -> Record {
        let Value::Object(mut body) = value else { panic!("not an object") };
        apply(&company(), &mut body);
        body
    }

    #[test]
    fn a_company_without_an_abbreviation_gets_its_initials() {
        let absent = json!({"company_name": "Lipian labs"});
        let empty = json!({"company_name": "Lipian labs", "abbr": ""});
        let null = json!({"company_name": "Lipian labs", "abbr": null});
        for missing in [absent, empty, null] {
            assert_eq!(applied(missing).get("abbr"), Some(&json!("LL")));
        }
    }

    #[test]
    fn a_given_abbreviation_is_trimmed() {
        let body = applied(json!({"company_name": "Lipian labs", "abbr": "  LPL "}));
        assert_eq!(body.get("abbr"), Some(&json!("LPL")));
    }

    #[test]
    fn other_record_types_and_wrong_types_are_left_alone() {
        let body = applied(json!({"company_name": 5}));
        assert_eq!(body.get("abbr"), None);
        let mut currency_body = Record::new();
        apply(&erpcraft_core::currency(), &mut currency_body);
        assert!(currency_body.is_empty());
    }
}
