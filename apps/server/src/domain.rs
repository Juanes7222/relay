use serde::{Deserialize, Serialize};

use crate::error::{ApiError, Result};

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[repr(i16)]
pub(crate) enum Role {
    Member = 0,
    Admin = 1,
    Owner = 2,
}

impl Role {
    pub(crate) fn require_manager(self) -> Result<()> {
        if self >= Self::Admin {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }

    pub(crate) fn require_owner(self) -> Result<()> {
        if self == Self::Owner {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }

    pub(crate) fn may_remove(self, target: Self) -> bool {
        self >= Self::Admin && self > target
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[repr(i16)]
pub(crate) enum ChannelKind {
    Text = 0,
    Voice = 1,
}

pub(crate) fn username(value: &str) -> Result<String> {
    if (3..=32).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(ApiError::Invalid("invalid_username"))
    }
}

pub(crate) fn name(value: &str) -> Result<&str> {
    let value = value.trim();
    if (1..=80).contains(&value.chars().count()) && !value.chars().any(char::is_control) {
        Ok(value)
    } else {
        Err(ApiError::Invalid("invalid_name"))
    }
}

pub(crate) fn password(value: &str) -> Result<()> {
    if value.len() <= 1024 && value.chars().take(15).count() >= 15 {
        Ok(())
    } else {
        Err(ApiError::Invalid("invalid_password"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_credentials_are_bounded() {
        assert_eq!(username("Alice_01").unwrap(), "alice_01");
        assert!(username(" alice ").is_err());
        assert!(username("álîçe").is_err());
        assert_eq!(name(" Voice lounge ").unwrap(), "Voice lounge");
        assert!(name("lounge\u{0000}").is_err());
        assert!(password("short").is_err());
        assert!(password(&"é".repeat(15)).is_ok());
        assert!(password(&"x".repeat(1025)).is_err());
    }

    #[test]
    fn administrators_cannot_remove_peers_or_owners() {
        assert!(Role::Admin.may_remove(Role::Member));
        assert!(!Role::Admin.may_remove(Role::Admin));
        assert!(!Role::Admin.may_remove(Role::Owner));
        assert!(Role::Owner.may_remove(Role::Admin));
        assert!(!Role::Member.may_remove(Role::Member));
    }
}
