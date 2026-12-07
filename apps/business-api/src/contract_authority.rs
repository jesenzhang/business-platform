//! Contract use cases consult the owning application/query ports.

use std::{collections::BTreeSet, future::Future, sync::Arc};

use async_trait::async_trait;
use chrono::Utc;
use contract::{
    application::{
        Action, ActionKind, Authority, Error, Operation, ReadScope, ReplayAccess, RequestIdentity,
        Target, VerifiedAction, VerifiedCandidate,
    },
    domain::{
        AcceptedReview, CandidatePatch, CandidateProvenance, CandidateRef, CandidateValue,
        ContractError, DocumentRevisionRef, EvidenceRef, FieldName, Money,
    },
};
use document::query::{DocumentStatusView, ManagedDocumentQuery, ManagedDocumentRevision};
use document_processing::{
    contract_profile::{verify_contract_suggestions, CONTRACT_FIELDS_V1},
    extract_text_artifact,
    ports::{ContractRunQuery, ProcessingJobDetail, ProcessingJobQuery},
    CandidatePayload, ExtractionCandidate, ExtractionRequest, FieldExtractionProfile,
    ProcessingJobStatus, ReviewDecision,
};
use identity::ports::IdentityQueryPort;
use object_storage::{ObjectKey, ObjectStorageClient};
use organization::ports::OrganizationQueryPort;
use policy::ports::PolicyQueryPort;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::contract_policy::ContractPolicy;

#[derive(Clone)]
pub(crate) struct IamAuthorities {
    pub identity: Arc<dyn IdentityQueryPort>,
    pub organization: Arc<dyn OrganizationQueryPort>,
    pub policy: Arc<dyn PolicyQueryPort>,
}

#[derive(Clone)]
pub struct ContractAuthority {
    pub(crate) policy: ContractPolicy,
    pub(crate) documents: Arc<dyn ManagedDocumentQuery>,
    pub(crate) runs: Arc<dyn ContractRunQuery>,
    pub(crate) jobs: Arc<dyn ProcessingJobQuery>,
    pub(crate) storage: Arc<dyn ObjectStorageClient>,
    pub(crate) iam: IamAuthorities,
}

#[derive(Eq, PartialEq)]
struct OwnerVersions {
    identity: (i64, i64),
    organization: i64,
    policy: (i64, i64),
    document: Option<i64>,
    extraction: Option<(Uuid, i64, i64)>,
}

impl ContractAuthority {
    async fn revision(
        &self,
        target: Target,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<Option<ManagedDocumentRevision>, Error> {
        self.documents
            .revision(
                target.tenant_id,
                target.contract_id,
                document_id,
                revision_id,
            )
            .await
            .map_err(|_| Error::Unavailable)
    }

    async fn latest(
        &self,
        target: Target,
        source: DocumentRevisionRef,
    ) -> Result<Option<ProcessingJobDetail>, Error> {
        self.runs
            .latest_contract_run(
                target.tenant_id,
                source.document_id().get(),
                source.revision_id().get(),
            )
            .await
            .map_err(|_| Error::Unavailable)
    }

    async fn versions(
        &self,
        request: &RequestIdentity,
        target: Target,
        source: DocumentRevisionRef,
        action: ActionKind,
    ) -> Result<OwnerVersions, Error> {
        let extraction = async {
            if action == ActionKind::Sign {
                return Ok(None);
            }
            let latest = self.latest(target, source).await?;
            latest
                .map(|detail| {
                    Ok::<_, Error>((
                        detail.job.id(),
                        detail.job.contract_run_no().ok_or(Error::Unavailable)?,
                        detail.job.aggregate_version().value(),
                    ))
                })
                .transpose()
        };
        let (identity, organization, policy, document, extraction) = tokio::join!(
            self.iam
                .identity
                .authority_versions(request.tenant_id, request.principal_id),
            self.iam.organization.authority_version(request.tenant_id),
            self.iam.policy.authority_versions(request.tenant_id),
            self.revision(
                target,
                source.document_id().get(),
                source.revision_id().get()
            ),
            extraction,
        );
        Ok(OwnerVersions {
            identity: identity.map_err(|_| Error::Unavailable)?,
            organization: organization.map_err(|_| Error::Unavailable)?,
            policy: policy.map_err(|_| Error::Unavailable)?,
            document: document?.map(|proof| proof.document_version),
            extraction: extraction?,
        })
    }

    pub(crate) async fn managed_revision(
        &self,
        target: Target,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<ManagedDocumentRevision, Error> {
        self.revision(target, document_id, revision_id)
            .await?
            .ok_or(Error::NotFound)
    }

    async fn verified_candidate(
        &self,
        target: Target,
        source: DocumentRevisionRef,
        proof: &ManagedDocumentRevision,
        candidate_ref: CandidateRef,
        selected: &BTreeSet<FieldName>,
    ) -> Result<VerifiedCandidate, Error> {
        let detail = self
            .latest(target, source)
            .await?
            .ok_or(Error::CandidateStale)?;
        let candidate = detail.candidate.as_ref().ok_or(Error::CandidateStale)?;
        let review = detail.review.as_ref().ok_or(Error::CandidateStale)?;
        if detail.job.status() != ProcessingJobStatus::Succeeded
            || detail.job.id() != candidate_ref.job_id().get()
            || !matches_candidate(target, source, candidate_ref, candidate)
            || candidate.prompt_version != CONTRACT_FIELDS_V1
            || review.tenant_id != target.tenant_id
            || review.candidate_id != candidate.id()
            || review.candidate_version != candidate.version()
            || review.decision != ReviewDecision::Accepted
            || review.patch.is_some()
        {
            return Err(Error::CandidateStale);
        }
        let run_no = detail.job.contract_run_no().ok_or(Error::CandidateStale)?;
        let accepted = AcceptedReview::new(
            candidate_ref,
            source,
            review.id.try_into()?,
            review.reviewer_id.try_into()?,
        );
        let patch = self
            .verify_fields(target, proof, candidate, accepted, selected)
            .await?;
        Ok(VerifiedCandidate { run_no, patch })
    }

    async fn verify_fields(
        &self,
        target: Target,
        proof: &ManagedDocumentRevision,
        candidate: &ExtractionCandidate,
        accepted: AcceptedReview,
        selected: &BTreeSet<FieldName>,
    ) -> Result<CandidatePatch, Error> {
        let object = ObjectKey::new(proof.storage_key()).map_err(|_| Error::Unavailable)?;
        let bytes = self
            .storage
            .get_object(&object)
            .await
            .map_err(|_| Error::Unavailable)?;
        if !proof.matches_bytes(&bytes) {
            return Err(ContractError::ContentRevisionMismatch.into());
        }
        let artifact = extract_text_artifact(&proof.mime, proof.revision_no, &bytes, bytes.len())
            .map_err(|_| ContractError::EvidenceMissing)?;
        let request = ExtractionRequest {
            tenant_id: target.tenant_id,
            job_id: candidate.job_id(),
            profile: FieldExtractionProfile::ContractFieldsV1,
            content_revision: proof.revision_no,
            content_type: proof.mime.clone(),
            line_count: artifact.line_count,
            character_count: artifact.character_count,
            text: artifact.text,
        };
        let proposals = proposals(candidate, selected, proof.revision_no)?;
        let (payload, evidence) = verify_contract_suggestions(&request, &proposals)
            .map_err(|_| ContractError::EvidenceMissing)?;
        if evidence.len() != selected.len() {
            return Err(ContractError::EvidenceMissing.into());
        }
        let values = selected
            .iter()
            .map(|field| candidate_value(&payload, *field))
            .collect::<Result<Vec<_>, _>>()?;
        let mut references = Vec::with_capacity(selected.len());
        for field in selected {
            let key = field_key(*field);
            let item = evidence
                .iter()
                .find(|item| item.field == key)
                .ok_or(ContractError::EvidenceMissing)?;
            references.push(EvidenceRef::new(
                *field,
                proof.revision_id.try_into()?,
                item.source.line_start,
                item.source.line_end,
            )?);
        }
        Ok(CandidatePatch::new(
            CandidateProvenance::new(accepted, references)?,
            values,
        )?)
    }
}

#[async_trait]
impl Authority for ContractAuthority {
    async fn authorize(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        access: ReplayAccess,
    ) -> Result<(), Error> {
        self.policy.check(request, operation, access).await?;
        if let ReplayAccess::Document {
            target,
            document_id,
            revision_id,
        } = access
        {
            self.managed_revision(target, document_id, revision_id)
                .await?;
        }
        Ok(())
    }

    async fn list_scope(&self, request: &RequestIdentity) -> Result<ReadScope, Error> {
        self.policy.list_scope(request).await
    }

    async fn active_document(
        &self,
        _: &RequestIdentity,
        target: Target,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<DocumentRevisionRef, Error> {
        source_from_proof(
            &self
                .managed_revision(target, document_id, revision_id)
                .await?,
            true,
        )
    }

    async fn visible_document(
        &self,
        request: &RequestIdentity,
        target: Target,
        source: DocumentRevisionRef,
    ) -> Result<bool, Error> {
        self.policy
            .check(request, Operation::Read, access_for(target, source))
            .await?;
        match self
            .revision(
                target,
                source.document_id().get(),
                source.revision_id().get(),
            )
            .await?
        {
            Some(proof) => Ok(source_from_proof(&proof, false)? == source),
            None => Ok(false),
        }
    }

    async fn visible_candidate(
        &self,
        _: &RequestIdentity,
        target: Target,
        provenance: &CandidateProvenance,
    ) -> Result<bool, Error> {
        let reference = provenance.review().candidate();
        let detail = self
            .jobs
            .detail(target.tenant_id, reference.job_id().get())
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok(detail.is_some_and(|detail| {
            detail.candidate.is_some_and(|candidate| {
                matches_candidate(target, provenance.review().source(), reference, &candidate)
            }) && detail
                .review
                .is_some_and(|review| review.id == provenance.review().review_id().get())
        }))
    }

    async fn verify_action(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        target: Target,
        source: DocumentRevisionRef,
        action: &Action,
    ) -> Result<VerifiedAction, Error> {
        let decision = async {
            let until = self
                .policy
                .valid_until(request, operation, access_for(target, source))
                .await?;
            let proof = self
                .managed_revision(
                    target,
                    source.document_id().get(),
                    source.revision_id().get(),
                )
                .await?;
            if source_from_proof(&proof, true)? != source {
                return Err(ContractError::ContentRevisionMismatch.into());
            }
            let candidate = match action {
                Action::Sign { .. } => None,
                Action::Apply {
                    candidate,
                    selected_fields,
                } => Some(
                    self.verified_candidate(target, source, &proof, *candidate, selected_fields)
                        .await?,
                ),
            };
            Ok::<_, Error>((candidate, until))
        };
        let ((candidate, until), admitted_at) = collect_authority(
            || self.versions(request, target, source, action.kind()),
            decision,
        )
        .await?;
        let valid_until = until.map_or(request.credential_expires_at, |value| {
            value.min(request.credential_expires_at)
        });
        if admitted_at >= valid_until {
            return Err(Error::ConfirmationExpired);
        }
        Ok(VerifiedAction {
            source,
            candidate,
            admitted_at,
            valid_until: Some(valid_until),
        })
    }
}

/// Admit the decision only if every applicable owner version remained stable.
async fn collect_authority<T, Versions: Eq, Read: Future<Output = Result<Versions, Error>>>(
    mut versions: impl FnMut() -> Read,
    decision: impl Future<Output = Result<T, Error>>,
) -> Result<(T, chrono::DateTime<Utc>), Error> {
    let first = versions().await?;
    let decision = decision.await;
    let admitted_at = Utc::now();
    let last = versions().await?;
    if first != last {
        return Err(Error::AuthorityChanged);
    }
    Ok((decision?, admitted_at))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use document::{
        application::{CreateDocumentCommand, CreateDocumentMetadata},
        domain::DocumentRepository,
        ports::CreateDocumentUnitOfWork,
    };
    use policy::{
        domain::ResourceScope,
        ports::{
            BindRoleCommit, CreateRoleCommit, MutationActorKind, MutationContext,
            PolicyCommandPort, RevokeBindingCommit,
        },
    };

    #[derive(Clone, Copy)]
    enum RevokeDuring {
        BeforeDecision,
        BeforeTailRead,
        AfterTailRead,
    }

    fn audit(actor: Uuid) -> MutationContext {
        MutationContext {
            actor_id: actor.to_string(),
            actor_kind: MutationActorKind::User,
            operation_id: Uuid::now_v7(),
            trace_id: None,
            reason: None,
        }
    }

    async fn revoke_interleavings(
        command: &dyn PolicyCommandPort,
        query: &dyn PolicyQueryPort,
    ) -> anyhow::Result<()> {
        let tenant_id = Uuid::now_v7();
        let actor = Uuid::now_v7();
        let role = command
            .create_role(CreateRoleCommit {
                tenant_id,
                role_id: None,
                stable_key: "contract-snapshot".to_owned(),
                display_name: "Contract snapshot".to_owned(),
                audit: audit(actor),
                idempotency_key: None,
                now: Utc::now(),
            })
            .await?
            .role;
        for when in [
            RevokeDuring::BeforeDecision,
            RevokeDuring::BeforeTailRead,
            RevokeDuring::AfterTailRead,
        ] {
            let user_id = Uuid::now_v7();
            let binding = command
                .bind_role(BindRoleCommit {
                    tenant_id,
                    binding_id: None,
                    user_id,
                    role_id: role.role_id(),
                    scope: ResourceScope::Tenant,
                    effective_at: Utc::now(),
                    expires_at: None,
                    audit: audit(actor),
                    idempotency_key: None,
                    now: Utc::now(),
                })
                .await?
                .binding;
            let revoke = || async {
                command
                    .revoke_binding(RevokeBindingCommit {
                        tenant_id,
                        binding_id: binding.binding_id(),
                        expected_version: binding.version().value(),
                        audit: audit(actor),
                        idempotency_key: None,
                        now: Utc::now(),
                    })
                    .await
                    .map_err(|_| Error::Unavailable)?;
                Ok::<_, Error>(())
            };
            let observations = AtomicUsize::new(0);
            let read = || async {
                let observation = observations.fetch_add(1, Ordering::Relaxed);
                if observation == 1 && matches!(when, RevokeDuring::BeforeTailRead) {
                    revoke().await?;
                }
                let versions = query
                    .authority_versions(tenant_id)
                    .await
                    .map_err(|_| Error::Unavailable)?;
                if (observation == 0 && matches!(when, RevokeDuring::BeforeDecision))
                    || (observation == 1 && matches!(when, RevokeDuring::AfterTailRead))
                {
                    revoke().await?;
                }
                Ok(versions)
            };
            let decision = async {
                let current = query
                    .get_binding(tenant_id, binding.binding_id())
                    .await
                    .map_err(|_| Error::Unavailable)?
                    .ok_or(Error::Forbidden)?;
                if current.status() != binding.status() {
                    return Err(Error::Forbidden);
                }
                Ok(())
            };
            let result = collect_authority(read, decision).await;
            assert_eq!(observations.load(Ordering::Relaxed), 2);
            match when {
                RevokeDuring::BeforeDecision | RevokeDuring::BeforeTailRead => {
                    assert_eq!(result, Err(Error::AuthorityChanged));
                }
                RevokeDuring::AfterTailRead => assert!(result.is_ok()),
            }
        }
        Ok(())
    }

    async fn document_interleavings(
        store: Arc<impl CreateDocumentUnitOfWork + DocumentRepository + 'static>,
        query: &dyn ManagedDocumentQuery,
    ) -> anyhow::Result<()> {
        for when in [
            RevokeDuring::BeforeDecision,
            RevokeDuring::BeforeTailRead,
            RevokeDuring::AfterTailRead,
        ] {
            let tenant = Uuid::now_v7();
            let contract = Uuid::now_v7();
            let document = Uuid::now_v7();
            let revision = Uuid::now_v7();
            let create = CreateDocumentMetadata::new(store.clone());
            let initial = CreateDocumentCommand {
                tenant_id: tenant,
                user_id: Uuid::now_v7(),
                original_filename: "authority-fixture.txt".to_owned(),
                content_type: "text/plain".to_owned(),
                object_key: "source".to_owned(),
                size_bytes: Some(12),
                sha256: Some(hex::encode([4; 32])),
                revision_id: Some(revision),
                idempotency_key: "snapshot-source".to_owned(),
            };
            create
                .reserve_managed(document, contract, initial.clone())
                .await?;
            create.execute_managed(document, contract, initial).await?;
            let load_revision = || async {
                query
                    .revision(tenant, contract, document, revision)
                    .await
                    .map_err(|_| Error::Unavailable)?
                    .ok_or(Error::NotFound)
            };
            let advance = || async {
                let mut current = store
                    .load(tenant, document)
                    .await
                    .map_err(|_| Error::Unavailable)?
                    .ok_or(Error::NotFound)?;
                let expected = current.aggregate_version();
                let next = current
                    .replace_content_revision_with_sha256(
                        "source".to_owned(),
                        None,
                        Some(hex::encode([5; 32])),
                    )
                    .map_err(|_| Error::Unavailable)?;
                store
                    .save(&current, Some(&next), expected)
                    .await
                    .map_err(|_| Error::Unavailable)
            };
            let reads = AtomicUsize::new(0);
            let versions = || async {
                let index = reads.fetch_add(1, Ordering::Relaxed);
                if index == 1 && matches!(when, RevokeDuring::BeforeTailRead) {
                    advance().await?;
                }
                let version = load_revision().await?.document_version;
                if (index == 0 && matches!(when, RevokeDuring::BeforeDecision))
                    || (index == 1 && matches!(when, RevokeDuring::AfterTailRead))
                {
                    advance().await?;
                }
                Ok(version)
            };
            let decision = async {
                let proof = load_revision().await?;
                if !proof.is_current {
                    return Err(Error::Domain(ContractError::ContentRevisionMismatch));
                }
                Ok(proof.document_version)
            };
            let result = collect_authority(versions, decision).await;
            assert_eq!(reads.load(Ordering::Relaxed), 2);
            assert!(!load_revision().await?.is_current);
            match when {
                RevokeDuring::BeforeDecision | RevokeDuring::BeforeTailRead => {
                    assert_eq!(result, Err(Error::AuthorityChanged));
                }
                RevokeDuring::AfterTailRead => assert_eq!(result?.0, 1),
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn authority_snapshot_real_sqlite() -> anyhow::Result<()> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        document_sqlite::MIGRATOR.run(&pool).await?;
        document_processing_sqlite::run_migrations(&pool).await?;
        policy_sqlite::run_migrations(&pool).await?;
        let store = Arc::new(policy_sqlite::SqlitePolicyStore::new(pool.clone()));
        revoke_interleavings(store.command_port().as_ref(), store.query_port().as_ref()).await?;
        document_interleavings(
            Arc::new(
                document_sqlite::SqliteCreateDocumentUnitOfWork::with_unified_audit(pool.clone()),
            ),
            &document_sqlite::SqliteDocumentDetailQuery::new(pool),
        )
        .await
    }

    #[tokio::test]
    #[ignore = "requires a dedicated PostgreSQL database via DATABASE_URL; real infrastructure CI runs it"]
    async fn authority_snapshot_real_postgres() -> anyhow::Result<()> {
        let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
        runtime_migration::MIGRATOR.run(&pool).await?;
        let store = Arc::new(policy_postgres::PostgresPolicyStore::new(pool.clone()));
        revoke_interleavings(store.command_port().as_ref(), store.query_port().as_ref()).await?;
        document_interleavings(
            Arc::new(document_postgres::PostgresCreateDocumentUnitOfWork::new(
                pool.clone(),
            )),
            &document_postgres::PostgresDocumentDetailQuery::new(pool),
        )
        .await
    }
}

fn access_for(target: Target, source: DocumentRevisionRef) -> ReplayAccess {
    ReplayAccess::Document {
        target,
        document_id: source.document_id().get(),
        revision_id: source.revision_id().get(),
    }
}

fn source_from_proof(
    proof: &ManagedDocumentRevision,
    active: bool,
) -> Result<DocumentRevisionRef, Error> {
    if active && (!proof.is_current || proof.status != DocumentStatusView::Active) {
        return Err(ContractError::ContentRevisionMismatch.into());
    }
    Ok(DocumentRevisionRef::new(
        proof.binding.document_id.try_into()?,
        proof.revision_id.try_into()?,
        proof.revision_no,
        proof.sha256,
    )?)
}

fn matches_candidate(
    target: Target,
    source: DocumentRevisionRef,
    reference: CandidateRef,
    candidate: &ExtractionCandidate,
) -> bool {
    candidate.tenant_id() == target.tenant_id
        && candidate.job_id() == reference.job_id().get()
        && candidate.id() == reference.candidate_id().get()
        && candidate.version() == reference.version()
        && candidate.document_revision_id() == Some(source.revision_id().get())
        && candidate.content_revision() == source.content_revision()
}

fn field_key(field: FieldName) -> &'static str {
    match field {
        FieldName::Title => "title",
        FieldName::Amount => "amount",
        FieldName::EffectiveOn => "effective_on",
        FieldName::ExpiresOn => "expires_on",
    }
}

fn proposals(
    candidate: &ExtractionCandidate,
    selected: &BTreeSet<FieldName>,
    revision: i64,
) -> Result<String, Error> {
    let mut verified_fields = Vec::with_capacity(selected.len());
    for field in selected {
        let key = field_key(*field);
        let value = if *field == FieldName::Title {
            candidate
                .payload
                .title
                .as_ref()
                .map(|title| Value::String(title.clone()))
        } else {
            candidate.payload.fields.get(key).cloned()
        }
        .ok_or(ContractError::EvidenceMissing)?;
        let mut spans = candidate.evidence.iter().filter(|item| item.field == key);
        let span = spans.next().ok_or(ContractError::EvidenceMissing)?;
        if spans.next().is_some() || span.source.content_revision != revision {
            return Err(ContractError::EvidenceMissing.into());
        }
        verified_fields.push(json!({
            "field": key, "value": value, "line_start": span.source.line_start, "line_end": span.source.line_end,
        }));
    }
    Ok(json!({"fields": verified_fields}).to_string())
}

#[derive(Deserialize)]
struct Amount {
    value: String,
    currency: contract::domain::Currency,
}

fn candidate_value(payload: &CandidatePayload, field: FieldName) -> Result<CandidateValue, Error> {
    let missing = ContractError::EvidenceMissing;
    if field == FieldName::Title {
        return Ok(CandidateValue::Title(payload.title.clone().ok_or(missing)?));
    }
    let value = payload.fields.get(field_key(field)).ok_or(missing)?;
    if field == FieldName::Amount {
        let amount: Amount = serde_json::from_value(value.clone()).map_err(|_| missing)?;
        return Ok(CandidateValue::Amount(Money::parse(
            &amount.value,
            amount.currency,
        )?));
    }
    let date = serde_json::from_value(value.clone()).map_err(|_| missing)?;
    Ok(if field == FieldName::EffectiveOn {
        CandidateValue::EffectiveOn(date)
    } else {
        CandidateValue::ExpiresOn(date)
    })
}
