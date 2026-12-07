use std::collections::BTreeSet;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::{
    CandidateProvenance, CandidateRef, Contract, ContractStatus, ContractVersion,
    DocumentRevisionRef, FieldName, Fields, Signature,
};

use super::{digest, Action, ActionKind, Approval, Error, Preparation, VerifiedAction};

/// A trusted request context, never populated from a business request body.
#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct RequestIdentity {
    pub tenant_id: Uuid,
    pub principal_id: Uuid,
    pub request_id: Uuid,
    pub trace_id: Uuid,
    pub credential_expires_at: DateTime<Utc>,
}

impl RequestIdentity {
    pub fn new(
        tenant_id: Uuid,
        principal_id: Uuid,
        request_id: Uuid,
        trace_id: Uuid,
        credential_expires_at: DateTime<Utc>,
    ) -> Result<Self, Error> {
        if [tenant_id, principal_id, request_id, trace_id]
            .into_iter()
            .any(|id| id.is_nil())
        {
            return Err(Error::InvalidRequest);
        }
        Ok(Self {
            tenant_id,
            principal_id,
            request_id,
            trace_id,
            credential_expires_at,
        })
    }

    pub(super) fn require_current_credentials(&self, now: DateTime<Utc>) -> Result<(), Error> {
        if now >= self.credential_expires_at {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Target {
    pub tenant_id: Uuid,
    pub organization_unit_id: Uuid,
    pub contract_id: Uuid,
}

impl From<&Contract> for Target {
    fn from(contract: &Contract) -> Self {
        Self {
            tenant_id: contract.tenant_id().get(),
            organization_unit_id: contract.organization_unit_id().get(),
            contract_id: contract.id().get(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Create,
    Read,
    Link,
    Update,
    Prepare(ActionKind),
    Confirm(ActionKind),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ReplayAccess {
    Create {
        organization_unit_id: Uuid,
    },
    Contract(Target),
    Document {
        target: Target,
        document_id: Uuid,
        revision_id: Uuid,
    },
}

impl ReplayAccess {
    pub const fn tenant_id(self) -> Option<Uuid> {
        match self {
            Self::Create { .. } => None,
            Self::Contract(target) | Self::Document { target, .. } => Some(target.tenant_id),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReadScope {
    pub tenant_wide: bool,
    pub organization_units: BTreeSet<Uuid>,
    pub contracts: BTreeSet<Uuid>,
}

impl ReadScope {
    pub fn includes(&self, item: &ListItem) -> bool {
        self.tenant_wide
            || self
                .organization_units
                .contains(&item.target.organization_unit_id)
            || self.contracts.contains(&item.target.contract_id)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ListFilter {
    pub organization_unit_id: Option<Uuid>,
    pub status: Option<ContractStatus>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Page {
    limit: u16,
    cursor: Option<String>,
}

impl Page {
    pub fn new(limit: u16, cursor: Option<String>) -> Result<Self, Error> {
        if !(1..=100).contains(&limit)
            || cursor
                .as_ref()
                .is_some_and(|value| value.is_empty() || value.len() > 2048)
        {
            return Err(Error::InvalidRequest);
        }
        Ok(Self { limit, cursor })
    }

    pub const fn limit(&self) -> u16 {
        self.limit
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListItem {
    pub target: Target,
    pub created_at: DateTime<Utc>,
    pub title: String,
    pub status: ContractStatus,
    pub aggregate_version: i64,
    pub version_no: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListPage {
    pub items: Vec<ListItem>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryItem {
    pub target: Target,
    pub version_no: i64,
    pub aggregate_version: i64,
    pub status: ContractStatus,
    pub recorded_at: DateTime<Utc>,
    pub fields: Fields,
    pub signature: Option<Signature>,
    pub source: Option<DocumentRevisionRef>,
    pub candidate: Option<CandidateProvenance>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Detail {
    pub current: HistoryItem,
    pub linked_source: Option<DocumentRevisionRef>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryPage {
    pub items: Vec<HistoryItem>,
    pub next_cursor: Option<String>,
}

#[async_trait]
pub trait Authority: Send + Sync {
    /// Apply the operation's required permissions for the supplied trusted scopes.
    /// Document access includes readability of this exact managed revision.
    async fn authorize(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        access: ReplayAccess,
    ) -> Result<(), Error>;

    async fn list_scope(&self, request: &RequestIdentity) -> Result<ReadScope, Error>;

    /// Resolve an active Document revision whose managed binding matches the target.
    async fn active_document(
        &self,
        request: &RequestIdentity,
        target: Target,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<DocumentRevisionRef, Error>;

    /// Resolve Document provenance separately from the formal Contract read.
    async fn visible_document(
        &self,
        request: &RequestIdentity,
        target: Target,
        source: DocumentRevisionRef,
    ) -> Result<bool, Error>;

    /// Resolve DI provenance after the application establishes Document visibility.
    async fn visible_candidate(
        &self,
        request: &RequestIdentity,
        target: Target,
        candidate: &CandidateProvenance,
    ) -> Result<bool, Error>;

    /// Return an authority snapshot after the required Owner reads and trailing fences.
    /// Sign consults Contract and Document Management, with no DI dependency.
    async fn verify_action(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        target: Target,
        source: DocumentRevisionRef,
        action: &Action,
    ) -> Result<VerifiedAction, Error>;
}

#[derive(Clone)]
pub struct WriteKey {
    pub tenant_id: Uuid,
    pub principal_id: Uuid,
    pub operation: Operation,
    pub key: String,
    pub fingerprint: [u8; 32],
}

impl WriteKey {
    pub(super) fn new(
        request: &RequestIdentity,
        operation: Operation,
        key: &str,
        payload: impl Serialize,
    ) -> Result<Self, Error> {
        if key.is_empty() || key.len() > 128 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(Error::InvalidRequest);
        }
        let fingerprint = digest((
            "contract_idempotency.v1",
            request.tenant_id,
            request.principal_id,
            operation,
            payload,
        ))?;
        Ok(Self {
            tenant_id: request.tenant_id,
            principal_id: request.principal_id,
            operation,
            key: key.to_owned(),
            fingerprint,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Response {
    Contract {
        target: Target,
        aggregate_version: i64,
        version_no: i64,
        status: ContractStatus,
    },
    Prepared {
        preparation_id: Uuid,
        expires_at: DateTime<Utc>,
    },
    Applied {
        target: Target,
        aggregate_version: i64,
        version_no: i64,
        applied_fields: BTreeSet<FieldName>,
    },
    Signed {
        target: Target,
        aggregate_version: i64,
        signature: Signature,
    },
}

impl Response {
    pub(super) fn for_contract(contract: &Contract) -> Self {
        Self::Contract {
            target: Target::from(contract),
            aggregate_version: contract.aggregate_version(),
            version_no: contract.current().number(),
            status: contract.status(),
        }
    }
}

pub struct Replay {
    pub fingerprint: [u8; 32],
    pub access: ReplayAccess,
    pub response: Response,
    pub replayed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionOrigin {
    Initial,
    Manual,
    Candidate,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventKind {
    Created {
        organization_unit_id: Uuid,
    },
    DocumentLinked {
        document_id: Uuid,
        revision_id: Uuid,
        content_revision: i64,
    },
    VersionCreated {
        source_kind: VersionOrigin,
    },
    FieldsApplied {
        candidate_id: Uuid,
        candidate_version: i64,
        review_id: Uuid,
        revision_id: Uuid,
        changed_fields: BTreeSet<FieldName>,
    },
    VersionSigned {
        document_id: Uuid,
        revision_id: Uuid,
        signed_at: DateTime<Utc>,
    },
}

impl EventKind {
    pub const fn event_type(&self) -> &'static str {
        match self {
            Self::Created { .. } => "contract.created.v1",
            Self::DocumentLinked { .. } => "contract.document_revision_linked.v1",
            Self::VersionCreated { .. } => "contract.version_created.v1",
            Self::FieldsApplied { .. } => "contract.fields_applied.v1",
            Self::VersionSigned { .. } => "contract.version_signed.v1",
        }
    }
}

/// Owner event intent. The adapter writes a standard envelope in the local transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    pub id: Uuid,
    pub target: Target,
    pub aggregate_version: i64,
    pub version_no: i64,
    pub kind: EventKind,
}

impl Event {
    pub(super) fn new(contract: &Contract, kind: EventKind) -> Self {
        Self {
            id: Uuid::now_v7(),
            target: Target::from(contract),
            aggregate_version: contract.aggregate_version(),
            version_no: contract.current().number(),
            kind,
        }
    }
}

pub enum Effect {
    Create(Contract),
    Link {
        contract: Contract,
        expected_version: i64,
    },
    Update {
        contract: Contract,
        expected_version: i64,
    },
    Prepare(Box<Preparation>),
    Confirm(Box<Approval>),
}

/// Replay keys, CAS, confirmation consumption, the optional new version and events
/// are committed atomically by the owner adapter. At most one Confirm consumes a
/// preparation. The adapter checks expiry against its own transaction clock.
pub struct Commit {
    pub request: RequestIdentity,
    pub key: WriteKey,
    pub access: ReplayAccess,
    pub effect: Effect,
    pub response: Response,
    pub events: Vec<Event>,
    pub expires_at: DateTime<Utc>,
}

pub struct Rejection {
    pub request: RequestIdentity,
    pub target: Target,
    pub operation: Operation,
    pub context: RejectionContext,
    pub code: &'static str,
}

/// Identifiers and versions safe for owner audit. No effect or challenge fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RejectionContext {
    pub preparation: Option<PreparationAuditRef>,
    pub expected_version: i64,
    pub version_no: i64,
    pub document_id: Option<Uuid>,
    pub revision_id: Option<Uuid>,
    pub content_revision: Option<i64>,
    pub candidate: Option<CandidateRef>,
    pub review_id: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct PreparationAuditRef {
    pub id: Uuid,
    pub request_id: Uuid,
    pub trace_id: Uuid,
}

#[async_trait]
pub trait ContractStore: Send + Sync {
    async fn get(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<Contract>, Error>;

    /// Whether the requested source is linked or part of a retained version.
    async fn retains_source(
        &self,
        _target: Target,
        _document_id: Uuid,
        _revision_id: Uuid,
    ) -> Result<bool, Error> {
        Err(Error::Unavailable)
    }

    /// Apply authorization and filters before pagination. Cursor validation is owner-scoped.
    async fn list(
        &self,
        tenant_id: Uuid,
        scope: &ReadScope,
        filter: &ListFilter,
        page: &Page,
    ) -> Result<ListPage, Error>;

    /// Limit results to the already authorized aggregate snapshot before paging.
    async fn versions(
        &self,
        target: Target,
        through_version: i64,
        page: &Page,
    ) -> Result<(Vec<ContractVersion>, Option<String>), Error>;

    async fn preparation(
        &self,
        tenant_id: Uuid,
        principal_id: Uuid,
        contract_id: Uuid,
        preparation_id: Uuid,
    ) -> Result<Option<Preparation>, Error>;

    async fn replay(&self, key: &WriteKey, now: DateTime<Utc>) -> Result<Option<Replay>, Error>;

    /// The permanent uniqueness record is independent of the replay retention window.
    async fn candidate_applied(
        &self,
        target: Target,
        candidate: CandidateRef,
    ) -> Result<bool, Error>;

    /// Returns a replay instead of a new effect when a concurrent equal key won.
    /// Returns a conflict for concurrent mismatched fingerprints, expected versions,
    /// already-applied candidates, or consumed nonces.
    async fn commit(&self, commit: Commit) -> Result<Replay, Error>;

    async fn record_rejection(&self, rejection: Rejection) -> Result<(), Error>;
}
