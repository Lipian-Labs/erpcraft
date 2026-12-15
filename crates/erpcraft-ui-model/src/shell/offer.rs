// SPDX-License-Identifier: AGPL-3.0-only
//! How a screen lists its actions, and the rule every screen shares: while a request is out,
//! only Back, Sign out and Cancel can be used.

use erpcraft_api::Rights;

use crate::{Action, ActionState};

use super::text;

/// Whether `action` may be used while a request is out.
pub(super) fn usable_while_busy(action: Action) -> bool {
    matches!(action, Action::Back | Action::SignOut | Action::Cancel)
}

/// `action` as listed: enabled when the screen is `ready` for it and no request it cannot
/// interrupt is out.
pub(super) fn offer(action: Action, ready: bool, busy: bool) -> ActionState {
    let enabled = ready && (!busy || usable_while_busy(action));
    ActionState { action, label: text::action_label(action).to_owned(), enabled }
}

/// The rights that allow something today: those granted, less those only owner rules grant
/// (records have no owner yet, so an owner-only right allows nothing).
pub(super) fn effective(rights: Rights, owner_only: Rights) -> Rights {
    Rights {
        read: rights.read && !owner_only.read,
        write: rights.write && !owner_only.write,
        create: rights.create && !owner_only.create,
        delete: rights.delete && !owner_only.delete,
        submit: rights.submit && !owner_only.submit,
        cancel: rights.cancel && !owner_only.cancel,
        amend: rights.amend && !owner_only.amend,
        report: rights.report && !owner_only.report,
        export: rights.export && !owner_only.export,
    }
}
