// SPDX-License-Identifier: AGPL-3.0-only
//! The shapes ERPCraft's HTTP API puts on the wire, shared by `erpcraft-server` and
//! `erpcraft-client` so the two cannot drift.
//!
//! Every response, success or failure, is one [`Envelope`]: `data`, `error` and `meta`, each
//! always present (`null` when absent). This crate is data only: no I/O, no HTTP library, and it
//! builds for native targets and `wasm32`.

mod attachments;
mod changes;
mod envelope;
mod error;
mod history;
mod list;
mod meta;
mod session;
mod users;
mod version;
mod views;

pub use attachments::{
    ATTACHMENTS_SEGMENT, AttachmentInfo, CONTENT_SEGMENT, FILES_PATH, UploadQuery,
};
pub use changes::{
    CHANGES_PATH, Change, ClientMessage, FeedCursor, MAX_SUBSCRIPTIONS, Operation, ServerMessage,
    Target,
};
pub use envelope::{Envelope, Meta};
pub use error::{ApiError, ErrorCode, ErrorDetail};
pub use history::{HISTORY_SEGMENT, HistoryActor, HistoryEntry};
pub use list::{DEFAULT_LIMIT, ListQuery, MAX_LIMIT};
pub use meta::{
    FieldAccess, RECORD_TYPES_PATH, RecordTypeDescription, RecordTypeKind, RecordTypeSummary,
    Rights, record_type_path,
};
pub use session::{RefreshRequest, SessionResponse, SignInRequest};
pub use users::{DISABLE_SEGMENT, NewUserRequest, PASSWORD_SEGMENT, PasswordRequest, UserType};
pub use version::{
    ETAG_HEADER, IF_MATCH_HEADER, InvalidVersion, MAX_VERSION_LENGTH, RecordVersion,
};
pub use views::{FieldKind, FormField, FormSection, FormView, ListColumn, ListView};

/// A record as it travels: a JSON object keyed by field name. Link fields carry the target's
/// name, money is a decimal string, and table fields are arrays of row objects.
pub type Record = serde_json::Map<String, serde_json::Value>;

/// The header every write (`POST`, `PUT`, `PATCH`, `DELETE`) must carry: a key the client makes
/// once per intended change and repeats on every retry of it, so a retry cannot apply twice.
pub const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

/// The header that carries the request's id: sent back on every response, and taken from the
/// request when the client sets it.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// The header that names the caller's tenant, by its name, on every request that carries a token
/// (bearer requests, refresh and sign-out): a token is only ever looked up within its tenant.
/// Sign-in names the tenant in its body instead.
pub const TENANT_HEADER: &str = "x-tenant";

/// The longest idempotency key and request id accepted, in bytes; both are visible ASCII.
pub const MAX_KEY_LENGTH: usize = 128;
