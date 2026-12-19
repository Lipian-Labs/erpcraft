// SPDX-License-Identifier: AGPL-3.0-only
//! The shapes ERPCraft's HTTP API puts on the wire, shared by `erpcraft-server` and
//! `erpcraft-client` so the two cannot drift.
//!
//! Every response, success or failure, is one [`Envelope`]: `data`, `error` and `meta`, each
//! always present (`null` when absent). This crate is data only: no I/O, no HTTP library, and it
//! builds for native targets and `wasm32`.

mod activity;
mod attachments;
mod changes;
mod directory_sign_in;
mod envelope;
mod error;
mod feed_filter;
mod history;
mod links;
mod list;
mod meta;
mod provider_sign_in;
mod session;
mod tenant;
mod two_factor;
mod users;
mod version;
mod views;

pub use activity::{ACTIVITY_SEGMENT, ActivityEntry};
pub use attachments::{
    ATTACHMENTS_SEGMENT, AttachmentInfo, CONTENT_SEGMENT, FILES_PATH, UploadQuery,
};
pub use changes::{
    CHANGES_PATH, Change, ClientMessage, FeedCursor, MAX_SUBSCRIPTIONS, Operation, ServerMessage,
    Target,
};
pub use directory_sign_in::{DIRECTORY_SIGN_IN_PATH, DirectorySignInRequest, SignInProviderKind};
pub use envelope::{Envelope, Meta};
pub use error::{ApiError, ErrorCode, ErrorDetail};
pub use feed_filter::{FieldFilter, FilterOp, MAX_FILTER_VALUES, MAX_FILTERS};
pub use history::{HISTORY_SEGMENT, HistoryActor, HistoryEntry};
pub use links::LINKS_KEY;
pub use list::{DEFAULT_LIMIT, ListQuery, MAX_FILTERS_LENGTH, MAX_LIMIT};
pub use meta::{
    FieldAccess, RECORD_TYPES_PATH, RecordTypeDescription, RecordTypeKind, RecordTypeSummary,
    Rights, record_type_path,
};
pub use provider_sign_in::{
    CLIENT_SECRET_BYTES, FinishProviderSignIn, LOOPBACK_PATH, PROVIDER_CALLBACK_PATH,
    PROVIDER_FINISH_PATH, PROVIDER_START_PATH, ProviderSignInError, ProviderSignInStarted,
    SIGN_IN_METHODS_PATH, SignInMethods, SignInMethodsRequest, SignInProvider, StartProviderSignIn,
    client_secret, code_challenge, is_client_state, is_code_challenge, is_code_verifier,
};
pub use session::{RefreshRequest, SessionResponse, SignInRequest};
pub use tenant::{InvalidTenantHeader, TENANT_HEADER, decode_tenant_name, encode_tenant_name};
pub use two_factor::{
    RecoveryCodes, SETUP_ID_FIELD, TWO_FACTOR_CONFIRM_PATH, TWO_FACTOR_DISABLE_PATH,
    TWO_FACTOR_PATH, TWO_FACTOR_RECOVERY_CODES_PATH, TWO_FACTOR_SETUP_PATH, TwoFactorCodeRequest,
    TwoFactorConfirmRequest, TwoFactorSetup, TwoFactorSetupProof, TwoFactorSetupRequest,
    TwoFactorStatus,
};
pub use users::{DISABLE_SEGMENT, NewUserRequest, PASSWORD_SEGMENT, PasswordRequest, UserType};
pub use version::{
    ETAG_HEADER, IF_MATCH_HEADER, InvalidVersion, MAX_VERSION_LENGTH, RecordVersion,
};
pub use views::{FieldKind, FormField, FormSection, FormView, ListColumn, ListView};

/// A record as it travels: a JSON object keyed by field name. Link fields carry the target's
/// name (and [`LINKS_KEY`] their ids), money is a decimal string, and table fields are arrays of
/// row objects.
pub type Record = serde_json::Map<String, serde_json::Value>;

/// The header every write (`POST`, `PUT`, `PATCH`, `DELETE`) must carry: a key the client makes
/// once per intended change and repeats on every retry of it, so a retry cannot apply twice.
pub const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

/// The header that carries the request's id: sent back on every response, and taken from the
/// request when the client sets it.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// The longest idempotency key and request id accepted, in bytes; both are visible ASCII.
pub const MAX_KEY_LENGTH: usize = 128;
