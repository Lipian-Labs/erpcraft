// SPDX-License-Identifier: AGPL-3.0-only
//! Turns the pages plasTeX and Quarto wrote into records the docs site's Astro build reads
//! (`README.md` in this folder says how).

mod blueprint;
mod contents;
mod error;
mod facts;
mod files;
mod head;
mod html_text;
mod lean_links;
mod lean_names;
mod page;
mod percent;
mod references;
mod report;
mod scan;
mod site;

pub(crate) use error::WrapError;
pub(crate) use site::{Sources, write_records};
