mod fields;
mod ids;
mod source;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use fields::{CandidateValue, Currency, FieldName, Fields, Money};
pub use ids::{
    CandidateId, ContractId, DocumentId, OrganizationUnitId, PrincipalId, ProcessingJobId,
    ReviewId, RevisionId, TenantId,
};
pub use source::{
    AcceptedReview, CandidatePatch, CandidateProvenance, CandidateRef, DocumentRevisionRef,
    EvidenceRef,
};

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum ContractError {
    #[error("invalid contract identity or reference")]
    InvalidIdentity,
    #[error("contract title must contain between 1 and 200 permitted characters")]
    InvalidTitle,
    #[error("invalid contract amount")]
    InvalidAmount,
    #[error("invalid contract period")]
    InvalidPeriod,
    #[error("contract version conflict")]
    VersionConflict,
    #[error("invalid contract history")]
    InvalidHistory,
    #[error("contract has reached the version limit")]
    VersionLimit,
    #[error("signed contract version is immutable")]
    SignedVersionImmutable,
    #[error("document revision does not match the contract source")]
    ContentRevisionMismatch,
    #[error("evidence is missing for a selected field")]
    EvidenceMissing,
    #[error("contract mutation does not change the current values")]
    NoChange,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractStatus {
    Draft,
    Signed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ContractVersion {
    number: i64,
    fields: Fields,
    source: Option<DocumentRevisionRef>,
    candidate: Option<CandidateProvenance>,
    recorded_at: DateTime<Utc>,
    recorded_by: PrincipalId,
}

impl ContractVersion {
    pub fn rehydrate(state: VersionState) -> Result<Self, ContractError> {
        if state.number < 1
            || (state.number == 1 && (state.source.is_some() || state.candidate.is_some()))
        {
            return Err(ContractError::InvalidHistory);
        }
        if let Some(candidate) = &state.candidate {
            if state.source != Some(candidate.review().source()) {
                return Err(ContractError::InvalidHistory);
            }
        }
        Ok(Self {
            number: state.number,
            fields: state.fields,
            source: state.source,
            candidate: state.candidate,
            recorded_at: state.recorded_at,
            recorded_by: state.recorded_by,
        })
    }

    pub const fn number(&self) -> i64 {
        self.number
    }

    pub const fn fields(&self) -> &Fields {
        &self.fields
    }

    pub const fn source(&self) -> Option<DocumentRevisionRef> {
        self.source
    }

    pub const fn candidate(&self) -> Option<&CandidateProvenance> {
        self.candidate.as_ref()
    }

    pub const fn recorded_at(&self) -> DateTime<Utc> {
        self.recorded_at
    }

    pub const fn recorded_by(&self) -> PrincipalId {
        self.recorded_by
    }
}

/// Owner adapter input, checked before becoming a domain version.
pub struct VersionState {
    pub number: i64,
    pub fields: Fields,
    pub source: Option<DocumentRevisionRef>,
    pub candidate: Option<CandidateProvenance>,
    pub recorded_at: DateTime<Utc>,
    pub recorded_by: PrincipalId,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Signature {
    pub version_no: i64,
    pub signed_at: DateTime<Utc>,
    pub signed_by: PrincipalId,
}

/// Contract is the aggregate root. Its adapter stores prior versions separately.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contract {
    id: ContractId,
    tenant_id: TenantId,
    organization_unit_id: OrganizationUnitId,
    aggregate_version: i64,
    created_at: DateTime<Utc>,
    current: ContractVersion,
    linked_source: Option<DocumentRevisionRef>,
    signature: Option<Signature>,
}

/// Owner adapter input for reconstructing a validated aggregate.
pub struct ContractState {
    pub id: ContractId,
    pub tenant_id: TenantId,
    pub organization_unit_id: OrganizationUnitId,
    pub aggregate_version: i64,
    pub created_at: DateTime<Utc>,
    pub current: ContractVersion,
    pub linked_source: Option<DocumentRevisionRef>,
    pub signature: Option<Signature>,
}

impl Contract {
    pub fn create(
        id: ContractId,
        tenant_id: TenantId,
        organization_unit_id: OrganizationUnitId,
        fields: Fields,
        actor: PrincipalId,
        now: DateTime<Utc>,
    ) -> Result<Self, ContractError> {
        Self::rehydrate(ContractState {
            id,
            tenant_id,
            organization_unit_id,
            aggregate_version: 1,
            created_at: now,
            current: ContractVersion::rehydrate(VersionState {
                number: 1,
                fields,
                source: None,
                candidate: None,
                recorded_at: now,
                recorded_by: actor,
            })?,
            linked_source: None,
            signature: None,
        })
    }

    pub fn rehydrate(state: ContractState) -> Result<Self, ContractError> {
        if state.current.number > state.aggregate_version
            || state.current.recorded_at < state.created_at
            || (state.current.source.is_some() && state.linked_source.is_none())
            || (state.linked_source.is_some() && state.current.number == state.aggregate_version)
        {
            return Err(ContractError::InvalidHistory);
        }
        if let Some(signature) = state.signature {
            if signature.version_no != state.current.number
                || signature.signed_at < state.current.recorded_at
                || state.aggregate_version - state.current.number < 2
                || state.linked_source.is_none()
                || state.linked_source != state.current.source
            {
                return Err(ContractError::InvalidHistory);
            }
        }
        Ok(Self {
            id: state.id,
            tenant_id: state.tenant_id,
            organization_unit_id: state.organization_unit_id,
            aggregate_version: state.aggregate_version,
            created_at: state.created_at,
            current: state.current,
            linked_source: state.linked_source,
            signature: state.signature,
        })
    }

    pub const fn id(&self) -> ContractId {
        self.id
    }
    pub const fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }
    pub const fn organization_unit_id(&self) -> OrganizationUnitId {
        self.organization_unit_id
    }
    pub const fn aggregate_version(&self) -> i64 {
        self.aggregate_version
    }
    pub const fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }
    pub const fn linked_source(&self) -> Option<DocumentRevisionRef> {
        self.linked_source
    }
    pub const fn current(&self) -> &ContractVersion {
        &self.current
    }
    pub const fn signature(&self) -> Option<Signature> {
        self.signature
    }

    pub const fn status(&self) -> ContractStatus {
        if self.signature.is_some() {
            ContractStatus::Signed
        } else {
            ContractStatus::Draft
        }
    }

    pub fn check_draft(&self, expected_version: i64) -> Result<(), ContractError> {
        if self.signature.is_some() {
            return Err(ContractError::SignedVersionImmutable);
        }
        if self.aggregate_version != expected_version {
            return Err(ContractError::VersionConflict);
        }
        Ok(())
    }

    pub fn link(
        &mut self,
        expected_version: i64,
        source: DocumentRevisionRef,
    ) -> Result<(), ContractError> {
        self.check_draft(expected_version)?;
        if self.linked_source == Some(source) {
            return Err(ContractError::NoChange);
        }
        self.aggregate_version = self.next_aggregate_version()?;
        self.linked_source = Some(source);
        Ok(())
    }

    pub fn update_draft(
        &mut self,
        expected_version: i64,
        fields: Fields,
        actor: PrincipalId,
        now: DateTime<Utc>,
    ) -> Result<(), ContractError> {
        self.check_draft(expected_version)?;
        if fields == self.current.fields && self.linked_source == self.current.source {
            return Err(ContractError::NoChange);
        }
        self.append_version(fields, None, actor, now)
    }

    pub fn apply_candidate(
        &mut self,
        expected_version: i64,
        patch: CandidatePatch,
        actor: PrincipalId,
        now: DateTime<Utc>,
    ) -> Result<(), ContractError> {
        self.check_draft(expected_version)?;
        let (provenance, values) = patch.into_parts();
        if self.linked_source != Some(provenance.review().source()) {
            return Err(ContractError::ContentRevisionMismatch);
        }
        let fields = self.current.fields.updated_from(values)?;
        if fields == self.current.fields {
            return Err(ContractError::NoChange);
        }
        self.append_version(fields, Some(provenance), actor, now)
    }

    pub fn sign(
        &mut self,
        expected_version: i64,
        version_no: i64,
        current_source: DocumentRevisionRef,
        actor: PrincipalId,
        now: DateTime<Utc>,
    ) -> Result<(), ContractError> {
        self.check_draft(expected_version)?;
        if self.current.number != version_no {
            return Err(ContractError::VersionConflict);
        }
        if self.linked_source != Some(current_source) || self.current.source != Some(current_source)
        {
            return Err(ContractError::ContentRevisionMismatch);
        }
        if now < self.current.recorded_at {
            return Err(ContractError::InvalidHistory);
        }
        self.aggregate_version = self.next_aggregate_version()?;
        self.signature = Some(Signature {
            version_no,
            signed_at: now,
            signed_by: actor,
        });
        Ok(())
    }

    fn append_version(
        &mut self,
        fields: Fields,
        candidate: Option<CandidateProvenance>,
        actor: PrincipalId,
        now: DateTime<Utc>,
    ) -> Result<(), ContractError> {
        if now < self.current.recorded_at {
            return Err(ContractError::InvalidHistory);
        }
        let number = self
            .current
            .number
            .checked_add(1)
            .ok_or(ContractError::VersionLimit)?;
        let next = ContractVersion::rehydrate(VersionState {
            number,
            fields,
            source: self.linked_source,
            candidate,
            recorded_at: now,
            recorded_by: actor,
        })?;
        self.aggregate_version = self.next_aggregate_version()?;
        self.current = next;
        Ok(())
    }

    fn next_aggregate_version(&self) -> Result<i64, ContractError> {
        self.aggregate_version
            .checked_add(1)
            .ok_or(ContractError::VersionLimit)
    }
}

#[cfg(test)]
mod tests;
