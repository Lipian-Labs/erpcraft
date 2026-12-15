// SPDX-License-Identifier: AGPL-3.0-only
//! Which issuers a tenant may trust, and the claim that names an account at each.
//!
//! An issuer is compared byte for byte with the one in the provider's ID tokens, so it is kept as
//! typed, and refused when a URL parser would write it in another way (upper case in the host, a
//! default port, `..`): such a text could never match.

use url::{Host, Url};

use super::field_error::ProviderFieldError;
use super::types::SubjectClaim;

/// The longest issuer `sign_in_providers.issuer` holds.
const MAX_ISSUER_CHARS: usize = 255;

/// Microsoft Entra ID's hosts: the global service, and the separate ones for the United States'
/// government and for China. `erpcraft-oidc` (`token/directory.rs`) knows the same three.
const ENTRA_HOSTS: [&str; 3] =
    ["login.microsoftonline.com", "login.microsoftonline.us", "login.partner.microsoftonline.cn"];

/// What people call Entra ID's accounts.
const ENTRA_LABEL: &str = "Microsoft";

/// The first path segments, on Entra's hosts, that stand for more than one organisation. The last
/// is the directory id of all personal accounts, what `consumers` stands for.
const ENTRA_SHARED: [&str; 4] =
    ["common", "organizations", "consumers", "9188040d-6c67-4c5b-b112-36a304b66dad"];

/// The claim that names an account at `issuer`, once the issuer is one a tenant may trust.
///
/// # Errors
/// [`ProviderFieldError::Issuer`] or [`ProviderFieldError::SharedIssuer`].
pub(super) fn check_issuer(issuer: &str) -> Result<SubjectClaim, ProviderFieldError> {
    let url = Url::parse(issuer).map_err(|_| ProviderFieldError::Issuer)?;
    let is_plain = url.query().is_none() && url.fragment().is_none() && !issuer.contains('@');
    if !(is_plain && is_written_as_parsed(issuer, &url) && is_protected(&url)) {
        return Err(ProviderFieldError::Issuer);
    }
    if issuer.chars().count() > MAX_ISSUER_CHARS {
        return Err(ProviderFieldError::Issuer);
    }
    if !url.host_str().is_some_and(is_entra) {
        return Ok(SubjectClaim::Sub);
    }
    let directory = url.path_segments().and_then(|mut segments| segments.next()).unwrap_or("");
    if ENTRA_SHARED.iter().any(|shared| shared.eq_ignore_ascii_case(directory)) {
        return Err(ProviderFieldError::SharedIssuer);
    }
    Ok(SubjectClaim::Oid)
}

/// What people call the provider at `issuer` when nobody has said: "Microsoft" for Entra ID,
/// otherwise its host. `None` for text that is no URL.
pub(super) fn default_label(issuer: &str) -> Option<String> {
    let url = Url::parse(issuer).ok()?;
    let host = url.host_str()?;
    Some(if is_entra(host) { ENTRA_LABEL.to_owned() } else { host.to_owned() })
}

/// Whether `host` is one of Entra ID's.
fn is_entra(host: &str) -> bool {
    ENTRA_HOSTS.contains(&host)
}

/// Whether the parser would write `url` as it was typed, but for the `/` it adds to a bare host.
fn is_written_as_parsed(issuer: &str, url: &Url) -> bool {
    let parsed = url.as_str();
    parsed == issuer || (url.path() == "/" && parsed.strip_suffix('/') == Some(issuer))
}

/// Whether nobody on the way can change what `url` answers: https, or http on this machine.
fn is_protected(url: &Url) -> bool {
    match url.scheme() {
        "https" => url.host().is_some(),
        "http" => match url.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(address)) => address == std::net::Ipv4Addr::LOCALHOST,
            Some(Host::Ipv6(address)) => address == std::net::Ipv6Addr::LOCALHOST,
            None => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entra_directory_is_named_by_oid_and_any_other_provider_by_sub() {
        for host in [
            "login.microsoftonline.com",
            "login.microsoftonline.us",
            "login.partner.microsoftonline.cn",
        ] {
            let entra = format!("https://{host}/5f0c1d8e-0000-4000-8000-000000000001/v2.0");
            assert_eq!(check_issuer(&entra), Ok(SubjectClaim::Oid), "{host}");
            let shared = format!("https://{host}/common/v2.0");
            assert_eq!(check_issuer(&shared), Err(ProviderFieldError::SharedIssuer), "{host}");
        }
        for other in [
            "https://accounts.example.com",
            "https://id.example/realms/acme",
            "https://id.example:8443/",
            "https://login.microsoftonline.com.example/common",
            "http://127.0.0.1:8080/realms/acme",
            "http://localhost:8080",
            "http://[::1]:8080",
        ] {
            assert_eq!(check_issuer(other), Ok(SubjectClaim::Sub), "{other}");
        }
    }

    #[test]
    fn a_provider_nobody_named_is_called_microsoft_or_its_host() {
        let entra = "https://login.microsoftonline.com/5f0c1d8e-0000-4000-8000-000000000001/v2.0";
        assert_eq!(default_label(entra).as_deref(), Some("Microsoft"));
        assert_eq!(default_label("https://id.example:8443/a").as_deref(), Some("id.example"));
        assert_eq!(default_label("id.example"), None);
    }

    #[test]
    fn an_issuer_that_takes_any_organisation_is_refused() {
        for directory in [
            "common",
            "organizations",
            "consumers",
            "Common",
            "9188040d-6c67-4c5b-b112-36a304b66dad",
        ] {
            let issuer = format!("https://login.microsoftonline.com/{directory}/v2.0");
            assert_eq!(check_issuer(&issuer), Err(ProviderFieldError::SharedIssuer), "{issuer}");
        }
    }

    #[test]
    fn an_issuer_that_is_not_a_plain_https_url_is_refused() {
        let long = format!("https://id.example/{}", "a".repeat(237));
        for refused in [
            "",
            "id.example",
            "http://id.example",
            "http://127.0.0.2",
            "http://localhost.example",
            "ftp://id.example",
            "https://id.example/?tenant=1",
            "https://id.example/#a",
            "https://ana@id.example",
            "https://ID.example",
            "https://id.example:443",
            "https://id.example/a/../b",
            " https://id.example",
            "https://id.example ",
            &long,
        ] {
            assert_eq!(check_issuer(refused), Err(ProviderFieldError::Issuer), "{refused:?}");
        }
        // 19 characters before the path's text: 236 more make the longest.
        let longest = format!("https://id.example/{}", "a".repeat(236));
        assert_eq!(check_issuer(&longest), Ok(SubjectClaim::Sub));
    }
}
