// SPDX-License-Identifier: AGPL-3.0-only
//! Where the user routes live: the paths the route table gives the `user` record type, with the
//! password, disable and activity segments after a user's path (activity after the path by id
//! too), and the generic record operation the user routes stand in for, which the route table
//! leaves out.

use erpcraft_api::{ACTIVITY_SEGMENT, DISABLE_SEGMENT, PASSWORD_SEGMENT};
use erpcraft_meta::Operation;

use crate::records::{RouteTable, RouteTarget};

/// The User record type, by its name in the schema.
pub(crate) const USER_RECORD_TYPE: &str = "user";

/// The generic record operations the user routes replace, by record type: `POST` on the users'
/// collection creates through erpcraft-auth instead, so the route table leaves the generic
/// create out (a path takes one handler per method). Replace and update stay generic: the
/// record store refuses them for users, and no user route takes `PUT` or `PATCH` on those paths.
const REPLACED: [(&str, Operation); 1] = [(USER_RECORD_TYPE, Operation::Create)];

/// `true` when the user routes serve `operation` on `record_type` and the generic record route
/// must not be mounted.
pub(crate) fn is_replaced(record_type: &str, operation: Operation) -> bool {
    REPLACED.iter().any(|(replaced, served)| *replaced == record_type && *served == operation)
}

/// The user routes' paths, templates as Axum matches them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserPaths {
    /// The users' collection (`/api/v1/users`): `POST` creates.
    pub(crate) collection: String,
    /// One user's password (`/api/v1/users/{name}/password`): `PUT` sets it.
    pub(crate) password: String,
    /// One user's disabling (`/api/v1/users/{name}/disable`): `POST` disables them.
    pub(crate) disable: String,
    /// One user's activity by name (`/api/v1/users/{name}/activity`): `GET` reads it.
    pub(crate) activity: String,
    /// One user's activity by id (`/api/v1/users/by-id/{id}/activity`), when users have a path
    /// by id.
    pub(crate) id_activity: Option<String>,
}

impl UserPaths {
    /// The paths of `table`'s `user` record type, or `None` if its schema has none.
    pub(crate) fn of(table: &RouteTable) -> Option<Self> {
        let is_collection = |target: &RouteTarget| {
            target.record_type == USER_RECORD_TYPE && target.item_key.is_none()
        };
        let (collection, target) = table.iter().find(|(_, target)| is_collection(target))?;
        Some(Self {
            collection: collection.to_owned(),
            password: format!("{}/{PASSWORD_SEGMENT}", target.item_path),
            disable: format!("{}/{DISABLE_SEGMENT}", target.item_path),
            activity: format!("{}/{ACTIVITY_SEGMENT}", target.item_path),
            id_activity: target
                .id_item_path
                .as_ref()
                .map(|path| format!("{path}/{ACTIVITY_SEGMENT}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> RouteTable {
        RouteTable::build(&erpcraft_core::platform_schema().unwrap()).unwrap()
    }

    #[test]
    fn the_user_paths_follow_the_route_table() {
        let paths = UserPaths::of(&table()).unwrap();
        let expected = UserPaths {
            collection: "/api/v1/users".to_owned(),
            password: "/api/v1/users/{name}/password".to_owned(),
            disable: "/api/v1/users/{name}/disable".to_owned(),
            activity: "/api/v1/users/{name}/activity".to_owned(),
            id_activity: Some("/api/v1/users/by-id/{id}/activity".to_owned()),
        };
        assert_eq!(paths, expected);
    }

    #[test]
    fn the_table_leaves_out_only_the_generic_create_of_users() {
        let table = table();
        let users = table.get("/api/v1/users").unwrap();
        assert_eq!(users.status_of(Operation::Create), None);
        assert!(users.status_of(Operation::List).is_some());
        let user = table.get("/api/v1/users/{name}").unwrap();
        assert!(user.status_of(Operation::Read).is_some());
        assert!(user.status_of(Operation::Delete).is_some());
        let companies = table.get("/api/v1/companies").unwrap();
        assert!(companies.status_of(Operation::Create).is_some());
    }

    #[test]
    fn only_the_create_of_users_is_replaced() {
        assert!(is_replaced("user", Operation::Create));
        assert!(!is_replaced("user", Operation::Update));
        assert!(!is_replaced("user", Operation::List));
        assert!(!is_replaced("company", Operation::Create));
    }
}
