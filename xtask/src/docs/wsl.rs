// SPDX-License-Identifier: AGPL-3.0-only
//! Running the TeX half of the blueprint build in WSL, for a Windows machine whose TeX and
//! leanblueprint are installed in a Linux distribution and not on Windows itself.

use std::process::{Command, Stdio};

/// Names the distribution to use; otherwise the first one that has the tools is used.
const DISTRO_VARIABLE: &str = "ERPCRAFT_WSL_DISTRO";
/// Where leanblueprint's programs are looked for in the distribution, ahead of its `PATH`
/// (`docs/site/README.md` says how to put them there).
const VENV_PATH: &str = r#"PATH="$HOME/.venvs/erpcraft-docs/bin:$PATH""#;
/// The programs the TeX half runs.
const TOOLS: &str = "command -v latexmk && command -v pdflatex && command -v plastex";

/// The shell line that runs the TeX half; `$1` is the repository's Windows path.
pub(crate) fn tex_script() -> String {
    format!(r#"cd "$(wslpath -a "$1")" && {VENV_PATH} docs/blueprint/build.sh tex"#)
}

/// The names `wsl.exe --list --quiet` printed: UTF-16, one distribution a line.
fn distro_names(listing: &[u8]) -> Vec<String> {
    let units: Vec<u16> =
        listing.as_chunks::<2>().0.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    String::from_utf16_lossy(&units)
        .lines()
        .map(|line| line.trim_matches(['\u{feff}', '\0', ' ', '\r']).to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Whether `distro` has the programs the TeX half runs.
fn has_tools(distro: &str) -> bool {
    Command::new("wsl.exe")
        .args(["-d", distro, "-e", "bash", "-lc", &format!("{VENV_PATH}; {TOOLS}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The WSL distribution to build the TeX half in, if this is Windows and one has the tools.
pub(crate) fn distro_with_tex() -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let chosen = std::env::var(DISTRO_VARIABLE).ok().filter(|chosen| !chosen.is_empty());
    let candidates = match chosen {
        Some(chosen) => vec![chosen],
        None => {
            let listing = Command::new("wsl.exe").args(["--list", "--quiet"]).output().ok()?;
            distro_names(&listing.stdout)
        }
    };
    candidates.into_iter().find(|distro| has_tools(distro))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn the_listing_is_read_as_utf16_lines() {
        let listing = utf16("\u{feff}docker-desktop\r\nUbuntu\r\n\r\n");
        assert_eq!(distro_names(&listing), ["docker-desktop", "Ubuntu"]);
        assert!(distro_names(&[]).is_empty());
    }

    #[test]
    fn the_tex_half_runs_in_the_repository_with_the_venv_first() {
        let script = tex_script();
        assert!(script.starts_with(r#"cd "$(wslpath -a "$1")""#), "{script}");
        assert!(script.ends_with("docs/blueprint/build.sh tex"), "{script}");
        assert!(script.contains(".venvs/erpcraft-docs/bin"), "{script}");
    }
}
