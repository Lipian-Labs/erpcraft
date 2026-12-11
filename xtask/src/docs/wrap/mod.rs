// SPDX-License-Identifier: AGPL-3.0-only
//! Gives every page of the assembled docs site the same header, contents menu, styles and
//! scripts (`README.md` in this folder says how).

mod blueprint;
mod chrome;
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
mod site_pages;

pub(crate) use error::WrapError;
pub(crate) use site::wrap_site;
