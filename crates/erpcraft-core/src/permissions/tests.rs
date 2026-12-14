// SPDX-License-Identifier: AGPL-3.0-only
//! Tests of the decision and the list filter, on ERPCraft's Company and a small submittable
//! invoice record type made for them. Expected answers are worked out by hand from Frappe's
//! rules (`permissions.py`), never taken from the code under test.

use erpcraft_meta::PermissionType::{
    self, Amend, Cancel, Create, Delete, Export, Read, Report, Submit, Write,
};
use erpcraft_meta::{Field, NamingRule, PermissionRule, PermissionSet, RecordType};

use super::*;

const USER: i64 = 10;
const OTHER_USER: i64 = 11;
const COMPANY_A: i64 = 1;
const COMPANY_B: i64 = 2;
const INVOICE_A: i64 = 100;
const INVOICE_B: i64 = 200;
const INVOICE_NO_COMPANY: i64 = 300;

/// A submittable record type linking to a company.
fn invoice() -> RecordType {
    RecordType::standalone("invoice", "Invoice", NamingRule::Custom)
        .submittable()
        .section(None, vec![Field::link("company", "Company", "company")])
}

fn actor(roles: &[&str], user_permissions: Vec<UserPermission>) -> Actor {
    let assigned =
        roles.iter().map(|name| AssignedRole { name: (*name).to_owned(), disabled: false });
    Actor { user_id: USER, roles: UserRoles::new(true, assigned), user_permissions }
}

fn only_company(company: i64, applicable: Applicability) -> Vec<UserPermission> {
    vec![UserPermission { allow: "company".to_owned(), for_value: company, applicable }]
}

fn invoice_of(id: i64, company: Option<i64>) -> RecordFacts {
    RecordFacts::stored(id).link("company", company)
}

fn company_row(id: i64) -> RecordFacts {
    RecordFacts::stored(id).link("default_currency", Some(1)).link("parent_company", None)
}

fn decide(
    (actor, record_type, rules): (&Actor, &RecordType, &[PermissionRule]),
    operation: PermissionType,
    target: Target<'_>,
) -> Result<(), Refusal> {
    Access { actor, record_type, rules }.decide(operation, target)
}

/// The facts an operation is decided on: a new record for create, a stored one otherwise.
fn facts_for(operation: PermissionType) -> RecordFacts {
    if operation == Create {
        RecordFacts::new_record().link("company", None)
    } else {
        invoice_of(INVOICE_A, None)
    }
}

#[test]
fn each_operation_is_allowed_by_its_rule_and_refused_without_one() {
    let invoice = invoice();
    for granted in PermissionType::ALL {
        let rules = [PermissionRule::new("Granted", &[granted])];
        let user = actor(&["Granted"], vec![]);
        for asked in PermissionType::ALL {
            let facts = facts_for(asked);
            let answer = decide((&user, &invoice, &rules), asked, Target::Record(&facts));
            if asked == granted {
                assert_eq!(answer, Ok(()), "{asked:?} granted");
            } else {
                assert_eq!(answer, Err(Refusal::NoRule), "{asked:?} with only {granted:?}");
            }
        }
    }
}

#[test]
fn list_operations_are_decided_on_the_type_and_the_rest_need_a_record() {
    let invoice = invoice();
    let rules = [PermissionRule::new("Manager", &PermissionType::ALL)];
    let user = actor(&["Manager"], vec![]);
    for operation in PermissionType::ALL {
        let answer = decide((&user, &invoice, &rules), operation, Target::RecordType);
        let is_list_operation = matches!(operation, Read | Report | Export);
        let expected = if is_list_operation { Ok(()) } else { Err(Refusal::RecordNeeded) };
        assert_eq!(answer, expected, "{operation:?}");
    }
}

#[test]
fn no_rule_no_access_even_for_the_system_manager() {
    let invoice = invoice();
    let user = actor(&[SYSTEM_MANAGER_ROLE], vec![]);
    for operation in PermissionType::ALL {
        let facts = facts_for(operation);
        let answer = decide((&user, &invoice, &[]), operation, Target::Record(&facts));
        assert_eq!(answer, Err(Refusal::NoRule), "{operation:?}");
    }
}

#[test]
fn a_disabled_role_and_a_disabled_user_grant_nothing() {
    let invoice = invoice();
    let rules = [PermissionRule::new("Clerk", &[Read]), PermissionRule::new(ALL_ROLE, &[Report])];
    let facts = invoice_of(INVOICE_A, None);
    let disabled_role = AssignedRole { name: "Clerk".to_owned(), disabled: true };
    let mut user = actor(&[], vec![]);
    user.roles = UserRoles::new(true, [disabled_role.clone()]);
    let answer = decide((&user, &invoice, &rules), Read, Target::Record(&facts));
    assert_eq!(answer, Err(Refusal::NoRule));

    let enabled_role = AssignedRole { disabled: false, ..disabled_role };
    user.roles = UserRoles::new(false, [enabled_role]);
    for operation in [Read, Report] {
        let answer = decide((&user, &invoice, &rules), operation, Target::Record(&facts));
        assert_eq!(answer, Err(Refusal::NoRule), "{operation:?}");
    }
}

#[test]
fn submit_cancel_and_amend_need_a_submittable_record_type() {
    let company = crate::company();
    let rules = [PermissionRule::new("Manager", &PermissionType::ALL)];
    let user = actor(&["Manager"], vec![]);
    for operation in [Submit, Cancel, Amend] {
        let facts = company_row(COMPANY_A);
        let answer = decide((&user, &company, &rules), operation, Target::Record(&facts));
        assert_eq!(answer, Err(Refusal::NotSubmittable), "{operation:?}");
    }
}

#[test]
fn owner_rules_hold_on_owned_records_only() {
    let invoice = invoice();
    let rules = [PermissionRule::new(ALL_ROLE, &[Read, Write, Create, Delete]).if_owner()];
    let user = actor(&[], vec![]);
    let access = (&user, &invoice, &rules[..]);
    let owned = invoice_of(INVOICE_A, None).owned_by(USER);
    let not_owned = invoice_of(INVOICE_A, None).owned_by(OTHER_USER);
    let unknown = invoice_of(INVOICE_A, None);
    assert_eq!(decide(access, Write, Target::Record(&owned)), Ok(()));
    assert_eq!(decide(access, Delete, Target::Record(&not_owned)), Err(Refusal::NotOwner));
    assert_eq!(decide(access, Read, Target::Record(&unknown)), Err(Refusal::OwnerUnknown));
    // Create is never limited to owners: whoever creates a record owns it.
    let new = RecordFacts::new_record().link("company", None);
    assert_eq!(decide(access, Create, Target::Record(&new)), Ok(()));
    // On the type, an owner-only read still lets the user list (their own records only).
    assert_eq!(decide(access, Read, Target::RecordType), Ok(()));
    let filter = Access { actor: &user, record_type: &invoice, rules: &rules }.list_filter();
    assert_eq!(filter, Ok(RowFilter::Nothing));
}

#[test]
fn an_owner_outside_their_user_permissions_keeps_only_the_owner_rights() {
    let invoice = invoice();
    let rules = [
        PermissionRule::new("Clerk", &[Read]),
        PermissionRule::new(ALL_ROLE, &[Read, Write]).if_owner(),
    ];
    let user = actor(&["Clerk"], only_company(COMPANY_A, Applicability::AllRecordTypes));
    let access = (&user, &invoice, &rules[..]);
    let owned_elsewhere = invoice_of(INVOICE_B, Some(COMPANY_B)).owned_by(USER);
    assert_eq!(decide(access, Write, Target::Record(&owned_elsewhere)), Ok(()));
    let refused = Err(Refusal::RestrictedLink { field: "company".to_owned() });
    assert_eq!(decide(access, Read, Target::Record(&owned_elsewhere)), refused);
}

#[test]
fn a_user_restricted_to_one_company_cannot_reach_another() {
    let company = crate::company();
    let rules = company.permissions.clone();
    let user = actor(&["Accounts Manager"], only_company(COMPANY_A, Applicability::AllRecordTypes));
    let access = (&user, &company, &rules[..]);
    // The server resolves a name to the id before deciding, so by id and by name reach the same
    // facts; `erpcraft-db/tests/roles_permissions.rs` checks both paths against Postgres.
    for operation in [Read, Write, Delete] {
        let other = company_row(COMPANY_B);
        let own = company_row(COMPANY_A);
        let refused = decide(access, operation, Target::Record(&other));
        assert_eq!(refused, Err(Refusal::RestrictedRecord), "{operation:?}");
        assert_eq!(decide(access, operation, Target::Record(&own)), Ok(()), "{operation:?}");
    }
    let new =
        RecordFacts::new_record().link("default_currency", Some(1)).link("parent_company", None);
    assert_eq!(decide(access, Create, Target::Record(&new)), Err(Refusal::RestrictedRecord));
}

#[test]
fn a_company_restriction_follows_every_link_to_a_company() {
    let invoice = invoice();
    let rules = [PermissionRule::new("Clerk", &[Read, Write, Delete])];
    let user = actor(&["Clerk"], only_company(COMPANY_A, Applicability::AllRecordTypes));
    let access = (&user, &invoice, &rules[..]);
    let refused = Err(Refusal::RestrictedLink { field: "company".to_owned() });
    for operation in [Read, Write, Delete] {
        let other = invoice_of(INVOICE_B, Some(COMPANY_B));
        assert_eq!(decide(access, operation, Target::Record(&other)), refused, "{operation:?}");
        let own = invoice_of(INVOICE_A, Some(COMPANY_A));
        assert_eq!(decide(access, operation, Target::Record(&own)), Ok(()), "{operation:?}");
    }
    let empty = invoice_of(INVOICE_NO_COMPANY, None);
    assert_eq!(decide(access, Read, Target::Record(&empty)), Ok(()));
    let unloaded = RecordFacts::stored(INVOICE_A);
    let not_loaded = Err(Refusal::LinkNotLoaded { field: "company".to_owned() });
    assert_eq!(decide(access, Read, Target::Record(&unloaded)), not_loaded);
}

#[test]
fn a_restriction_for_one_record_type_leaves_the_others_alone() {
    let invoice = invoice();
    let company = crate::company();
    let only_invoices = Applicability::Only("invoice".to_owned());
    let user = actor(&["Accounts Manager"], only_company(COMPANY_A, only_invoices));
    let company_rules = company.permissions.clone();
    let other = company_row(COMPANY_B);
    let answer = decide((&user, &company, &company_rules), Read, Target::Record(&other));
    assert_eq!(answer, Ok(()));
    let invoice_rules = [PermissionRule::new("Accounts Manager", &[Read])];
    let other_invoice = invoice_of(INVOICE_B, Some(COMPANY_B));
    let answer = decide((&user, &invoice, &invoice_rules), Read, Target::Record(&other_invoice));
    assert_eq!(answer, Err(Refusal::RestrictedLink { field: "company".to_owned() }));
}

#[test]
fn link_restrictions_name_the_restricted_links_with_their_allowed_ids() {
    let company = crate::company();
    let both = [only_company(COMPANY_B, only_all()), only_company(COMPANY_A, only_all())].concat();
    let restrictions = link_restrictions(&both, &company);
    let expected = LinkRestriction {
        field: "parent_company".to_owned(),
        target: "company".to_owned(),
        allowed: vec![COMPANY_A, COMPANY_B],
    };
    assert_eq!(restrictions, std::slice::from_ref(&expected));
    assert!(expected.allows(COMPANY_A) && !expected.allows(INVOICE_A));
    let elsewhere = only_company(COMPANY_A, Applicability::Only("invoice".to_owned()));
    assert!(link_restrictions(&elsewhere, &company).is_empty());
    assert!(link_restrictions(&[], &invoice()).is_empty());
}

#[test]
fn a_rows_link_is_allowed_by_the_restrictions_on_the_parents_record_type() {
    let invoice = invoice();
    let restricted = only_company(COMPANY_A, only_all());
    assert!(row_link_allowed(&restricted, &invoice, ("company", COMPANY_A)));
    assert!(!row_link_allowed(&restricted, &invoice, ("company", COMPANY_B)));
    // Restricted on companies only: a row's link to another record type is free.
    assert!(row_link_allowed(&restricted, &invoice, ("currency", COMPANY_B)));
    // A restriction that applies on another record type leaves an invoice's rows alone.
    let elsewhere = only_company(COMPANY_A, Applicability::Only("company".to_owned()));
    assert!(row_link_allowed(&elsewhere, &invoice, ("company", COMPANY_B)));
    let on_invoices = only_company(COMPANY_A, Applicability::Only("invoice".to_owned()));
    assert!(!row_link_allowed(&on_invoices, &invoice, ("company", COMPANY_B)));
    assert!(row_link_allowed(&[], &invoice, ("company", COMPANY_B)));
}

fn only_all() -> Applicability {
    Applicability::AllRecordTypes
}

/// A small fixed world: users, the invoice rules, and invoice rows. For every user and row, the
/// list filter lists the row exactly when reading the row alone is allowed.
#[test]
fn the_list_filter_and_the_single_record_decision_agree() {
    let invoice = invoice();
    let rules = [
        PermissionRule::new("Clerk", &[Read, Write]),
        PermissionRule::new("Owner Reader", &[Read]).if_owner(),
    ];
    let users = [
        actor(&["Clerk"], vec![]),
        actor(&["Clerk"], only_company(COMPANY_A, Applicability::AllRecordTypes)),
        actor(&["Clerk"], only_company(COMPANY_A, Applicability::Only("invoice".to_owned()))),
        actor(&["Clerk"], only_company(COMPANY_A, Applicability::Only("journal".to_owned()))),
        actor(&["Clerk"], self_restriction(INVOICE_B)),
        actor(&["Owner Reader"], vec![]),
        actor(&[], vec![]),
        Actor { roles: UserRoles::none(), ..actor(&["Clerk"], vec![]) },
    ];
    let rows = [
        invoice_of(INVOICE_A, Some(COMPANY_A)),
        invoice_of(INVOICE_B, Some(COMPANY_B)),
        invoice_of(INVOICE_NO_COMPANY, None),
        invoice_of(INVOICE_A, Some(COMPANY_A)).owned_by(USER),
    ];
    for (index, user) in users.iter().enumerate() {
        let access = Access { actor: user, record_type: &invoice, rules: &rules };
        let filter = access.list_filter();
        for row in &rows {
            let single = access.decide(Read, Target::Record(row));
            let listed = filter.as_ref().is_ok_and(|filter| filter.matches(row));
            assert!(!listed || single.is_ok(), "user {index} lists a row it may not read: {row:?}");
            if row.owner.is_none() {
                assert_eq!(listed, single.is_ok(), "user {index}, row {row:?}");
            }
        }
    }
}

fn self_restriction(invoice: i64) -> Vec<UserPermission> {
    let applicable = Applicability::AllRecordTypes;
    vec![UserPermission { allow: "invoice".to_owned(), for_value: invoice, applicable }]
}

// `erpcraft-records` checks a change on the record type before it resolves the record's link
// names (`store/guard.rs`, `allow_type`), and lets `Refusal::RecordNeeded` through as "granted
// on the type, now decide on the record". That holds because of the decision's order, pinned
// here: asked about the record type alone, the decision answers `RecordNeeded` only if some
// enabled role of the actor has a rule for this record type granting the operation (an
// `if_owner` rule counts: it grants it to owners, decided on the record), and, for submit,
// cancel and amend, only on a submittable record type. Without such a rule it answers `NoRule`,
// whatever the actor's user permissions, which grant nothing and are read only for a record.

/// A named case: the actor and the rules, made for one operation.
type World = (&'static str, fn(PermissionType) -> (Actor, Vec<PermissionRule>));

/// Every operation but `operation`.
fn every_other(operation: PermissionType) -> Vec<PermissionType> {
    PermissionType::ALL.iter().copied().filter(|other| *other != operation).collect()
}

/// The ways an actor can be granted nothing for an operation.
const UNGRANTED: [World; 8] = [
    ("no rule at all", |_| (actor(&["Clerk"], vec![]), vec![])),
    ("a rule for every other operation", |operation| {
        (actor(&["Clerk"], vec![]), vec![PermissionRule::new("Clerk", &every_other(operation))])
    }),
    ("a rule for another role", |_| {
        (actor(&["Clerk"], vec![]), vec![PermissionRule::new("Manager", &PermissionType::ALL)])
    }),
    ("an if-owner rule for another role", |_| {
        let rule = PermissionRule::new("Manager", &PermissionType::ALL).if_owner();
        (actor(&["Clerk"], vec![]), vec![rule])
    }),
    ("an if-owner rule for every other operation", |operation| {
        let rule = PermissionRule::new(ALL_ROLE, &every_other(operation)).if_owner();
        (actor(&["Clerk"], vec![]), vec![rule])
    }),
    ("user permissions and a rule for every other operation", |operation| {
        let mut restrictions = only_company(COMPANY_A, Applicability::AllRecordTypes);
        restrictions.extend(self_restriction(INVOICE_A));
        let rule = PermissionRule::new("Clerk", &every_other(operation));
        (actor(&["Clerk"], restrictions), vec![rule])
    }),
    ("a rule for a disabled role", |_| {
        let disabled = AssignedRole { name: "Clerk".to_owned(), disabled: true };
        let user = Actor { roles: UserRoles::new(true, [disabled]), ..actor(&[], vec![]) };
        (user, vec![PermissionRule::new("Clerk", &PermissionType::ALL)])
    }),
    ("a rule for every user, the user disabled", |_| {
        let enabled = AssignedRole { name: "Clerk".to_owned(), disabled: false };
        let user = Actor { roles: UserRoles::new(false, [enabled]), ..actor(&[], vec![]) };
        (user, vec![PermissionRule::new(ALL_ROLE, &PermissionType::ALL)])
    }),
];

#[test]
fn record_needed_never_comes_back_for_an_actor_no_rule_grants_the_operation() {
    let invoice = invoice();
    for (case, world) in UNGRANTED {
        for operation in PermissionType::ALL {
            let (user, rules) = world(operation);
            let access = (&user, &invoice, &rules[..]);
            let on_type = decide(access, operation, Target::RecordType);
            assert_eq!(on_type, Err(Refusal::NoRule), "{case}: {operation:?} on the type");
            let facts = facts_for(operation);
            let on_record = decide(access, operation, Target::Record(&facts));
            assert_eq!(on_record, Err(Refusal::NoRule), "{case}: {operation:?} on a record");
        }
    }
}

/// Ways an actor can be granted an operation.
const GRANTED: [World; 3] = [
    ("a rule of the user's role", |operation| {
        (actor(&["Clerk"], vec![]), vec![PermissionRule::new("Clerk", &[operation])])
    }),
    ("an if-owner rule", |operation| {
        (actor(&[], vec![]), vec![PermissionRule::new(ALL_ROLE, &[operation]).if_owner()])
    }),
    ("a rule, with user permissions", |operation| {
        let restrictions = only_company(COMPANY_A, Applicability::AllRecordTypes);
        (actor(&["Clerk"], restrictions), vec![PermissionRule::new("Clerk", &[operation])])
    }),
];

#[test]
fn record_needed_comes_back_for_a_granted_change_on_a_type_that_allows_it() {
    let invoice = invoice();
    let company = crate::company();
    // Each change, and what Company (not submittable) answers on the type: submit, cancel and
    // amend stop before `RecordNeeded`.
    let changes = [
        (Write, Refusal::RecordNeeded),
        (Create, Refusal::RecordNeeded),
        (Delete, Refusal::RecordNeeded),
        (Submit, Refusal::NotSubmittable),
        (Cancel, Refusal::NotSubmittable),
        (Amend, Refusal::NotSubmittable),
    ];
    for (case, world) in GRANTED {
        for (operation, on_a_plain_type) in changes.clone() {
            let (user, rules) = world(operation);
            let on_invoice = decide((&user, &invoice, &rules[..]), operation, Target::RecordType);
            assert_eq!(on_invoice, Err(Refusal::RecordNeeded), "{case}: {operation:?}");
            let on_company = decide((&user, &company, &rules[..]), operation, Target::RecordType);
            assert_eq!(on_company, Err(on_a_plain_type), "{case}: {operation:?} on company");
        }
    }
}

#[test]
fn type_rights_are_the_roles_rights_without_submit_on_a_plain_type() {
    let invoice = invoice();
    let company = crate::company();
    let rules = [
        PermissionRule::new("Clerk", &[Read, Write, Submit, Cancel, Amend, Report]),
        PermissionRule::new(ALL_ROLE, &[Read, Delete]).if_owner(),
        PermissionRule::new("Manager", &PermissionType::ALL),
    ];
    let user = actor(&["Clerk"], vec![]);
    let on_invoice = Access { actor: &user, record_type: &invoice, rules: &rules }.type_rights();
    let expected = PermissionSet::of(&[Read, Write, Delete, Submit, Cancel, Amend, Report]);
    assert_eq!(on_invoice.granted, expected);
    assert_eq!(on_invoice.owner_only, PermissionSet::of(&[Delete]));
    let on_company = Access { actor: &user, record_type: &company, rules: &rules }.type_rights();
    assert_eq!(on_company.granted, PermissionSet::of(&[Read, Write, Delete, Report]));
    assert_eq!(on_company.owner_only, PermissionSet::of(&[Delete]));
}

#[test]
fn a_disabled_user_has_no_type_rights() {
    let invoice = invoice();
    let rules = [PermissionRule::new(ALL_ROLE, &[Read])];
    let mut user = actor(&[], vec![]);
    user.roles = UserRoles::new(false, []);
    let rights = Access { actor: &user, record_type: &invoice, rules: &rules }.type_rights();
    assert!(rights.granted.is_empty() && rights.owner_only.is_empty());
}
