//! Use cases and ports for the Contract bounded context.

mod approval;
mod ports;

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::domain::{Contract, ContractError, ContractVersion, Fields};

pub use approval::{
    Action, ActionKind, Approval, ApprovalImpact, ApprovalInput, ConfirmInput, EvidenceLocation,
    FieldChange, FieldValue, Preparation, Prepared, Preview, VerifiedAction, VerifiedCandidate,
};
pub use ports::{
    Authority, Commit, ContractStore, Detail, Effect, Event, EventKind, HistoryItem, HistoryPage,
    ListFilter, ListItem, ListPage, Operation, Page, PreparationAuditRef, ReadScope, Rejection,
    RejectionContext, Replay, ReplayAccess, RequestIdentity, Response, Target, VersionOrigin,
    WriteKey,
};

#[derive(Debug, Error, Clone, Copy, Eq, PartialEq)]
pub enum Error {
    #[error(transparent)]
    Domain(#[from] ContractError),
    #[error("contract resource not found")]
    NotFound,
    #[error("contract operation is forbidden")]
    Forbidden,
    #[error("contract request is invalid")]
    InvalidRequest,
    #[error("contract dependency unavailable")]
    Unavailable,
    #[error("idempotency key was reused")]
    IdempotencyConflict,
    #[error("candidate is stale or not accepted")]
    CandidateStale,
    #[error("candidate has already been applied")]
    AlreadyApplied,
    #[error("confirmation has expired")]
    ConfirmationExpired,
    #[error("confirmation was consumed")]
    ConfirmationConsumed,
    #[error("confirmation does not match its preview")]
    ConfirmationMismatch,
    #[error("source or authorization changed during verification")]
    AuthorityChanged,
}

impl Error {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Domain(ContractError::VersionConflict) => "CONTRACT_VERSION_CONFLICT",
            Self::Domain(ContractError::SignedVersionImmutable) => "SIGNED_VERSION_IMMUTABLE",
            Self::Domain(ContractError::ContentRevisionMismatch) => "CONTENT_REVISION_MISMATCH",
            Self::Domain(ContractError::EvidenceMissing) => "EVIDENCE_MISSING",
            Self::Domain(_) | Self::InvalidRequest => "CONTRACT_VALIDATION_FAILED",
            Self::NotFound => "CONTRACT_NOT_FOUND",
            Self::Forbidden => "CONTRACT_FORBIDDEN",
            Self::Unavailable => "CONTRACT_DEPENDENCY_UNAVAILABLE",
            Self::IdempotencyConflict => "IDEMPOTENCY_KEY_REUSE",
            Self::CandidateStale => "CANDIDATE_STALE",
            Self::AlreadyApplied => "APPLY_ALREADY_COMMITTED",
            Self::ConfirmationExpired => "CONFIRMATION_EXPIRED",
            Self::ConfirmationConsumed => "CONFIRMATION_CONSUMED",
            Self::ConfirmationMismatch => "CONFIRMATION_MISMATCH",
            Self::AuthorityChanged => "AUTHORITY_STATE_CHANGED",
        }
    }
}

/// One use-case service with two dependencies: Contract persistence and owner queries.
pub struct ContractService<S, A> {
    store: S,
    authority: A,
}

impl<S: ContractStore, A: Authority> ContractService<S, A> {
    pub const fn new(store: S, authority: A) -> Self {
        Self { store, authority }
    }

    pub async fn create(
        &self,
        request: &RequestIdentity,
        key: &str,
        organization_unit_id: Uuid,
        fields: Fields,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        let scope = ReplayAccess::Create {
            organization_unit_id,
        };
        self.authority
            .authorize(request, Operation::Create, scope)
            .await?;
        let key = WriteKey::new(
            request,
            Operation::Create,
            key,
            (organization_unit_id, &fields),
        )?;
        if let Some(result) = self.replay(request, &key, now).await? {
            return Ok(result);
        }
        let contract = Contract::create(
            Uuid::now_v7().try_into()?,
            request.tenant_id.try_into()?,
            organization_unit_id.try_into()?,
            fields,
            request.principal_id.try_into()?,
            now,
        )?;
        let result = Response::for_contract(&contract);
        let events = vec![
            Event::new(
                &contract,
                EventKind::Created {
                    organization_unit_id,
                },
            ),
            Event::new(
                &contract,
                EventKind::VersionCreated {
                    source_kind: VersionOrigin::Initial,
                },
            ),
        ];
        self.persist(
            request,
            &key,
            scope,
            Effect::Create(contract),
            result,
            events,
            now,
        )
        .await
    }

    pub async fn list(
        &self,
        request: &RequestIdentity,
        filter: ListFilter,
        page: Page,
    ) -> Result<ListPage, Error> {
        let scope = self.authority.list_scope(request).await?;
        let listed = self
            .store
            .list(request.tenant_id, &scope, &filter, &page)
            .await?;
        if listed
            .items
            .iter()
            .any(|item| item.target.tenant_id != request.tenant_id || !scope.includes(item))
        {
            return Err(Error::Unavailable);
        }
        Ok(listed)
    }

    pub async fn detail(&self, request: &RequestIdentity, id: Uuid) -> Result<Detail, Error> {
        let contract = self.load(request, id, Operation::Read).await?;
        let current = self
            .history_item(request, &contract, contract.current().clone())
            .await;
        let mut linked_source = None;
        if let Some(source) = contract.linked_source() {
            if self
                .authority
                .visible_document(request, Target::from(&contract), source)
                .await
                .unwrap_or(false)
            {
                linked_source = Some(source);
            }
        }
        Ok(Detail {
            current,
            linked_source,
        })
    }

    /// Authorize the target of a Document Management upload.
    pub async fn document_upload_target(
        &self,
        request: &RequestIdentity,
        id: Uuid,
    ) -> Result<(Target, crate::domain::ContractStatus), Error> {
        let contract = self.load(request, id, Operation::Update).await?;
        Ok((Target::from(&contract), contract.status()))
    }

    /// Authorize an exact revision for content preview.
    pub async fn preview_document(
        &self,
        request: &RequestIdentity,
        contract_id: Uuid,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<Target, Error> {
        let contract = self.load(request, contract_id, Operation::Read).await?;
        let target = Target::from(&contract);
        self.authority
            .authorize(
                request,
                Operation::Read,
                ReplayAccess::Document {
                    target,
                    document_id,
                    revision_id,
                },
            )
            .await?;
        if !self
            .store
            .retains_source(target, document_id, revision_id)
            .await?
        {
            return Err(Error::NotFound);
        }
        Ok(target)
    }

    pub async fn history(
        &self,
        request: &RequestIdentity,
        id: Uuid,
        page: Page,
    ) -> Result<HistoryPage, Error> {
        let contract = self.load(request, id, Operation::Read).await?;
        let (versions, next_cursor) = self
            .store
            .versions(Target::from(&contract), contract.current().number(), &page)
            .await?;
        let mut items = Vec::with_capacity(versions.len());
        for version in versions {
            if version.number() > contract.current().number() {
                return Err(Error::Unavailable);
            }
            items.push(self.history_item(request, &contract, version).await);
        }
        Ok(HistoryPage { items, next_cursor })
    }

    pub async fn link(
        &self,
        request: &RequestIdentity,
        key: &str,
        input: LinkInput,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        if input.expected_version < 1 || input.content_revision < 1 {
            return Err(Error::InvalidRequest);
        }
        let key = WriteKey::new(request, Operation::Link, key, input)?;
        if let Some(result) = self.replay(request, &key, now).await? {
            return Ok(result);
        }
        let mut rejection = None;
        let result = async {
            let mut contract = self
                .load(request, input.contract_id, Operation::Link)
                .await?;
            let target = Target::from(&contract);
            let access = ReplayAccess::Document {
                target,
                document_id: input.document_id,
                revision_id: input.revision_id,
            };
            rejection = Some((
                target,
                RejectionContext {
                    expected_version: input.expected_version,
                    version_no: contract.current().number(),
                    ..RejectionContext::default()
                },
            ));
            self.authority
                .authorize(request, Operation::Link, access)
                .await?;
            contract.check_draft(input.expected_version)?;
            let source = self
                .authority
                .active_document(request, target, input.document_id, input.revision_id)
                .await?;
            if source.document_id().get() != input.document_id
                || source.revision_id().get() != input.revision_id
                || source.content_revision() != input.content_revision
            {
                return Err(ContractError::ContentRevisionMismatch.into());
            }
            if let Some((_, context)) = rejection.as_mut() {
                context.document_id = Some(source.document_id().get());
                context.revision_id = Some(source.revision_id().get());
                context.content_revision = Some(source.content_revision());
            }
            contract.link(input.expected_version, source)?;
            let result = Response::for_contract(&contract);
            let events = vec![Event::new(
                &contract,
                EventKind::DocumentLinked {
                    document_id: source.document_id().get(),
                    revision_id: source.revision_id().get(),
                    content_revision: source.content_revision(),
                },
            )];
            self.persist(
                request,
                &key,
                access,
                Effect::Link {
                    contract,
                    expected_version: input.expected_version,
                },
                result,
                events,
                now,
            )
            .await
        }
        .await;
        self.complete_write(request, &key, result, rejection, now)
            .await
    }

    pub async fn update_draft(
        &self,
        request: &RequestIdentity,
        key: &str,
        input: UpdateInput,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        if input.expected_version < 1 {
            return Err(Error::InvalidRequest);
        }
        let key = WriteKey::new(request, Operation::Update, key, &input)?;
        if let Some(result) = self.replay(request, &key, now).await? {
            return Ok(result);
        }
        let mut rejection = None;
        let result = async {
            let mut contract = self
                .load(request, input.contract_id, Operation::Update)
                .await?;
            let target = Target::from(&contract);
            let access = ReplayAccess::Contract(target);
            rejection = Some((
                target,
                RejectionContext::on_contract(&contract, input.expected_version),
            ));
            contract.update_draft(
                input.expected_version,
                input.fields,
                request.principal_id.try_into()?,
                now,
            )?;
            let result = Response::for_contract(&contract);
            let events = vec![Event::new(
                &contract,
                EventKind::VersionCreated {
                    source_kind: VersionOrigin::Manual,
                },
            )];
            self.persist(
                request,
                &key,
                access,
                Effect::Update {
                    contract,
                    expected_version: input.expected_version,
                },
                result,
                events,
                now,
            )
            .await
        }
        .await;
        self.complete_write(request, &key, result, rejection, now)
            .await
    }

    async fn complete_write(
        &self,
        request: &RequestIdentity,
        key: &WriteKey,
        result: Result<Response, Error>,
        rejection: Option<(Target, RejectionContext)>,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        let error = match result {
            Ok(response) => return Ok(response),
            Err(error) => error,
        };
        // A matching writer can commit after the first receipt miss and before
        // this request observes the newer aggregate, source, or preparation.
        let error = match self.replay(request, key, now).await {
            Ok(Some(response)) => return Ok(response),
            Ok(None) => error,
            Err(replay_error) => replay_error,
        };
        if let Some((target, context)) = rejection {
            self.store
                .record_rejection(Rejection {
                    request: *request,
                    target,
                    operation: key.operation,
                    context,
                    code: error.code(),
                })
                .await?;
        }
        Err(error)
    }

    async fn load(
        &self,
        request: &RequestIdentity,
        id: Uuid,
        operation: Operation,
    ) -> Result<Contract, Error> {
        let contract = self
            .store
            .get(request.tenant_id, id)
            .await?
            .ok_or(Error::NotFound)?;
        if contract.tenant_id().get() != request.tenant_id || contract.id().get() != id {
            return Err(Error::NotFound);
        }
        self.authority
            .authorize(
                request,
                operation,
                ReplayAccess::Contract(Target::from(&contract)),
            )
            .await?;
        Ok(contract)
    }

    async fn history_item(
        &self,
        request: &RequestIdentity,
        contract: &Contract,
        version: ContractVersion,
    ) -> HistoryItem {
        let target = Target::from(contract);
        let mut item = HistoryItem {
            target,
            version_no: version.number(),
            aggregate_version: contract.aggregate_version(),
            status: contract.status(),
            recorded_at: version.recorded_at(),
            fields: version.fields().clone(),
            signature: contract
                .signature()
                .filter(|signature| signature.version_no == version.number()),
            source: None,
            candidate: None,
        };
        if let Some(source) = version.source() {
            if self
                .authority
                .visible_document(request, target, source)
                .await
                .unwrap_or(false)
            {
                item.source = Some(source);
                if let Some(candidate) = version.candidate() {
                    if self
                        .authority
                        .visible_candidate(request, target, candidate)
                        .await
                        .unwrap_or(false)
                    {
                        item.candidate = Some(candidate.clone());
                    }
                }
            }
        }
        item
    }

    async fn replay(
        &self,
        request: &RequestIdentity,
        key: &WriteKey,
        now: DateTime<Utc>,
    ) -> Result<Option<Response>, Error> {
        let Some(replay) = self.store.replay(key, now).await? else {
            return Ok(None);
        };
        self.authorize_replay(request, key.operation, &replay, now)
            .await?;
        if replay.fingerprint != key.fingerprint {
            return Err(Error::IdempotencyConflict);
        }
        Ok(Some(replay.response))
    }

    async fn authorize_replay(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        replay: &Replay,
        now: DateTime<Utc>,
    ) -> Result<(), Error> {
        request.require_current_credentials(now)?;
        if replay
            .access
            .tenant_id()
            .is_some_and(|tenant| tenant != request.tenant_id)
        {
            return Err(Error::NotFound);
        }
        self.authority
            .authorize(request, operation, replay.access)
            .await?;
        if let ReplayAccess::Create { .. } = replay.access {
            let Response::Contract { target, .. } = &replay.response else {
                return Err(Error::Unavailable);
            };
            if target.tenant_id != request.tenant_id {
                return Err(Error::NotFound);
            }
            self.authority
                .authorize(request, Operation::Read, ReplayAccess::Contract(*target))
                .await?;
        }
        Ok(())
    }

    /// A port commits the entire effect or none, including Audit, Outbox, and replay receipt.
    #[allow(clippy::too_many_arguments)]
    async fn persist(
        &self,
        request: &RequestIdentity,
        key: &WriteKey,
        access: ReplayAccess,
        effect: Effect,
        response: Response,
        events: Vec<Event>,
        now: DateTime<Utc>,
    ) -> Result<Response, Error> {
        let operation = key.operation;
        let expires_at = now
            .checked_add_signed(Duration::hours(24))
            .ok_or(Error::InvalidRequest)?;
        let outcome = self
            .store
            .commit(Commit {
                request: *request,
                key: key.clone(),
                access,
                effect,
                response,
                events,
                expires_at,
            })
            .await?;
        if outcome.replayed {
            self.authorize_replay(request, operation, &outcome, now)
                .await?;
            if outcome.fingerprint != key.fingerprint {
                return Err(Error::IdempotencyConflict);
            }
        }
        Ok(outcome.response)
    }
}

impl RejectionContext {
    fn on_contract(contract: &Contract, expected_version: i64) -> Self {
        let source = contract.linked_source();
        Self {
            expected_version,
            version_no: contract.current().number(),
            document_id: source.map(|source| source.document_id().get()),
            revision_id: source.map(|source| source.revision_id().get()),
            content_revision: source.map(crate::domain::DocumentRevisionRef::content_revision),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Serialize)]
pub struct LinkInput {
    pub contract_id: Uuid,
    pub document_id: Uuid,
    pub revision_id: Uuid,
    pub content_revision: i64,
    pub expected_version: i64,
}

#[derive(Clone, Serialize)]
pub struct UpdateInput {
    pub contract_id: Uuid,
    pub expected_version: i64,
    pub fields: Fields,
}

pub(crate) fn digest(data: impl Serialize) -> Result<[u8; 32], Error> {
    let bytes = serde_json::to_vec(&data).map_err(|_| Error::Unavailable)?;
    Ok(Sha256::digest(bytes).into())
}

#[cfg(test)]
mod tests;
