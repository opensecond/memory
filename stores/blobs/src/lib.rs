//! Pluggable object storage (`local` safe filesystem + S3-compatible provider configs),
//! ref-counted `resource://` blob catalog, `STORAGE_ALLOW_LIST` policy, IAM-role-theft guard,
//! and HMAC-SHA256 presigned download URLs for `opensecond-memory`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use hmac::{Hmac, Mac};
use opensecond_memory_sdk::{BlobBackendKind, BlobRef, BlobStore, MemoryError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// Provider allowlist governing which [`BlobBackendKind`]s tenants may register or use
/// (mirrors `STORAGE_ALLOW_LIST`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageAllowlist {
    allowed: BTreeSet<BlobBackendKind>,
}

impl StorageAllowlist {
    /// Allows every supported backend kind.
    #[must_use]
    pub fn allow_all() -> Self {
        Self {
            allowed: BTreeSet::from([
                BlobBackendKind::Local,
                BlobBackendKind::S3,
                BlobBackendKind::Minio,
                BlobBackendKind::R2,
                BlobBackendKind::Gcs,
                BlobBackendKind::Oss,
                BlobBackendKind::Cos,
                BlobBackendKind::Azure,
            ]),
        }
    }

    /// Parses a comma-separated allowlist (e.g. `"local,s3,minio"`). Empty input allows all.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if any entry is not a known provider slug.
    pub fn parse_csv(raw: &str) -> Result<Self, MemoryError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Self::allow_all());
        }
        let mut allowed = BTreeSet::new();
        for part in trimmed.split(',') {
            let item = part.trim();
            if !item.is_empty() {
                allowed.insert(BlobBackendKind::parse(item)?);
            }
        }
        if allowed.is_empty() {
            return Ok(Self::allow_all());
        }
        Ok(Self { allowed })
    }

    /// Returns `true` if `kind` is permitted by this allowlist.
    #[must_use]
    pub fn is_allowed(&self, kind: BlobBackendKind) -> bool {
        self.allowed.contains(&kind)
    }

    /// Validates that `kind` is permitted.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if `kind` is disallowed.
    pub fn require(&self, kind: BlobBackendKind) -> Result<(), MemoryError> {
        if self.is_allowed(kind) {
            Ok(())
        } else {
            Err(MemoryError::PermissionDenied(format!(
                "storage backend '{}' is blocked by STORAGE_ALLOW_LIST",
                kind.as_str()
            )))
        }
    }
}

/// Configuration for an S3-compatible / cloud object-storage backend (`s3`, `minio`, `r2`, `gcs`,
/// `oss`, `cos`, `azure`) with explicit IAM-role-theft protection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectStorageConfig {
    /// Backend identifier.
    pub backend_id: String,
    /// Provider kind.
    pub kind: BlobBackendKind,
    /// Endpoint URL (e.g. `https://s3.us-east-1.amazonaws.com` or `http://minio:9000`).
    pub endpoint: String,
    /// Bucket or container name.
    pub bucket: String,
    /// Optional region string.
    #[serde(default)]
    pub region: String,
    /// Optional key prefix inside the bucket (validated against traversal).
    #[serde(default)]
    pub path_prefix: String,
    /// Whether to use path-style URLs (`http://endpoint/bucket/key`).
    #[serde(default)]
    pub force_path_style: bool,
    /// Whether explicit access credentials were supplied (vs ambient cloud IAM role).
    #[serde(default)]
    pub has_explicit_credentials: bool,
    /// Whether this config originated from the host deployment environment (vs tenant input).
    #[serde(default)]
    pub is_deployment_env_origin: bool,
}

impl ObjectStorageConfig {
    /// Validates prefix safety, provider allowlist, and IAM-role-theft prevention.
    ///
    /// Ambient cloud IAM credential chains are strictly forbidden for tenant-supplied S3
    /// destinations so a tenant cannot point an S3 backend at an attacker endpoint or another
    /// bucket and exfiltrate the host node's IAM role credentials.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] or [`MemoryError::InvalidInput`] on violation.
    pub fn validate(&self, allowlist: &StorageAllowlist) -> Result<(), MemoryError> {
        allowlist.require(self.kind)?;
        if self.backend_id.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "backend_id cannot be empty".to_owned(),
            ));
        }
        if self.kind != BlobBackendKind::Local {
            if self.bucket.trim().is_empty() {
                return Err(MemoryError::InvalidInput(
                    "bucket cannot be empty for cloud object storage".to_owned(),
                ));
            }
            if self.endpoint.trim().is_empty() {
                return Err(MemoryError::InvalidInput(
                    "endpoint cannot be empty for cloud object storage".to_owned(),
                ));
            }
            if !self.has_explicit_credentials && !self.is_deployment_env_origin {
                return Err(MemoryError::PermissionDenied(
                    "tenant-defined cloud storage must supply explicit credentials (ambient IAM role forbidden)".to_owned(),
                ));
            }
        }
        if !self.path_prefix.is_empty() {
            validate_relative_key(&self.path_prefix)?;
        }
        Ok(())
    }
}

/// Validates a relative object key against empty paths, leading slashes, NUL bytes, and `..`
/// traversal segments.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `key` attempts path escape or is malformed.
pub fn validate_relative_key(key: &str) -> Result<PathBuf, MemoryError> {
    if key.is_empty() || key.contains('\0') || key.starts_with('/') || key.starts_with('\\') {
        return Err(MemoryError::InvalidInput(format!(
            "invalid relative object key '{key}'"
        )));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(key).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.contains('\\') || s == ".." {
                    return Err(MemoryError::InvalidInput(format!(
                        "object key '{key}' contains forbidden segment"
                    )));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(MemoryError::InvalidInput(format!(
                    "object key '{key}' escapes storage root"
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(MemoryError::InvalidInput(
            "object key cannot resolve to empty path".to_owned(),
        ));
    }
    Ok(clean)
}

/// Joins a relative key strictly inside `base_dir`, preventing directory traversal escapes.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `key` escapes `base_dir`.
pub fn safe_join_under_base(base_dir: &Path, key: &str) -> Result<PathBuf, MemoryError> {
    let rel = validate_relative_key(key)?;
    Ok(base_dir.join(rel))
}

/// Computes lowercase hex SHA-256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Local filesystem [`BlobStore`] with strict path-traversal containment and atomic writes.
#[derive(Debug, Clone)]
pub struct LocalBlobStore {
    backend_id: String,
    base_dir: PathBuf,
}

impl LocalBlobStore {
    /// Creates a new local blob store rooted at `base_dir` (creating the directory if missing).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if `base_dir` cannot be created.
    pub fn open(
        backend_id: impl Into<String>,
        base_dir: impl Into<PathBuf>,
    ) -> Result<Self, MemoryError> {
        let base_dir = base_dir.into();
        fs::create_dir_all(&base_dir).map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(Self {
            backend_id: backend_id.into(),
            base_dir,
        })
    }

    /// Returns the filesystem root directory.
    #[must_use]
    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }
}

impl BlobStore for LocalBlobStore {
    fn backend_id(&self) -> &str {
        &self.backend_id
    }

    fn kind(&self) -> BlobBackendKind {
        BlobBackendKind::Local
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<String, MemoryError> {
        let target = safe_join_under_base(&self.base_dir, key)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| MemoryError::Storage(e.to_string()))?;
        }
        let tmp = target.with_extension("tmp");
        fs::write(&tmp, bytes).map_err(|e| MemoryError::Storage(e.to_string()))?;
        fs::rename(&tmp, &target).map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(key.to_owned())
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, MemoryError> {
        let target = safe_join_under_base(&self.base_dir, key)?;
        match fs::read(&target) {
            Ok(bytes) => Ok(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(MemoryError::NotFound(format!("blob '{key}' not found")))
            }
            Err(err) => Err(MemoryError::Storage(err.to_string())),
        }
    }

    fn delete(&self, key: &str) -> Result<(), MemoryError> {
        let target = safe_join_under_base(&self.base_dir, key)?;
        match fs::remove_file(&target) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(MemoryError::Storage(err.to_string())),
        }
    }

    fn exists(&self, key: &str) -> Result<bool, MemoryError> {
        let target = safe_join_under_base(&self.base_dir, key)?;
        Ok(target.is_file())
    }
}

/// Ref-counted `resource://<id>` blob catalog ensuring shared blobs are deleted from physical
/// storage only when the final owner reference is released.
#[derive(Debug, Default)]
pub struct ResourceBlobCatalog {
    entries: BTreeMap<String, BlobRef>,
    by_workspace_sha: BTreeMap<(String, String), String>,
}

impl ResourceBlobCatalog {
    /// Creates an empty in-memory resource catalog.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores `bytes` in `store` (deduplicating identical SHA-256 blobs within the same workspace)
    /// and increments the reference count.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] or [`MemoryError::InvalidInput`] on write failure.
    pub fn acquire(
        &mut self,
        store: &dyn BlobStore,
        workspace_id: &str,
        mime: &str,
        bytes: &[u8],
        now_secs: i64,
    ) -> Result<BlobRef, MemoryError> {
        let sha = sha256_hex(bytes);
        let lookup = (workspace_id.to_owned(), sha.clone());
        if let Some(existing_id) = self.by_workspace_sha.get(&lookup)
            && let Some(entry) = self.entries.get_mut(existing_id)
        {
            entry.ref_count = entry.ref_count.saturating_add(1);
            return Ok(entry.clone());
        }
        let id = format!("blob_{}", &sha[..16]);
        let object_key = format!("{workspace_id}/{}/{sha}", &sha[..2]);
        let stored_key = store.put(&object_key, bytes)?;
        let record = BlobRef {
            id: id.clone(),
            workspace_id: workspace_id.to_owned(),
            backend_id: store.backend_id().to_owned(),
            backend_kind: store.kind(),
            object_key: stored_key,
            sha256: sha,
            mime: mime.to_owned(),
            size_bytes: bytes.len() as u64,
            ref_count: 1,
            created_at: now_secs,
        };
        self.entries.insert(id.clone(), record.clone());
        self.by_workspace_sha.insert(lookup, id);
        Ok(record)
    }

    /// Releases one reference to `blob_id`. Physically deletes the object from `store` only when
    /// `ref_count` drops to zero. Returns `true` if physically deleted.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if physical deletion fails.
    pub fn release(&mut self, store: &dyn BlobStore, blob_id: &str) -> Result<bool, MemoryError> {
        let Some(entry) = self.entries.get_mut(blob_id) else {
            return Ok(false);
        };
        if entry.ref_count > 1 {
            entry.ref_count -= 1;
            return Ok(false);
        }
        let Some(removed) = self.entries.remove(blob_id) else {
            return Ok(false);
        };
        self.by_workspace_sha
            .remove(&(removed.workspace_id.clone(), removed.sha256.clone()));
        store.delete(&removed.object_key)?;
        Ok(true)
    }

    /// Returns a tracked [`BlobRef`] by ID.
    #[must_use]
    pub fn get(&self, blob_id: &str) -> Option<&BlobRef> {
        self.entries.get(blob_id)
    }
}

/// Signs an HMAC-SHA256 presigned download query signature binding `(workspace_id, blob_id, expires_at)`.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `signing_key` is shorter than 16 bytes.
pub fn sign_presigned_blob_token(
    signing_key: &[u8],
    workspace_id: &str,
    blob_id: &str,
    expires_at: i64,
) -> Result<String, MemoryError> {
    if signing_key.len() < 16 {
        return Err(MemoryError::InvalidInput(
            "signing key must be at least 16 bytes".to_owned(),
        ));
    }
    let mut mac = HmacSha256::new_from_slice(signing_key)
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    let payload = format!("osm-blob-v1|{workspace_id}|{blob_id}|{expires_at}");
    mac.update(payload.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

/// Verifies a presigned blob token in constant time and checks expiration against `now_secs`.
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] if expired or signature mismatches.
pub fn verify_presigned_blob_token(
    signing_key: &[u8],
    workspace_id: &str,
    blob_id: &str,
    expires_at: i64,
    signature_hex: &str,
    now_secs: i64,
) -> Result<(), MemoryError> {
    if now_secs > expires_at {
        return Err(MemoryError::PermissionDenied(
            "presigned blob URL has expired".to_owned(),
        ));
    }
    let expected = sign_presigned_blob_token(signing_key, workspace_id, blob_id, expires_at)?;
    let ok = expected.as_bytes().ct_eq(signature_hex.as_bytes());
    if bool::from(ok) {
        Ok(())
    } else {
        Err(MemoryError::PermissionDenied(
            "invalid presigned blob URL signature".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_blob_store_blocks_path_traversal_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalBlobStore::open("local", dir.path()).unwrap();
        assert!(store.put("../escape.txt", b"bad").is_err());
        assert!(store.put("/etc/passwd", b"bad").is_err());
        assert!(store.put("a/../../b", b"bad").is_err());

        store.put("ws1/doc/hello.txt", b"hello enterprise").unwrap();
        assert!(store.exists("ws1/doc/hello.txt").unwrap());
        assert_eq!(store.get("ws1/doc/hello.txt").unwrap(), b"hello enterprise");
        store.delete("ws1/doc/hello.txt").unwrap();
        assert!(!store.exists("ws1/doc/hello.txt").unwrap());
    }

    #[test]
    fn ref_counted_catalog_dedupes_and_only_deletes_at_zero() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalBlobStore::open("local", dir.path()).unwrap();
        let mut catalog = ResourceBlobCatalog::new();

        let b1 = catalog
            .acquire(&store, "ws1", "text/plain", b"same-content", 100)
            .unwrap();
        let b2 = catalog
            .acquire(&store, "ws1", "text/plain", b"same-content", 101)
            .unwrap();
        assert_eq!(b1.id, b2.id);
        assert_eq!(b2.ref_count, 2);

        assert!(!catalog.release(&store, &b1.id).unwrap());
        assert!(store.exists(&b1.object_key).unwrap());

        assert!(catalog.release(&store, &b1.id).unwrap());
        assert!(!store.exists(&b1.object_key).unwrap());
    }

    #[test]
    fn storage_allowlist_and_iam_role_theft_guard_enforced() {
        let allow = StorageAllowlist::parse_csv("local,minio").unwrap();
        assert!(allow.is_allowed(BlobBackendKind::Local));
        assert!(!allow.is_allowed(BlobBackendKind::S3));

        let allow_all = StorageAllowlist::allow_all();
        let tenant_s3_no_creds = ObjectStorageConfig {
            backend_id: "s3-tenant".to_owned(),
            kind: BlobBackendKind::S3,
            endpoint: "https://s3.us-east-1.amazonaws.com".to_owned(),
            bucket: "target-bucket".to_owned(),
            region: "us-east-1".to_owned(),
            path_prefix: "docs".to_owned(),
            force_path_style: false,
            has_explicit_credentials: false,
            is_deployment_env_origin: false,
        };
        assert!(tenant_s3_no_creds.validate(&allow_all).is_err());

        let mut env_s3 = tenant_s3_no_creds.clone();
        env_s3.is_deployment_env_origin = true;
        assert!(env_s3.validate(&allow_all).is_ok());
    }

    #[test]
    fn presigned_blob_tokens_verify_and_expire() {
        let key = b"super-secret-signing-key-32bytes";
        let sig = sign_presigned_blob_token(key, "ws1", "blob_abc", 2000).unwrap();
        assert!(verify_presigned_blob_token(key, "ws1", "blob_abc", 2000, &sig, 1500).is_ok());
        assert!(verify_presigned_blob_token(key, "ws1", "blob_abc", 2000, &sig, 2001).is_err());
        assert!(verify_presigned_blob_token(key, "ws2", "blob_abc", 2000, &sig, 1500).is_err());
    }
}
