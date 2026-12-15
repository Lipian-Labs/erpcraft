// SPDX-License-Identifier: AGPL-3.0-only
//! What is particular to Microsoft Entra ID: the issuer names one organisation's directory
//! (`https://login.microsoftonline.com/<directory id>/v2.0`), and its tokens carry an email
//! without saying whether it was verified, unless it is asked to say so (`xms_edov`).

use serde_json::Value;
use url::Url;

use super::claims::Claims;
use crate::address::is_this_machine;

/// Where Entra ID issues tokens: the global service, and the separate ones for the United
/// States' government and for China.
const ENTRA_HOSTS: [&str; 3] =
    ["login.microsoftonline.com", "login.microsoftonline.us", "login.partner.microsoftonline.cn"];

/// The last part of an issuer of the second version of the endpoint, the one supported.
const VERSION: &str = "v2.0";

/// Characters in a directory id: 32 hexadecimal digits and 4 hyphens.
const DIRECTORY_ID_CHARS: usize = 36;

/// The directory `issuer` names, if it is of Entra ID's form.
pub(super) fn directory_of(issuer: &str) -> Option<String> {
    let url = Url::parse(issuer).ok()?;
    let mut parts = url.path_segments()?;
    let directory = parts.next()?;
    let is_id = directory.len() == DIRECTORY_ID_CHARS
        && directory.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    let is_whole = parts.next() == Some(VERSION) && parts.next().is_none();
    (is_id && is_whole).then(|| directory.to_owned())
}

/// Whether `issuer` says an email is verified in Entra ID's own way ([`says_domain_is_verified`])
/// and not with `email_verified`: one organisation's directory there (or the tests' provider, on
/// this machine).
pub(super) fn says_it_entras_way(issuer: &str) -> bool {
    let is_entra = Url::parse(issuer).is_ok_and(|url| {
        url.host_str().is_some_and(|host| ENTRA_HOSTS.contains(&host)) || is_this_machine(&url)
    });
    is_entra && directory_of(issuer).is_some()
}

/// Whether the token says its email's domain is verified (`xms_edov`, an optional claim, which
/// Entra ID has written as a boolean, a number and a text). A token that does not say counts as
/// "no": for an application of one directory, which ERPCraft's is, Entra ID puts emails of
/// unverified domains in its tokens, and a guest's email is set in their own organisation.
pub(super) fn says_domain_is_verified(claims: &Claims) -> bool {
    match &claims.xms_edov {
        Some(Value::Bool(verified)) => *verified,
        Some(Value::Number(number)) => number.as_i64() == Some(1),
        Some(Value::String(text)) => text == "1" || text.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const DIRECTORY: &str = "8eaef023-2b34-4da1-9baa-8bc8c9d6a490";

    #[test]
    fn an_entra_issuer_names_one_directory() {
        let issuer = format!("https://login.microsoftonline.com/{DIRECTORY}/v2.0");
        assert_eq!(directory_of(&issuer).as_deref(), Some(DIRECTORY));
        for other in [
            "https://login.microsoftonline.com/common/v2.0".to_owned(),
            "https://login.microsoftonline.com/organizations/v2.0".to_owned(),
            format!("https://login.microsoftonline.com/{DIRECTORY}"),
            format!("https://login.microsoftonline.com/{DIRECTORY}/v2.0/"),
            format!("https://sts.windows.net/{DIRECTORY}/"),
            "https://accounts.google.com".to_owned(),
        ] {
            assert_eq!(directory_of(&other), None, "{other}");
        }
    }

    #[test]
    fn only_a_directory_at_entra_says_it_its_own_way() {
        let at = |host: &str| format!("https://{host}/{DIRECTORY}/v2.0");
        assert!(says_it_entras_way(&at("login.microsoftonline.com")));
        assert!(!says_it_entras_way(&at("login.microsoftonline.com.example.com")));
        assert!(!says_it_entras_way(&at("id.example.com")));
        assert!(!says_it_entras_way("https://login.microsoftonline.com/common/v2.0"));
    }

    #[test]
    fn a_domain_is_verified_only_when_the_token_says_so_however_it_is_written() {
        let says =
            |value| says_domain_is_verified(&Claims { xms_edov: value, ..Claims::default() });
        for verified in [json!(true), json!(1), json!("1"), json!("true")] {
            assert!(says(Some(verified.clone())), "{verified}");
        }
        for not in [json!(false), json!(0), json!("0"), json!("false"), json!([]), json!(null)] {
            assert!(!says(Some(not.clone())), "{not}");
        }
        assert!(!says(None));
    }
}
