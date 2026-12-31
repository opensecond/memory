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
    allowed_write_spaces: Option<BTreeSet<String>>,
    read_all_wildcard: bool,
    multi_space_read: bool,
    default_space: String,
    write_space: String,
    readonly: bool,
}

impl AccessPolicy {
    /// Creates an unrestricted policy defaulting to `personal`.
    pub fn unrestricted(readonly: bool) -> Self {
        Self {
            allowed_spaces: None,
            allowed_write_spaces: None,
            read_all_wildcard: false,
            multi_space_read: false,
            default_space: DEFAULT_SPACE.to_owned(),
            write_space: DEFAULT_SPACE.to_owned(),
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
        Self::from_extended_flags(spaces, &[], None, readonly)
    }

    /// Builds a policy supporting cross-project `--read-spaces` and `--write-space` routing
    /// alongside legacy `--space` allowlists and `--readonly`.
    ///
    /// - Passing `read_spaces = ["*"]` enables multi-Space recall across all Spaces in the
    ///   database (or across `--space` when `--space` is also restricting the allowlist).
    /// - Spaces added *only* via `read_spaces` (and not listed in `spaces` or `write_space`)
    ///   are readable when `spaces` is set, while writes remain restricted to `spaces` ∪
    ///   `{write_space}`.
    /// - When `read_spaces` is empty, single-Space legacy behavior is preserved identically.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] if any Space identifier is invalid.
    pub fn from_extended_flags(
        spaces: &[String],
        read_spaces: &[String],
        write_space: Option<&str>,
        readonly: bool,
    ) -> Result<Self, MemoryError> {
        let mut base_spaces = BTreeSet::new();
        let mut first_base = None;
        for raw in spaces {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let norm = normalize_space(trimmed)?;
            if first_base.is_none() {
                first_base = Some(norm.clone());
            }
            base_spaces.insert(norm);
        }

        let explicit_write = write_space
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_space)
            .transpose()?;

        let mut read_all_wildcard = false;
        let mut extra_read = BTreeSet::new();
        let mut first_read = None;
        for raw in read_spaces {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "*" {
                read_all_wildcard = true;
                continue;
            }
            let norm = normalize_space(trimmed)?;
            if first_read.is_none() {
                first_read = Some(norm.clone());
            }
            extra_read.insert(norm);
        }

        let multi_space_read = read_all_wildcard || !extra_read.is_empty();

        let default_write = explicit_write
            .clone()
            .or_else(|| first_base.clone())
            .or_else(|| first_read.clone())
            .unwrap_or_else(|| DEFAULT_SPACE.to_owned());

        let default_space = first_base
            .or_else(|| explicit_write.clone())
            .or(first_read)
            .unwrap_or_else(|| DEFAULT_SPACE.to_owned());

        let allowed_spaces =
            if base_spaces.is_empty() && (read_all_wildcard || extra_read.is_empty()) {
                None
            } else {
                let mut merged = base_spaces.clone();
                merged.extend(extra_read);
                if let Some(ws) = &explicit_write {
                    merged.insert(ws.clone());
                }
                Some(merged)
            };

        let allowed_write_spaces = if base_spaces.is_empty() {
            None
        } else {
            let mut writable = base_spaces;
            if let Some(ws) = &explicit_write {
                writable.insert(ws.clone());
            }
            Some(writable)
        };

        Ok(Self {
            allowed_spaces,
            allowed_write_spaces,
            read_all_wildcard,
            multi_space_read,
            default_space,
            write_space: default_write,
            readonly,
        })
    }

    /// Returns `true` when mutations are forbidden.
    pub const fn is_readonly(&self) -> bool {
        self.readonly
    }

    /// Returns `true` when omitted-Space recall should fan out across multiple readable Spaces.
    pub const fn is_multi_space_read(&self) -> bool {
        self.multi_space_read
    }

    /// Returns `true` when `--read-spaces '*'` wildcard read mode is active.
    pub const fn is_read_wildcard(&self) -> bool {
        self.read_all_wildcard
    }

    /// Returns the default Space used when a request omits `space`.
    pub fn default_space(&self) -> &str {
        &self.default_space
    }

    /// Returns the default target Space for write operations when `space` is omitted.
    pub fn write_space(&self) -> &str {
        &self.write_space
    }

    /// Returns the sorted allowlist when restricted, or `None` when unrestricted.
    pub fn allowed_spaces(&self) -> Option<Vec<String>> {
        self.allowed_spaces
            .as_ref()
            .map(|set| set.iter().cloned().collect())
    }

    /// Returns the sorted writable Space allowlist when restricted, or `None` when unrestricted.
    pub fn allowed_write_spaces(&self) -> Option<Vec<String>> {
        self.allowed_write_spaces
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

    /// Normalizes, defaults, and checks `requested` against the readable Space allowlist.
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

    /// Normalizes, defaults to [`Self::write_space`], and enforces both `--readonly` and
    /// writable Space allowlists.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ReadOnly`], [`MemoryError::InvalidSpace`], or
    /// [`MemoryError::SpaceForbidden`].
    pub fn resolve_write_space(&self, requested: Option<&str>) -> Result<String, MemoryError> {
        self.check_write()?;
        let space = match requested.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => normalize_space(raw)?,
            None => self.write_space.clone(),
        };
        if let Some(allowed) = &self.allowed_write_spaces
            && !allowed.contains(&space)
        {
            return Err(MemoryError::SpaceForbidden {
                requested: space,
                allowed: allowed.iter().cloned().collect(),
            });
        }
        Ok(space)
    }

    /// Resolves the ordered list of Spaces to search for a recall request.
    ///
    /// - Explicit `requested_spaces` (or `requested_space = Some("*")`) fans out across all
    ///   listed/permitted Spaces.
    /// - Explicit `requested_space = Some(s)` searches only `[s]`.
    /// - Omitting both fans out across all permitted readable Spaces when `--read-spaces` is
    ///   configured, or defaults to `[default_space]` for legacy single-Space compatibility.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::SpaceForbidden`].
    pub fn resolve_read_spaces(
        &self,
        requested_space: Option<&str>,
        requested_spaces: &[String],
        db_spaces: Vec<String>,
    ) -> Result<Vec<String>, MemoryError> {
        let trimmed_single = requested_space.map(str::trim).filter(|s| !s.is_empty());
        let has_wildcard =
            trimmed_single == Some("*") || requested_spaces.iter().any(|s| s.trim() == "*");

        if has_wildcard {
            return Ok(self.filter_visible_spaces(db_spaces));
        }

        if !requested_spaces.is_empty() {
            let mut out = Vec::new();
            let mut seen = BTreeSet::new();
            for raw in requested_spaces {
                if raw.trim().is_empty() {
                    continue;
                }
                let resolved = self.resolve_space(Some(raw))?;
                if seen.insert(resolved.clone()) {
                    out.push(resolved);
                }
            }
            if !out.is_empty() {
                return Ok(out);
            }
        }

        if let Some(single) = trimmed_single {
            return Ok(vec![self.resolve_space(Some(single))?]);
        }

        if self.multi_space_read {
            return Ok(self.filter_visible_spaces(db_spaces));
        }

        Ok(vec![self.resolve_space(None)?])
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
