// SPDX-License-Identifier: AGPL-3.0-only
//! `cargo xtask docs`: builds the docs site in `site/` and, with `--serve`, serves it.

mod assemble;
mod build;
mod options;
mod run;
mod serve;
mod site_build;
mod tools;
mod wrap;
mod wsl;

pub(crate) use run::run;
pub(crate) use wrap::WrapError;
