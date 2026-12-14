// SPDX-License-Identifier: AGPL-3.0-only
//! The program's exit codes, the same on every platform.

/// How the program ended. Its code is what a script sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// Done, or nothing to do.
    Success = 0,
    /// Something failed; standard error says what.
    Failure = 1,
    /// The arguments could not be read; standard error says which.
    Usage = 2,
    /// `migrate --status` found migrations not applied yet.
    Pending = 3,
    /// What `tenant create` or `user create` was asked to make already exists; nothing changed.
    AlreadyExists = 4,
}

impl Exit {
    /// The process exit code.
    pub const fn code(self) -> u8 {
        self as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_outcome_has_its_own_code() {
        let codes = [
            Exit::Success.code(),
            Exit::Failure.code(),
            Exit::Usage.code(),
            Exit::Pending.code(),
            Exit::AlreadyExists.code(),
        ];
        assert_eq!(codes, [0, 1, 2, 3, 4]);
    }
}
