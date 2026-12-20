//! Strict Space isolation and read-only enforcement powered by `opensecond-scope`.

use std::collections::BTreeSet;

use opensecond_scope::{ScopeLink, ScopeNode, ScopeTree};

use crate::error::MemoryError;

/// Default Space identifier when none is specified.
pub const DEFAULT_SPACE: &str = "personal";

/// Normalizes and validates a Space identifier.
///
/// Valid identifiers are 1..=64 ASCII characters, start with an ASCII alphanumeric character,
/// contain only `[a-z0-9._:/-]`, and do not contain `..` or `//`.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidSpace`] if `raw` violates naming rules.
pub fn normalize_space(raw: &str) -> Result<String, MemoryError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(MemoryError::InvalidSpace(raw.to_owned()));
    }
    if !trimmed.as_bytes()[0].is_ascii_alphanumeric() {
        return Err(MemoryError::InvalidSpace(raw.to_owned()));
    }
    if trimmed.contains("..") || trimmed.contains("//") {
        return Err(MemoryError::InvalidSpace(raw.to_owned()));
    }
    let valid_chars = trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'));
    if !valid_chars {
        return Err(MemoryError::InvalidSpace(raw.to_owned()));
    }
    Ok(trimmed)
}

/// Server-boundary access control policy enforcing Space allowlists and read-only mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessPolicy {
    allowed_spaces: Option<BTreeSet<String>>,
    default_space: String,
    readonly: bool,
}

impl AccessPolicy {
    /// Creates an unrestricted policy defaulting to `personal`.
    pub fn unrestricted(readonly: bool) -> Self {
        Self {
            allowed_spaces: None,
            default_space: DEFAULT_SPACE.to_owned(),
            readonly,
        }
    }

    /// Builds a policy from CLI/server `--space` allowlist flags and `--readonly`.
    ///
    /// When `spaces` is empty, all valid Spaces are permitted and `personal` is the default.
    /// When `spaces` is non-empty, only listed Spaces are permitted and the first becomes
    /// the default.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] if any allowlisted Space name is invalid.
    pub fn from_flags(spaces: &[String], readonly: bool) -> Result<Self, MemoryError> {
        if spaces.is_empty() {
            return Ok(Self::unrestricted(readonly));
        }
        let mut allowed = BTreeSet::new();
        let mut first = None;
        for raw in spaces {
            let norm = normalize_space(raw)?;
            if first.is_none() {
                first = Some(norm.clone());
            }
            allowed.insert(norm);
        }
        Ok(Self {
            allowed_spaces: Some(allowed),
            default_space: first.unwrap_or_else(|| DEFAULT_SPACE.to_owned()),
            readonly,
        })
    }

    /// Returns `true` when mutations are forbidden.
    pub const fn is_readonly(&self) -> bool {
        self.readonly
    }

    /// Returns the default Space used when a request omits `space`.
    pub fn default_space(&self) -> &str {
        &self.default_space
    }

    /// Returns the sorted allowlist when restricted, or `None` when unrestricted.
    pub fn allowed_spaces(&self) -> Option<Vec<String>> {
        self.allowed_spaces
            .as_ref()
            .map(|set| set.iter().cloned().collect())
    }

    /// Rejects mutating operations when `--readonly` is enabled.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ReadOnly`] if this policy is read-only.
    pub const fn check_write(&self) -> Result<(), MemoryError> {
        if self.readonly {
            return Err(MemoryError::ReadOnly);
        }
        Ok(())
    }

    /// Normalizes, defaults, and checks `requested` against the allowlist.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::SpaceForbidden`].
    pub fn resolve_space(&self, requested: Option<&str>) -> Result<String, MemoryError> {
        let space = match requested.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => normalize_space(raw)?,
            None => self.default_space.clone(),
        };
        if let Some(allowed) = &self.allowed_spaces
            && !allowed.contains(&space)
        {
            return Err(MemoryError::SpaceForbidden {
                requested: space,
                allowed: allowed.iter().cloned().collect(),
            });
        }
        Ok(space)
    }

    /// Verifies that `space_a` may read/link `space_b` using `opensecond_scope::ScopeTree`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::CrossSpaceDenied`] whenever `space_a` and `space_b` differ.
    pub fn assert_same_space(&self, space_a: &str, space_b: &str) -> Result<(), MemoryError> {
        let a = normalize_space(space_a)?;
        let b = normalize_space(space_b)?;
        let home_a = format!("{a}:home");
        let home_b = format!("{b}:home");

        let mut nodes = vec![ScopeNode::channel(home_a.clone(), a.clone())];
        let mut homes = vec![(a.clone(), home_a.clone())];
        if a != b {
            nodes.push(ScopeNode::channel(home_b.clone(), b.clone()));
            homes.push((b.clone(), home_b.clone()));
        }
        let tree: ScopeTree<String, String> = ScopeTree::with_homes(nodes, homes);
        let no_links: &[ScopeLink<String>] = &[];
        tree.check_read(&home_a, &home_b, no_links)
            .map_err(|_| MemoryError::CrossSpaceDenied { from: a, to: b })
    }

    /// Filters database Spaces through this policy without leaking disallowed Space names.
    pub fn filter_visible_spaces(&self, db_spaces: Vec<String>) -> Vec<String> {
        if let Some(allowed) = &self.allowed_spaces {
            return allowed.iter().cloned().collect();
        }
        let mut visible: BTreeSet<String> = db_spaces.into_iter().collect();
        visible.insert(DEFAULT_SPACE.to_owned());
        visible.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_space_accepts_valid_and_rejects_invalid() {
        assert_eq!(normalize_space("Personal").unwrap(), "personal");
        assert_eq!(normalize_space("client:acme").unwrap(), "client:acme");
        assert_eq!(
            normalize_space("repo/opensecond-memory").unwrap(),
            "repo/opensecond-memory"
        );
        assert!(normalize_space("").is_err());
        assert!(normalize_space("../etc").is_err());
        assert!(normalize_space("a//b").is_err());
        assert!(normalize_space("-bad").is_err());
        assert!(normalize_space("bad space").is_err());
    }

    #[test]
    fn allowlist_and_scope_isolation_enforced() {
        let policy = AccessPolicy::from_flags(&["client:acme".to_owned()], true).unwrap();
        assert_eq!(policy.default_space(), "client:acme");
        assert_eq!(policy.resolve_space(None).unwrap(), "client:acme");
        assert!(policy.resolve_space(Some("personal")).is_err());
        assert!(policy.check_write().is_err());
        assert!(policy.assert_same_space("client:acme", "personal").is_err());
        assert!(
            policy
                .assert_same_space("client:acme", "client:acme")
                .is_ok()
        );
        assert_eq!(
            policy.filter_visible_spaces(vec!["personal".to_owned(), "client:acme".to_owned()]),
            vec!["client:acme".to_owned()]
        );
    }
}
