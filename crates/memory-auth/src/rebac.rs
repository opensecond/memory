//! Zanzibar-style Relationship-Based Access Control (`ReBAC`) built directly on [`opensecond_rebac`].
//!
//! Models `organization`, `workspace`, `space`, `document`, `agent`, and `user` namespaces with
//! monotonic role inheritance (`owner > admin > editor > contributor > viewer`), cross-workspace
//! Space sharing, causal [`Zookie`] snapshots, and revocable attenuated share/invite links.

use opensecond_memory_sdk::MemoryError;
use opensecond_rebac::{
    EvalConfig, Evaluator, NamespaceSchema, ObjectRef, RelationName, RewriteExpr, SchemaRegistry,
    ShareGrant, ShareGrantSpec, ShareLedger, ShareTokenId, SubjectRef, TupleKey, TupleStore,
    TypeName, Zookie, hash_share_token, redeem_share, revoke_share,
};
use serde::{Deserialize, Serialize};

/// Canonical workspace membership role tier (`Viewer < Contributor < Admin < Owner`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceRole {
    /// Read-only access to workspace Spaces and runnable viewer agents.
    Viewer = 10,
    /// Create and edit own Spaces/documents/memories.
    Contributor = 20,
    /// Manage models, connectors, storage, governance, audit logs, and Space sharing.
    Admin = 30,
    /// Full workspace ownership including API keys, membership, deletion, and transfer.
    Owner = 40,
}

impl WorkspaceRole {
    /// Returns canonical relation name used in `ReBAC` tuples.
    #[must_use]
    pub const fn relation_name(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Contributor => "contributor",
            Self::Admin => "admin",
            Self::Owner => "owner",
        }
    }
}

/// Enterprise Zanzibar `ReBAC` policy engine wrapping [`opensecond_rebac`].
#[derive(Debug)]
pub struct EnterpriseRebac {
    schema: SchemaRegistry,
    store: TupleStore,
    shares: ShareLedger,
}

impl EnterpriseRebac {
    /// Initializes a new [`EnterpriseRebac`] with the built-in Enterprise Memory schema.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if schema compilation fails.
    pub fn new() -> Result<Self, MemoryError> {
        let schema = build_enterprise_schema()?;
        Ok(Self {
            schema,
            store: TupleStore::new(),
            shares: ShareLedger::new(),
        })
    }

    /// Grants a user a [`WorkspaceRole`] inside `workspace_id`, returning the causal [`Zookie`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on malformed identifiers.
    pub fn grant_workspace_role(
        &mut self,
        workspace_id: &str,
        user_id: &str,
        role: WorkspaceRole,
    ) -> Result<Zookie, MemoryError> {
        let tuple = TupleKey::parse(&format!(
            "workspace:{workspace_id}#{}@user:{user_id}",
            role.relation_name()
        ))
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        self.store
            .write([tuple], [])
            .map_err(|e| MemoryError::Storage(e.to_string()))
    }

    /// Attaches a Space to its owning workspace (`space:<id>#workspace@workspace:<ws>`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on malformed identifiers.
    pub fn bind_space_to_workspace(
        &mut self,
        space_id: &str,
        workspace_id: &str,
    ) -> Result<Zookie, MemoryError> {
        let tuple = TupleKey::parse(&format!(
            "space:{space_id}#workspace@workspace:{workspace_id}"
        ))
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        self.store
            .write([tuple], [])
            .map_err(|e| MemoryError::Storage(e.to_string()))
    }

    /// Shares `space_id` with an entire external workspace or individual user at `"viewer"` or
    /// `"editor"` relation (cross-workspace sharing equivalent to `kb_shares`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if relation is invalid.
    pub fn share_space_with_user(
        &mut self,
        space_id: &str,
        user_id: &str,
        relation: &str,
    ) -> Result<Zookie, MemoryError> {
        if relation != "viewer" && relation != "editor" {
            return Err(MemoryError::InvalidInput(format!(
                "unsupported share relation '{relation}'; expected 'viewer' or 'editor'"
            )));
        }
        let tuple = TupleKey::parse(&format!("space:{space_id}#{relation}@user:{user_id}"))
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        self.store
            .write([tuple], [])
            .map_err(|e| MemoryError::Storage(e.to_string()))
    }

    /// Evaluates whether `user_id` holds `relation` (`"can_view"`, `"can_edit"`, `"can_admin"`)
    /// on `object` (e.g. `"space:engineering"`, `"workspace:acme"`), honoring optional [`Zookie`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on invalid object/relation names.
    pub fn check(
        &self,
        user_id: &str,
        relation: &str,
        object: &str,
        zookie: Option<Zookie>,
    ) -> Result<bool, MemoryError> {
        let eval = Evaluator::new(&self.schema, EvalConfig::default())
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let subject = SubjectRef::direct("user", user_id)
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let rel =
            RelationName::new(relation).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let obj = ObjectRef::parse(object).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let outcome = eval
            .check(&self.store, &subject, &rel, &obj, zookie)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(outcome.allowed)
    }

    /// Issues an attenuated, expiring, max-use invite/share link for `object` (`"space:..."` or
    /// `"workspace:..."`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on malformed spec.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_share_link(
        &mut self,
        share_id: &str,
        raw_token: &[u8],
        object: &str,
        granted_relation: &str,
        issuer_user_id: &str,
        issued_at: u64,
        expires_at: u64,
        max_uses: u32,
    ) -> Result<(), MemoryError> {
        let grant = ShareGrant::new(ShareGrantSpec {
            id: ShareTokenId::new(share_id)
                .map_err(|e| MemoryError::InvalidInput(e.to_string()))?,
            token_digest: hash_share_token(raw_token),
            object: ObjectRef::parse(object)
                .map_err(|e| MemoryError::InvalidInput(e.to_string()))?,
            granted_relation: RelationName::new(granted_relation)
                .map_err(|e| MemoryError::InvalidInput(e.to_string()))?,
            issuer: ObjectRef::parse(&format!("user:{issuer_user_id}"))
                .map_err(|e| MemoryError::InvalidInput(e.to_string()))?,
            issued_at,
            expires_at,
            max_uses,
        })
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        self.shares
            .insert(grant)
            .map_err(|e| MemoryError::Storage(e.to_string()))
    }

    /// Redeems an invite/share token for `redeemer_user_id` at `now_secs`, atomically writing the
    /// granted `ReBAC` tuple and returning its causal [`Zookie`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if token is invalid, expired, revoked, or exhausted.
    pub fn redeem_share_link(
        &mut self,
        raw_token: &[u8],
        redeemer_user_id: &str,
        now_secs: u64,
    ) -> Result<Zookie, MemoryError> {
        let redeemer = ObjectRef::parse(&format!("user:{redeemer_user_id}"))
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let res = redeem_share(
            &mut self.shares,
            &mut self.store,
            &hash_share_token(raw_token),
            redeemer,
            now_secs,
        )
        .map_err(|e| MemoryError::PermissionDenied(e.to_string()))?;
        Ok(res.zookie)
    }

    /// Revokes an active share link by `share_id`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] if the share ID does not exist.
    pub fn revoke_share_link(&mut self, share_id: &str) -> Result<bool, MemoryError> {
        let id =
            ShareTokenId::new(share_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        revoke_share(&mut self.shares, &id).map_err(|e| MemoryError::NotFound(e.to_string()))
    }
}

fn map_rebac_err<E: std::fmt::Display>(e: E) -> MemoryError {
    MemoryError::Storage(e.to_string())
}

fn build_enterprise_schema() -> Result<SchemaRegistry, MemoryError> {
    let t_user = TypeName::new("user").map_err(map_rebac_err)?;
    let t_org = TypeName::new("organization").map_err(map_rebac_err)?;
    let t_ws = TypeName::new("workspace").map_err(map_rebac_err)?;
    let t_space = TypeName::new("space").map_err(map_rebac_err)?;

    let r_owner = RelationName::new("owner").map_err(map_rebac_err)?;
    let r_admin = RelationName::new("admin").map_err(map_rebac_err)?;
    let r_editor = RelationName::new("editor").map_err(map_rebac_err)?;
    let r_contributor = RelationName::new("contributor").map_err(map_rebac_err)?;
    let r_viewer = RelationName::new("viewer").map_err(map_rebac_err)?;
    let r_workspace = RelationName::new("workspace").map_err(map_rebac_err)?;
    let r_can_admin = RelationName::new("can_admin").map_err(map_rebac_err)?;
    let r_can_edit = RelationName::new("can_edit").map_err(map_rebac_err)?;
    let r_can_view = RelationName::new("can_view").map_err(map_rebac_err)?;

    let org_ns = NamespaceSchema::new(t_org)
        .with_relation(r_admin.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(r_editor.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(r_viewer.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?;

    let ws_ns = NamespaceSchema::new(t_ws)
        .with_relation(r_owner.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(r_admin.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(r_contributor.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(r_viewer.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(
            r_can_admin.clone(),
            RewriteExpr::union([
                RewriteExpr::computed(r_owner),
                RewriteExpr::computed(r_admin),
            ]),
        )
        .map_err(map_rebac_err)?
        .with_relation(
            r_can_edit.clone(),
            RewriteExpr::union([
                RewriteExpr::computed(r_can_admin.clone()),
                RewriteExpr::computed(r_contributor),
            ]),
        )
        .map_err(map_rebac_err)?
        .with_relation(
            r_can_view.clone(),
            RewriteExpr::union([
                RewriteExpr::computed(r_can_edit.clone()),
                RewriteExpr::computed(r_viewer.clone()),
            ]),
        )
        .map_err(map_rebac_err)?;

    let space_ns = NamespaceSchema::new(t_space)
        .with_relation(r_workspace.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(r_editor.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(r_viewer.clone(), RewriteExpr::this())
        .map_err(map_rebac_err)?
        .with_relation(
            r_can_admin.clone(),
            RewriteExpr::tuple_to_userset(r_workspace.clone(), r_can_admin.clone()),
        )
        .map_err(map_rebac_err)?
        .with_relation(
            r_can_edit.clone(),
            RewriteExpr::union([
                RewriteExpr::computed(r_editor),
                RewriteExpr::tuple_to_userset(r_workspace.clone(), r_can_edit.clone()),
            ]),
        )
        .map_err(map_rebac_err)?
        .with_relation(
            r_can_view.clone(),
            RewriteExpr::union([
                RewriteExpr::computed(r_viewer),
                RewriteExpr::computed(r_can_edit),
                RewriteExpr::tuple_to_userset(r_workspace, r_can_view),
            ]),
        )
        .map_err(map_rebac_err)?;

    SchemaRegistry::new()
        .with_namespace(NamespaceSchema::new(t_user))
        .map_err(map_rebac_err)?
        .with_namespace(org_ns)
        .map_err(map_rebac_err)?
        .with_namespace(ws_ns)
        .map_err(map_rebac_err)?
        .with_namespace(space_ns)
        .map_err(map_rebac_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_role_inheritance_and_share_links_work() {
        let mut rebac = EnterpriseRebac::new().unwrap();
        rebac
            .grant_workspace_role("acme", "alice", WorkspaceRole::Owner)
            .unwrap();
        rebac
            .grant_workspace_role("acme", "bob", WorkspaceRole::Viewer)
            .unwrap();
        let z = rebac.bind_space_to_workspace("eng", "acme").unwrap();

        assert!(
            rebac
                .check("alice", "can_admin", "space:eng", Some(z))
                .unwrap()
        );
        assert!(
            rebac
                .check("alice", "can_edit", "space:eng", Some(z))
                .unwrap()
        );
        assert!(
            rebac
                .check("bob", "can_view", "space:eng", Some(z))
                .unwrap()
        );
        assert!(
            !rebac
                .check("bob", "can_edit", "space:eng", Some(z))
                .unwrap()
        );
        assert!(
            !rebac
                .check("charlie", "can_view", "space:eng", Some(z))
                .unwrap()
        );

        // Single-use share link grants charlie viewer access on space:eng
        rebac
            .issue_share_link(
                "share-1",
                b"secret-invite-link",
                "space:eng",
                "viewer",
                "alice",
                1_000,
                2_000,
                1,
            )
            .unwrap();
        let z2 = rebac
            .redeem_share_link(b"secret-invite-link", "charlie", 1_100)
            .unwrap();
        assert!(
            rebac
                .check("charlie", "can_view", "space:eng", Some(z2))
                .unwrap()
        );
        assert!(
            !rebac
                .check("charlie", "can_edit", "space:eng", Some(z2))
                .unwrap()
        );
        // Second redemption fails (max_uses = 1)
        assert!(
            rebac
                .redeem_share_link(b"secret-invite-link", "dave", 1_200)
                .is_err()
        );
    }
}
