// SPDX-License-Identifier: AGPL-3.0-only
//! What the wrapper adds to a page's `<head>`: the theme script first, so saved settings apply
//! before the page paints, and ERPCraft's stylesheets last, after plasTeX's or Quarto's own,
//! followed by the deferred scripts: the page behaviour, the settings form, the animations and
//! the backdrop.

use super::error::WrapError;

const HEAD_START: &str = "<head>";
const HEAD_END: &str = "</head>";
/// On every page, in this order, before the page kind's own stylesheet: the fonts and the colour
/// themes first, since the rest is written in their custom properties, and the corners after the
/// chrome and code blocks whose outlines they draw.
const SHARED_STYLESHEETS: [&str; 8] = [
    "erpcraft-fonts.css",
    "erpcraft-themes.css",
    "erpcraft.css",
    "erpcraft-code.css",
    "erpcraft-chrome.css",
    "erpcraft-corners.css",
    "erpcraft-scroll.css",
    "erpcraft-backdrop.css",
];
/// Deferred, in this order, after the stylesheets: the page behaviour and the settings form
/// first, so they run as soon as the page is parsed and never wait for Motion's download; then
/// Motion and the animations made with it; then the page backdrop (which does not use Motion).
const DEFERRED_SCRIPTS: [&str; 5] = [
    "erpcraft-page.js",
    "erpcraft-settings-form.js",
    "vendor/motion/motion.js",
    "erpcraft-motion.js",
    "erpcraft-backdrop.js",
];

/// `page` with the theme script, the stylesheets (the shared ones, then `stylesheet`, the page
/// kind's own) and the deferred scripts in its head, their addresses starting with `root`.
pub(super) fn with_head(page: &str, root: &str, stylesheet: &str) -> Result<String, WrapError> {
    let script = format!(r#"<script src="{root}style/erpcraft-theme.js"></script>"#);
    let page = page.replacen(HEAD_START, &format!("{HEAD_START}\n{script}"), 1);
    if !page.contains(HEAD_END) || !page.contains(&script) {
        return Err(WrapError::Missing("<head>"));
    }
    let mut links = String::new();
    for name in SHARED_STYLESHEETS.iter().chain([&stylesheet]) {
        links.push_str(&format!(r#"<link rel="stylesheet" href="{root}style/{name}">"#));
    }
    for source in DEFERRED_SCRIPTS {
        links.push_str(&format!(r#"<script defer src="{root}style/{source}"></script>"#));
    }
    Ok(page.replacen(HEAD_END, &format!("{links}\n{HEAD_END}"), 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_script_is_first_and_erpcrafts_styles_and_scripts_are_last() {
        let page = "<html><head>\n<title>T</title>\n<link rel=\"stylesheet\" href=\"own.css\">\n</head><body></body></html>";
        let expected = concat!(
            "<html><head>\n<script src=\"../style/erpcraft-theme.js\"></script>\n<title>T</title>\n",
            "<link rel=\"stylesheet\" href=\"own.css\">\n",
            r#"<link rel="stylesheet" href="../style/erpcraft-fonts.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft-themes.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft-code.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft-chrome.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft-corners.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft-scroll.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft-backdrop.css">"#,
            r#"<link rel="stylesheet" href="../style/erpcraft-report.css">"#,
            r#"<script defer src="../style/erpcraft-page.js"></script>"#,
            r#"<script defer src="../style/erpcraft-settings-form.js"></script>"#,
            r#"<script defer src="../style/vendor/motion/motion.js"></script>"#,
            r#"<script defer src="../style/erpcraft-motion.js"></script>"#,
            r#"<script defer src="../style/erpcraft-backdrop.js"></script>"#,
            "\n</head><body></body></html>",
        );
        assert_eq!(with_head(page, "../", "erpcraft-report.css").unwrap(), expected);
    }

    #[test]
    fn a_page_without_a_head_is_refused() {
        for page in
            ["<html><body></body></html>", "<head>never closed", "<head lang=\"en\"></head>"]
        {
            let error = with_head(page, "", "erpcraft-site.css").unwrap_err();
            assert!(matches!(error, WrapError::Missing("<head>")), "{error}");
        }
    }
}
