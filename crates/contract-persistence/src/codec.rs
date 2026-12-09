use chrono::{DateTime, Utc};
use contract::application::{Action, ApprovalImpact, Error, Preparation, RequestIdentity, Target};
use contract::domain::{
    AcceptedReview, CandidateId, CandidateProvenance, CandidateRef, ContractVersion, Currency,
    DocumentId, DocumentRevisionRef, EvidenceRef, FieldName, Fields, Money, PrincipalId,
    ProcessingJobId, ReviewId, RevisionId, VersionState,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) fn encode(value: impl Serialize) -> Result<String, Error> {
    serde_json::to_string(&value).map_err(|_| Error::Unavailable)
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, Error> {
    serde_json::from_str(value).map_err(|_| Error::Unavailable)
}

#[derive(Deserialize)]
pub(crate) struct SourceSnapshot {
    document_id: DocumentId,
    revision_id: RevisionId,
    content_revision: i64,
    sha256: [u8; 32],
}

impl SourceSnapshot {
    pub(crate) fn restore(self) -> Result<DocumentRevisionRef, Error> {
        DocumentRevisionRef::new(
            self.document_id,
            self.revision_id,
            self.content_revision,
            self.sha256,
        )
        .map_err(|_| Error::Unavailable)
    }
}

#[derive(Deserialize)]
struct ExtractionResultRef {
    job_id: ProcessingJobId,
    candidate_id: CandidateId,
    version: i64,
}

impl ExtractionResultRef {
    fn restore(self) -> Result<CandidateRef, Error> {
        CandidateRef::new(self.job_id, self.candidate_id, self.version)
            .map_err(|_| Error::Unavailable)
    }
}

#[derive(Deserialize)]
struct Acceptance {
    candidate: ExtractionResultRef,
    source: SourceSnapshot,
    review_id: ReviewId,
    reviewer_id: PrincipalId,
}

#[derive(Deserialize)]
struct Evidence {
    field: FieldName,
    revision_id: RevisionId,
    line_start: u32,
    line_end: u32,
}

#[derive(Deserialize)]
struct Provenance {
    review: Acceptance,
    evidence: Vec<Evidence>,
}

impl Provenance {
    fn restore(self) -> Result<CandidateProvenance, Error> {
        let review = AcceptedReview::new(
            self.review.candidate.restore()?,
            self.review.source.restore()?,
            self.review.review_id,
            self.review.reviewer_id,
        );
        let evidence = self
            .evidence
            .into_iter()
            .map(|item| {
                EvidenceRef::new(item.field, item.revision_id, item.line_start, item.line_end)
                    .map_err(|_| Error::Unavailable)
            })
            .collect::<Result<Vec<_>, _>>()?;
        CandidateProvenance::new(review, evidence).map_err(|_| Error::Unavailable)
    }
}

#[derive(Deserialize)]
struct Amount {
    minor_units: u64,
    currency: Currency,
}

#[derive(Deserialize)]
struct SnapshotFields {
    title: String,
    amount: Option<Amount>,
    effective_on: Option<chrono::NaiveDate>,
    expires_on: Option<chrono::NaiveDate>,
}

#[derive(Deserialize)]
pub(crate) struct Snapshot {
    number: i64,
    fields: SnapshotFields,
    source: Option<SourceSnapshot>,
    candidate: Option<Provenance>,
    recorded_at: DateTime<Utc>,
    recorded_by: PrincipalId,
}

impl Snapshot {
    pub(crate) fn restore(self) -> Result<ContractVersion, Error> {
        let amount = self
            .fields
            .amount
            .map(|value| Money::new(value.minor_units, value.currency))
            .transpose()
            .map_err(|_| Error::Unavailable)?;
        let fields = Fields::new(
            self.fields.title,
            amount,
            self.fields.effective_on,
            self.fields.expires_on,
        )
        .map_err(|_| Error::Unavailable)?;

        ContractVersion::rehydrate(VersionState {
            number: self.number,
            fields,
            source: self.source.map(SourceSnapshot::restore).transpose()?,
            candidate: self.candidate.map(Provenance::restore).transpose()?,
            recorded_at: self.recorded_at,
            recorded_by: self.recorded_by,
        })
        .map_err(|_| Error::Unavailable)
    }
}

#[derive(Deserialize)]
enum PlannedAction {
    Apply {
        candidate: ExtractionResultRef,
        selected_fields: Vec<FieldName>,
    },
    Sign {
        version_no: i64,
    },
}

pub(crate) fn encode_preparation(preparation: &Preparation) -> Result<String, Error> {
    encode(serde_json::json!({
        "original_request": preparation.original_request,
        "action": preparation.action,
        "version_no": preparation.version_no,
        "expected_version": preparation.expected_version,
        "source": preparation.source,
        "impact": preparation.impact,
        "source_digest": preparation.source_digest,
        "nonce": preparation.nonce,
    }))
}

#[derive(Deserialize)]
pub(crate) struct StoredPreparation {
    original_request: RequestIdentity,
    action: PlannedAction,
    version_no: i64,
    expected_version: i64,
    source: SourceSnapshot,
    impact: ApprovalImpact,
    source_digest: [u8; 32],
    nonce: [u8; 32],
}

impl StoredPreparation {
    pub(crate) fn restore(
        self,
        target: Target,
        principal_id: Uuid,
        id: Uuid,
        expires_at: DateTime<Utc>,
        consumed: bool,
    ) -> Result<Preparation, Error> {
        if self.original_request.tenant_id != target.tenant_id
            || self.original_request.principal_id != principal_id
            || self.original_request.request_id.is_nil()
            || self.original_request.trace_id.is_nil()
            || self.version_no < 1
            || self.expected_version < self.version_no
            || id.is_nil()
        {
            return Err(Error::Unavailable);
        }
        let source = self.source.restore()?;
        let action = match (self.action, &self.impact) {
            (
                PlannedAction::Apply {
                    candidate,
                    selected_fields,
                },
                ApprovalImpact::Apply {
                    candidate_id,
                    candidate_version,
                    review_id,
                    changes,
                },
            ) => {
                let candidate = candidate.restore()?;
                if candidate.candidate_id().get() != *candidate_id
                    || candidate.version() != *candidate_version
                    || review_id.is_nil()
                    || changes.iter().any(|change| {
                        change.evidence.revision_id != source.revision_id().get()
                            || change.evidence.line_start < 1
                            || change.evidence.line_end < change.evidence.line_start
                    })
                    || !selected_fields
                        .iter()
                        .copied()
                        .eq(changes.iter().map(|change| change.field))
                {
                    return Err(Error::Unavailable);
                }
                Action::apply(candidate, selected_fields).map_err(|_| Error::Unavailable)?
            }
            (PlannedAction::Sign { version_no }, ApprovalImpact::Sign { revision_id, .. })
                if version_no == self.version_no && *revision_id == source.revision_id().get() =>
            {
                Action::Sign { version_no }
            }
            _ => return Err(Error::Unavailable),
        };
        Ok(Preparation {
            id,
            original_request: self.original_request,
            target,
            action,
            version_no: self.version_no,
            expected_version: self.expected_version,
            source,
            impact: self.impact,
            source_digest: self.source_digest,
            expires_at,
            nonce: self.nonce,
            consumed,
        })
    }
}
