use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::domain::{
    CandidatePatch, CandidateRef, Contract, ContractError, DocumentRevisionRef, FieldName, Fields,
    PrincipalId,
};

use super::{
    digest, Authority, ContractService, ContractStore, Effect, Error, Event, EventKind, Operation,
    PreparationAuditRef, RejectionContext, ReplayAccess, RequestIdentity, Response, Target,
    VersionOrigin, WriteKey,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Apply,
    Sign,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub enum Action {
    Apply {
        candidate: CandidateRef,
        selected_fields: BTreeSet<FieldName>,
    },
    Sign {
        version_no: i64,
    },
}

impl Action {
    pub fn apply(
        candidate: CandidateRef,
        selected_fields: impl IntoIterator<Item = FieldName>,
    ) -> Result<Self, Error> {
        let mut fields = BTreeSet::new();
        for field in selected_fields {
            if !fields.insert(field) {
                return Err(Error::InvalidRequest);
            }
        }
        if fields.is_empty() {
            return Err(Error::InvalidRequest);
        }
        Ok(Self::Apply {
            candidate,
            selected_fields: fields,
        })
    }

    pub const fn kind(&self) -> ActionKind {
        match self {
            Self::Apply { .. } => ActionKind::Apply,
            Self::Sign { .. } => ActionKind::Sign,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ApprovalInput {
    pub contract_id: Uuid,
    pub expected_version: i64,
    pub action: Action,
}

#[derive(Clone, Copy, Serialize)]
pub struct ConfirmInput {
    pub contract_id: Uuid,
    pub preparation_id: Uuid,
    pub action: ActionKind,
    pub expected_version: i64,
    pub preview_digest: [u8; 32],
    pub confirmation_nonce: [u8; 32],
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum FieldValue {
    Text(String),
    Amount {
        value: String,
        currency: crate::domain::Currency,
    },
    Date(chrono::NaiveDate),
}

impl FieldValue {
    fn read(fields: &Fields, name: FieldName) -> Option<Self> {
        match name {
            FieldName::Title => Some(Self::Text(fields.title().to_owned())),
            FieldName::Amount => fields.amount().map(|money| Self::Amount {
                value: money.decimal(),
                currency: money.currency(),
            }),
            FieldName::EffectiveOn => fields.effective_on().map(Self::Date),
            FieldName::ExpiresOn => fields.expires_on().map(Self::Date),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EvidenceLocation {
    pub revision_id: Uuid,
    pub line_start: u32,
    pub line_end: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FieldChange {
    pub field: FieldName,
    pub from: Option<FieldValue>,
    pub to: Option<FieldValue>,
    pub evidence: EvidenceLocation,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ApprovalImpact {
    Apply {
        candidate_id: Uuid,
        candidate_version: i64,
        review_id: Uuid,
        changes: Vec<FieldChange>,
    },
    Sign {
        revision_id: Uuid,
        from: crate::domain::ContractStatus,
        to: crate::domain::ContractStatus,
    },
}

/// A port may return the latest Accepted candidate only. Raw text stays with DI.
pub struct VerifiedCandidate {
    pub run_no: i64,
    pub patch: CandidatePatch,
}

/// Owner snapshot verified by the composition adapter. The application checks it
/// against the requested action and hands the time fence to the Contract unit of work.
pub struct VerifiedAction {
    pub source: DocumentRevisionRef,
    pub candidate: Option<VerifiedCandidate>,
    pub admitted_at: DateTime<Utc>,
    pub valid_until: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Prepared {
    pub preparation_id: Uuid,
    pub expires_at: DateTime<Utc>,
}

/// Restricted durable state. All fields are stored only by the Contract adapter.
#[derive(Clone)]
pub struct Preparation {
    pub id: Uuid,
    pub original_request: RequestIdentity,
    pub target: Target,
    pub action: Action,
    pub version_no: i64,
    pub expected_version: i64,
    pub source: DocumentRevisionRef,
    pub impact: ApprovalImpact,
    pub source_digest: [u8; 32],
    pub expires_at: DateTime<Utc>,
    pub nonce: [u8; 32],
    pub consumed: bool,
}

impl Preparation {
    fn digest(&self, impact: &ApprovalImpact, source_digest: [u8; 32]) -> Result<[u8; 32], Error> {
        digest((
            "contract_action_preview.v1",
            self.action.kind(),
            self.id,
            self.target.tenant_id,
            self.original_request.principal_id,
            self.target.contract_id,
            self.version_no,
            self.expected_version,
            "high",
            impact,
            hex::encode(source_digest),
            self.expires_at,
            hex::encode(sha2::Sha256::digest(self.nonce)),
            self.original_request.request_id,
            self.original_request.trace_id,
        ))
    }

    fn access(&self) -> ReplayAccess {
        ReplayAccess::Document {
            target: self.target,
            document_id: self.source.document_id().get(),
            revision_id: self.source.revision_id().get(),
        }
    }

    /// Safe audit references for a prepared operation.
    pub fn rejection_context(&self) -> RejectionContext {
        let (candidate, review_id) = match (&self.action, &self.impact) {
            (Action::Apply { candidate, .. }, ApprovalImpact::Apply { review_id, .. }) => {
                (Some(*candidate), Some(*review_id))
            }
            _ => (None, None),
        };
        RejectionContext {
            preparation: Some(PreparationAuditRef {
                id: self.id,
                request_id: self.original_request.request_id,
                trace_id: self.original_request.trace_id,
            }),
            expected_version: self.expected_version,
            version_no: self.version_no,
            document_id: Some(self.source.document_id().get()),
            revision_id: Some(self.source.revision_id().get()),
            content_revision: Some(self.source.content_revision()),
            candidate,
            review_id,
        }
    }
}

/// Values returned only from a successful scoped read of the preparation.
pub struct Preview {
    pub outcome: Prepared,
    pub action: ActionKind,
    pub contract_id: Uuid,
    pub version_no: i64,
    pub expected_version: i64,
    pub impact: ApprovalImpact,
    pub preview_digest: [u8; 32],
    pub confirmation_nonce: [u8; 32],
}

/// Confirmation data needed by the atomic Contract transaction.
pub struct Approval {
    pub preparation_id: Uuid,
    pub original_request: RequestIdentity,
    pub contract: Contract,
    pub expected_version: i64,
    pub valid_until: DateTime<Utc>,
    pub applied_candidate: Option<CandidateRef>,
}

struct VerifiedEffect {
    contract: Contract,
    impact: ApprovalImpact,
    source_digest: [u8; 32],
    valid_until: DateTime<Utc>,
    performed_at: DateTime<Utc>,
}

impl<S: ContractStore, A: Authority> ContractService<S, A> {
    pub async fn prepare(
        &self,
        request: &RequestIdentity,
        idempotency_key: &str,
        input: ApprovalInput,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        if input.expected_version < 1 {
            return Err(Error::InvalidRequest);
        }
        let operation = Operation::Prepare(input.action.kind());
        let key = WriteKey::new(request, operation, idempotency_key, &input)?;
        if let Some(response) = self.replay(request, &key, now).await? {
            return Ok(response);
        }
        let mut rejection = None;
        let result = async {
            let contract = self.load(request, input.contract_id, operation).await?;
            let target = Target::from(&contract);
            let mut context = RejectionContext::on_contract(&contract, input.expected_version);
            if let Action::Apply { candidate, .. } = &input.action {
                context.candidate = Some(*candidate);
            }
            rejection = Some((target, context));
            request.require_current_credentials(now)?;
            contract.check_draft(input.expected_version)?;
            let source = contract
                .linked_source()
                .ok_or(ContractError::ContentRevisionMismatch)?;
            let access = ReplayAccess::Document {
                target,
                document_id: source.document_id().get(),
                revision_id: source.revision_id().get(),
            };
            self.authority.authorize(request, operation, access).await?;
            let effect = self
                .verify(request, operation, contract, &input.action, now)
                .await?;
            let expires_at = effect
                .performed_at
                .checked_add_signed(Duration::minutes(5))
                .and_then(|value| DateTime::from_timestamp_micros(value.timestamp_micros()))
                .ok_or(Error::InvalidRequest)?;
            let mut nonce = [0; 32];
            getrandom::fill(&mut nonce).map_err(|_| Error::Unavailable)?;
            let preparation = Preparation {
                id: Uuid::now_v7(),
                original_request: *request,
                target,
                action: input.action,
                version_no: context.version_no,
                expected_version: input.expected_version,
                source,
                impact: effect.impact,
                source_digest: effect.source_digest,
                expires_at,
                nonce,
                consumed: false,
            };
            rejection = Some((target, preparation.rejection_context()));
            let response = Response::Prepared {
                preparation_id: preparation.id,
                expires_at,
            };
            self.persist(
                request,
                &key,
                access,
                Effect::Prepare(Box::new(preparation)),
                response,
                Vec::new(),
                now,
            )
            .await
        }
        .await;
        self.complete_write(request, &key, result, rejection, now)
            .await
    }

    pub async fn preview(
        &self,
        request: &RequestIdentity,
        contract_id: Uuid,
        preparation_id: Uuid,
        action: ActionKind,
        now: DateTime<Utc>,
    ) -> Result<Preview, Error> {
        request.require_current_credentials(now)?;
        let operation = Operation::Prepare(action);
        let preparation = self
            .owned_preparation(request, contract_id, preparation_id, action)
            .await?;
        self.authority
            .authorize(request, operation, preparation.access())
            .await?;
        let contract = self.load(request, contract_id, operation).await?;
        check_preparation(&preparation, now)?;
        contract.check_draft(preparation.expected_version)?;
        let preview_digest = preparation.digest(&preparation.impact, preparation.source_digest)?;
        Ok(Preview {
            outcome: Prepared {
                preparation_id,
                expires_at: preparation.expires_at,
            },
            action,
            contract_id,
            version_no: preparation.version_no,
            expected_version: preparation.expected_version,
            impact: preparation.impact,
            preview_digest,
            confirmation_nonce: preparation.nonce,
        })
    }

    pub async fn confirm(
        &self,
        request: &RequestIdentity,
        idempotency_key: &str,
        input: ConfirmInput,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        if input.expected_version < 1 {
            return Err(Error::InvalidRequest);
        }
        let operation = Operation::Confirm(input.action);
        let key = WriteKey::new(request, operation, idempotency_key, input)?;
        if let Some(response) = self.replay(request, &key, now).await? {
            return Ok(response);
        }
        let mut rejection = None;
        let result = async {
            let preparation = self
                .owned_preparation(
                    request,
                    input.contract_id,
                    input.preparation_id,
                    input.action,
                )
                .await?;
            rejection = Some((preparation.target, preparation.rejection_context()));
            request.require_current_credentials(now)?;
            self.authority
                .authorize(request, operation, preparation.access())
                .await?;
            self.execute_confirmation(request, &key, input, preparation, now)
                .await
        }
        .await;
        self.complete_write(request, &key, result, rejection, now)
            .await
    }

    async fn execute_confirmation(
        &self,
        request: &RequestIdentity,
        key: &WriteKey,
        input: ConfirmInput,
        preparation: Preparation,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        let operation = key.operation;
        check_preparation(&preparation, now)?;
        let expected = preparation.digest(&preparation.impact, preparation.source_digest)?;
        let challenge_matches = expected.ct_eq(&input.preview_digest)
            & preparation.nonce.ct_eq(&input.confirmation_nonce);
        if !bool::from(challenge_matches) || input.expected_version != preparation.expected_version
        {
            return Err(Error::ConfirmationMismatch);
        }
        let contract = self
            .load(request, preparation.target.contract_id, operation)
            .await?;
        contract.check_draft(preparation.expected_version)?;
        if contract.linked_source() != Some(preparation.source) {
            return Err(ContractError::ContentRevisionMismatch.into());
        }
        let result = self
            .verify(request, operation, contract, &preparation.action, now)
            .await?;
        let verified_digest = preparation.digest(&result.impact, result.source_digest)?;
        if !bool::from(verified_digest.ct_eq(&input.preview_digest)) {
            return Err(Error::ConfirmationMismatch);
        }
        let valid_until = result.valid_until.min(preparation.expires_at);
        if result.performed_at >= valid_until {
            return Err(Error::ConfirmationExpired);
        }

        let (response, events, applied_candidate) =
            confirmation_result(&preparation.action, &result.contract, &result.impact)?;
        let access = preparation.access();
        self.persist(
            request,
            key,
            access,
            Effect::Confirm(Box::new(Approval {
                preparation_id: preparation.id,
                original_request: preparation.original_request,
                contract: result.contract,
                expected_version: preparation.expected_version,
                valid_until,
                applied_candidate,
            })),
            response,
            events,
            now,
        )
        .await
    }

    async fn owned_preparation(
        &self,
        request: &RequestIdentity,
        contract_id: Uuid,
        id: Uuid,
        action: ActionKind,
    ) -> Result<Preparation, Error> {
        let preparation = self
            .store
            .preparation(request.tenant_id, request.principal_id, contract_id, id)
            .await?
            .ok_or(Error::NotFound)?;
        if preparation.original_request.tenant_id != request.tenant_id
            || preparation.target.tenant_id != request.tenant_id
            || preparation.original_request.principal_id != request.principal_id
            || preparation.target.contract_id != contract_id
            || preparation.id != id
            || preparation.action.kind() != action
        {
            return Err(Error::NotFound);
        }
        Ok(preparation)
    }

    async fn verify(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        mut contract: Contract,
        action: &Action,
        now: DateTime<Utc>,
    ) -> Result<VerifiedEffect, Error> {
        let source = contract
            .linked_source()
            .ok_or(ContractError::ContentRevisionMismatch)?;
        let verified = self
            .authority
            .verify_action(request, operation, Target::from(&contract), source, action)
            .await?;
        if verified.source != source {
            return Err(ContractError::ContentRevisionMismatch.into());
        }
        let performed_at = now.max(verified.admitted_at);
        let valid_until = verified
            .valid_until
            .map_or(request.credential_expires_at, |expiry| {
                expiry.min(request.credential_expires_at)
            });
        if valid_until <= performed_at {
            return Err(Error::Forbidden);
        }
        let actor = request.principal_id.try_into()?;
        let expected_version = contract.aggregate_version();
        let (impact, candidate_identity) = match action {
            Action::Apply {
                candidate,
                selected_fields,
            } => {
                let candidate_view = verified.candidate.ok_or(Error::CandidateStale)?;
                if self
                    .store
                    .candidate_applied(Target::from(&contract), *candidate)
                    .await?
                {
                    return Err(Error::AlreadyApplied);
                }
                apply_impact(
                    &mut contract,
                    *candidate,
                    selected_fields,
                    candidate_view,
                    actor,
                    performed_at,
                )?
            }
            Action::Sign { version_no } => {
                if verified.candidate.is_some() {
                    return Err(Error::Unavailable);
                }
                contract.sign(expected_version, *version_no, source, actor, performed_at)?;
                (
                    ApprovalImpact::Sign {
                        revision_id: source.revision_id().get(),
                        from: crate::domain::ContractStatus::Draft,
                        to: crate::domain::ContractStatus::Signed,
                    },
                    None,
                )
            }
        };
        let source_digest = digest((
            "contract_action_source.v1",
            source.document_id(),
            source.revision_id(),
            source.content_revision(),
            hex::encode(source.sha256()),
            candidate_identity,
        ))?;
        Ok(VerifiedEffect {
            contract,
            impact,
            source_digest,
            valid_until,
            performed_at,
        })
    }
}

type CandidateIdentity = (Uuid, i64, Uuid, i64, Uuid);

fn apply_impact(
    contract: &mut Contract,
    candidate: CandidateRef,
    selected_fields: &BTreeSet<FieldName>,
    verified: VerifiedCandidate,
    actor: PrincipalId,
    performed_at: DateTime<Utc>,
) -> Result<(ApprovalImpact, Option<CandidateIdentity>), Error> {
    let review = verified.patch.provenance().review();
    if candidate != review.candidate() || verified.run_no < 1 {
        return Err(Error::CandidateStale);
    }
    if verified.patch.selected_fields() != *selected_fields {
        return Err(ContractError::EvidenceMissing.into());
    }
    let old_fields = contract.current().fields().clone();
    contract.apply_candidate(
        contract.aggregate_version(),
        verified.patch,
        actor,
        performed_at,
    )?;
    let version = contract.current();
    let evidence = version.candidate().ok_or(Error::Unavailable)?.evidence();
    let changes = evidence
        .iter()
        .map(|item| {
            let (line_start, line_end) = item.line_range();
            FieldChange {
                field: item.field(),
                from: FieldValue::read(&old_fields, item.field()),
                to: FieldValue::read(version.fields(), item.field()),
                evidence: EvidenceLocation {
                    revision_id: item.revision_id().get(),
                    line_start,
                    line_end,
                },
            }
        })
        .collect();
    let impact = ApprovalImpact::Apply {
        candidate_id: candidate.candidate_id().get(),
        candidate_version: candidate.version(),
        review_id: review.review_id().get(),
        changes,
    };
    Ok((
        impact,
        Some((
            candidate.job_id().get(),
            verified.run_no,
            candidate.candidate_id().get(),
            candidate.version(),
            review.review_id().get(),
        )),
    ))
}

fn check_preparation(preparation: &Preparation, now: DateTime<Utc>) -> Result<(), Error> {
    if preparation.consumed {
        return Err(Error::ConfirmationConsumed);
    }
    if now >= preparation.expires_at {
        return Err(Error::ConfirmationExpired);
    }
    Ok(())
}

fn confirmation_result(
    action: &Action,
    contract: &Contract,
    impact: &ApprovalImpact,
) -> Result<(Response, Vec<Event>, Option<CandidateRef>), Error> {
    let target = Target::from(contract);
    let aggregate_version = contract.aggregate_version();
    let version_no = contract.current().number();
    match (action, impact) {
        (
            Action::Apply {
                candidate,
                selected_fields,
            },
            ApprovalImpact::Apply {
                changes, review_id, ..
            },
        ) => {
            let source = contract.current().source().ok_or(Error::Unavailable)?;
            let changed_fields = changes
                .iter()
                .filter(|change| change.from != change.to)
                .map(|change| change.field)
                .collect();
            Ok((
                Response::Applied {
                    target,
                    aggregate_version,
                    version_no,
                    applied_fields: selected_fields.clone(),
                },
                vec![
                    Event::new(
                        contract,
                        EventKind::VersionCreated {
                            source_kind: VersionOrigin::Candidate,
                        },
                    ),
                    Event::new(
                        contract,
                        EventKind::FieldsApplied {
                            candidate_id: candidate.candidate_id().get(),
                            candidate_version: candidate.version(),
                            review_id: *review_id,
                            revision_id: source.revision_id().get(),
                            changed_fields,
                        },
                    ),
                ],
                Some(*candidate),
            ))
        }
        (Action::Sign { .. }, ApprovalImpact::Sign { .. }) => {
            let signature = contract.signature().ok_or(Error::Unavailable)?;
            let source = contract.current().source().ok_or(Error::Unavailable)?;
            Ok((
                Response::Signed {
                    target,
                    aggregate_version,
                    signature,
                },
                vec![Event::new(
                    contract,
                    EventKind::VersionSigned {
                        document_id: source.document_id().get(),
                        revision_id: source.revision_id().get(),
                        signed_at: signature.signed_at,
                    },
                )],
                None,
            ))
        }
        _ => Err(Error::Unavailable),
    }
}
