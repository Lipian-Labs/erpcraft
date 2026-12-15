// SPDX-License-Identifier: AGPL-3.0-only
//! [`McpConfig`]: whether the server answers agents at `/mcp` (the Model Context Protocol), and
//! the environment variable that says so. Off by default: a server offers agents nothing until
//! someone decides it should.

use super::env::SettingsError;

/// `on` to serve `/mcp`, `off` (the default) to leave the path an ordinary 404.
const MCP: &str = "ERPCRAFT_MCP";

/// The agents' endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpConfig {
    /// Whether `/mcp` is served; `false` by default (`ERPCRAFT_MCP=on` sets it).
    pub enabled: bool,
}

impl McpConfig {
    /// Sets [`McpConfig::enabled`] from `ERPCRAFT_MCP` (`on` or `off`), read through `lookup`,
    /// which gives a variable's value by name; unset, it stays as it is.
    ///
    /// # Errors
    /// [`SettingsError::Invalid`] for any other value, a blank one included.
    pub fn read_env(
        &mut self,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(), SettingsError> {
        match lookup(MCP).as_deref().map(str::trim) {
            None => {}
            Some("on") => self.enabled = true,
            Some("off") => self.enabled = false,
            Some(_) => return Err(SettingsError::Invalid(MCP)),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: Option<&str>) -> Result<bool, SettingsError> {
        let mut config = McpConfig::default();
        config.read_env(|name| value.filter(|_| name == MCP).map(str::to_owned))?;
        Ok(config.enabled)
    }

    #[test]
    fn the_endpoint_is_off_unless_switched_on() {
        assert_eq!(read(None), Ok(false));
        assert_eq!(read(Some("off")), Ok(false));
        assert_eq!(read(Some("on")), Ok(true));
        assert_eq!(read(Some(" on ")), Ok(true));
    }

    #[test]
    fn only_on_and_off_are_taken() {
        for wrong in ["true", "ON", "yes", " ", ""] {
            assert_eq!(read(Some(wrong)), Err(SettingsError::Invalid(MCP)), "{wrong:?}");
        }
    }
}
