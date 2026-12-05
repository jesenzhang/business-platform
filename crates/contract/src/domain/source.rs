use std::collections::BTreeSet;

use serde::Serialize;

use super::{
    CandidateId, CandidateValue, ContractError, DocumentId, FieldName, PrincipalId,
    ProcessingJobId, ReviewId, RevisionId,
};

/// Public reference to bytes owned by Document Management.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct DocumentRevisionRef {
    document_id: DocumentId,
    revision_id: RevisionId,
    content_revision: i64,
    sha256: [u8; 32],
}

impl DocumentRevisionRef {
    pub fn new(
        document_id: DocumentId,
        revision_id: RevisionId,
        content_revision: i64,
        sha256: [u8; 32],
    ) -> Result<Self, ContractError> {
        if content_revision < 1 {
            return Err(ContractError::InvalidIdentity);
        }
        Ok(Self {
            document_id,
            revision_id,
            content_revision,
            sha256,
        })
    }

    pub const fn document_id(self) -> DocumentId {
        self.document_id
    }

    pub const fn revision_id(self) -> RevisionId {
        self.revision_id
    }

    pub const fn content_revision(self) -> i64 {
        self.content_revision
    }

    pub const fn sha256(self) -> [u8; 32] {
        self.sha256
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CandidateRef {
    job_id: ProcessingJobId,
    candidate_id: CandidateId,
    version: i64,
}

impl CandidateRef {
    pub fn new(
        job_id: ProcessingJobId,
        candidate_id: CandidateId,
        version: i64,
    ) -> Result<Self, ContractError> {
        if version < 1 {
            return Err(ContractError::InvalidIdentity);
        }
        Ok(Self {
            job_id,
            candidate_id,
            version,
        })
    }

    pub const fn job_id(self) -> ProcessingJobId {
        self.job_id
    }

    pub const fn candidate_id(self) -> CandidateId {
        self.candidate_id
    }

    pub const fn version(self) -> i64 {
        self.version
    }
}

/// The DI owner's Accepted review for a particular candidate and immutable source.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct AcceptedReview {
    candidate: CandidateRef,
    source: DocumentRevisionRef,
    review_id: ReviewId,
    reviewer_id: PrincipalId,
}

impl AcceptedReview {
    pub fn new(
        candidate: CandidateRef,
        source: DocumentRevisionRef,
        review_id: ReviewId,
        reviewer_id: PrincipalId,
    ) -> Self {
        Self {
            candidate,
            source,
            review_id,
            reviewer_id,
        }
    }

    pub const fn candidate(self) -> CandidateRef {
        self.candidate
    }

    pub const fn source(self) -> DocumentRevisionRef {
        self.source
    }

    pub const fn review_id(self) -> ReviewId {
        self.review_id
    }

    pub const fn reviewer_id(self) -> PrincipalId {
        self.reviewer_id
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct EvidenceRef {
    field: FieldName,
    revision_id: RevisionId,
    line_start: u32,
    line_end: u32,
}

impl EvidenceRef {
    pub fn new(
        field: FieldName,
        revision_id: RevisionId,
        line_start: u32,
        line_end: u32,
    ) -> Result<Self, ContractError> {
        if line_start == 0 || line_end < line_start {
            return Err(ContractError::EvidenceMissing);
        }
        Ok(Self {
            field,
            revision_id,
            line_start,
            line_end,
        })
    }

    pub const fn field(self) -> FieldName {
        self.field
    }

    pub const fn revision_id(self) -> RevisionId {
        self.revision_id
    }

    pub const fn line_range(self) -> (u32, u32) {
        (self.line_start, self.line_end)
    }
}

/// Provenance persisted with the new version. Includes only applied fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CandidateProvenance {
    review: AcceptedReview,
    evidence: Vec<EvidenceRef>,
}

impl CandidateProvenance {
    pub fn new(
        review: AcceptedReview,
        mut evidence: Vec<EvidenceRef>,
    ) -> Result<Self, ContractError> {
        if evidence.is_empty()
            || evidence
                .iter()
                .any(|item| item.revision_id != review.source.revision_id)
        {
            return Err(ContractError::EvidenceMissing);
        }
        evidence.sort_unstable_by_key(|item| item.field);
        if evidence
            .windows(2)
            .any(|items| items[0].field == items[1].field)
        {
            return Err(ContractError::EvidenceMissing);
        }
        Ok(Self { review, evidence })
    }

    pub const fn review(&self) -> AcceptedReview {
        self.review
    }

    pub fn evidence(&self) -> &[EvidenceRef] {
        &self.evidence
    }
}

/// A server-verified value with evidence for every selected field.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CandidatePatch {
    provenance: CandidateProvenance,
    values: Vec<CandidateValue>,
}

impl CandidatePatch {
    pub fn new(
        provenance: CandidateProvenance,
        mut values: Vec<CandidateValue>,
    ) -> Result<Self, ContractError> {
        values.sort_unstable_by_key(CandidateValue::name);
        if !values
            .iter()
            .map(CandidateValue::name)
            .eq(provenance.evidence.iter().map(|item| item.field))
        {
            return Err(ContractError::EvidenceMissing);
        }
        Ok(Self { provenance, values })
    }

    pub const fn provenance(&self) -> &CandidateProvenance {
        &self.provenance
    }

    pub fn selected_fields(&self) -> BTreeSet<FieldName> {
        self.values.iter().map(CandidateValue::name).collect()
    }

    pub(crate) fn into_parts(self) -> (CandidateProvenance, Vec<CandidateValue>) {
        (self.provenance, self.values)
    }
}
