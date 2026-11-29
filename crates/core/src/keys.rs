//! API keys kept in the system's credential store: the login Keychain on macOS and Credential
//! Manager on Windows. The settings file never holds them.

use anyhow::{Context, Result};

/// The services Whisperstream can hold a key for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Fish,
    OpenAi,
}

impl Service {
    pub const ALL: [Service; 2] = [Service::Fish, Service::OpenAi];

    fn account(self) -> &'static str {
        match self {
            Service::Fish => "fish-audio",
            Service::OpenAi => "openai-compatible",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Service::Fish => "Fish Audio",
            Service::OpenAi => "OpenAI-compatible service",
        }
    }
}

fn entry(service: Service) -> Result<keyring::Entry> {
    keyring::Entry::new(crate::APP_NAME, service.account()).context("The system credential store is unavailable")
}

/// The saved key, if there is one. Errors reading the store count as no key.
pub fn get(service: Service) -> Option<String> {
    let value = entry(service).ok()?.get_password().ok()?;
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

pub fn set(service: Service, key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return clear(service);
    }
    entry(service)?
        .set_password(key)
        .with_context(|| format!("Could not save the {} key", service.display_name()))
}

pub fn clear(service: Service) -> Result<()> {
    match entry(service)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e).with_context(|| format!("Could not remove the {} key", service.display_name())),
    }
}

/// Last four characters, for showing that a key is saved without showing the key.
pub fn hint(key: &str) -> String {
    let tail: String = key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("•••• {tail}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn hint_shows_only_the_tail() {
        assert_eq!(super::hint("sk-abcdef1234"), "•••• 1234");
        assert_eq!(super::hint("ab"), "•••• ab");
    }
}
