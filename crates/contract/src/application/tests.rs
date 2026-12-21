use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use chrono::Duration;

use crate::domain::{
    AcceptedReview, CandidatePatch, CandidateProvenance, CandidateRef, CandidateValue,
    ContractStatus, DocumentRevisionRef, EvidenceRef, FieldName,
};

use super::*;

#[derive(Default)]
struct Database {
    contracts: BTreeMap<(Uuid, Uuid), Contract>,
    versions: BTreeMap<(Uuid, Uuid, i64), ContractVersion>,
    preparations: BTreeMap<Uuid, Preparation>,
    receipts: Vec<(WriteKey, Replay, DateTime<Utc>)>,
    applied: BTreeSet<(Uuid, Uuid, Uuid, i64)>,
    events: Vec<Event>,
    rejections: Vec<Rejection>,
}

#[derive(Clone, Default)]
struct Store {
    data: Arc<Mutex<Database>>,
    confirmations: Option<Arc<tokio::sync::Barrier>>,
    pause_after_miss: Option<Arc<ReplayMiss>>,
    database_now: Option<DateTime<Utc>>,
}

struct ReplayMiss {
    operation: Operation,
    paused: AtomicBool,
    observed: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

impl ReplayMiss {
    fn new(operation: Operation) -> Self {
        Self {
            operation,
            paused: AtomicBool::new(false),
            observed: tokio::sync::Notify::new(),
            resume: tokio::sync::Notify::new(),
        }
    }

    async fn pause(&self, operation: Operation) {
        if self.operation == operation && !self.paused.swap(true, Ordering::Relaxed) {
            self.observed.notify_one();
            self.resume.notified().await;
        }
    }
}

impl Store {
    fn state(&self) -> Result<MutexGuard<'_, Database>, Error> {
        self.data.lock().map_err(|_| Error::Unavailable)
    }

    async fn synchronize(&self, effect: &Effect) {
        if matches!(effect, Effect::Confirm(_)) {
            if let Some(barrier) = &self.confirmations {
                barrier.wait().await;
            }
        }
    }
}

fn same_key(left: &WriteKey, right: &WriteKey) -> bool {
    left.tenant_id == right.tenant_id
        && left.principal_id == right.principal_id
        && left.operation == right.operation
        && left.key == right.key
}

fn replayed(previous: &Replay) -> Replay {
    Replay {
        fingerprint: previous.fingerprint,
        access: previous.access,
        response: previous.response.clone(),
        replayed: true,
    }
}

#[async_trait]
impl ContractStore for Store {
    async fn get(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<Contract>, Error> {
        Ok(self.state()?.contracts.get(&(tenant_id, id)).cloned())
    }

    async fn list(
        &self,
        tenant_id: Uuid,
        scope: &ReadScope,
        filter: &ListFilter,
        page: &Page,
    ) -> Result<ListPage, Error> {
        let mut items: Vec<_> = self
            .state()?
            .contracts
            .values()
            .filter(|contract| contract.tenant_id().get() == tenant_id)
            .map(|contract| ListItem {
                target: Target::from(contract),
                created_at: contract.created_at(),
                title: contract.current().fields().title().to_owned(),
                status: contract.status(),
                aggregate_version: contract.aggregate_version(),
                version_no: contract.current().number(),
            })
            .filter(|item| scope.includes(item))
            .filter(|item| filter.status.is_none_or(|status| item.status == status))
            .filter(|item| {
                filter
                    .organization_unit_id
                    .is_none_or(|id| item.target.organization_unit_id == id)
            })
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse((item.created_at, item.target.contract_id)));
        items.truncate(usize::from(page.limit()));
        Ok(ListPage {
            items,
            next_cursor: None,
        })
    }

    async fn versions(
        &self,
        target: Target,
        through_version: i64,
        page: &Page,
    ) -> Result<(Vec<ContractVersion>, Option<String>), Error> {
        let items = self
            .state()?
            .versions
            .range(
                (target.tenant_id, target.contract_id, 1)
                    ..=(target.tenant_id, target.contract_id, through_version),
            )
            .rev()
            .take(usize::from(page.limit()))
            .map(|(_, version)| version.clone())
            .collect();
        Ok((items, None))
    }

    async fn preparation(
        &self,
        tenant_id: Uuid,
        principal_id: Uuid,
        contract_id: Uuid,
        preparation_id: Uuid,
    ) -> Result<Option<Preparation>, Error> {
        Ok(self
            .state()?
            .preparations
            .get(&preparation_id)
            .filter(|item| {
                item.target.tenant_id == tenant_id
                    && item.original_request.principal_id == principal_id
                    && item.target.contract_id == contract_id
            })
            .cloned())
    }

    async fn replay(&self, key: &WriteKey, now: DateTime<Utc>) -> Result<Option<Replay>, Error> {
        let receipt = self
            .state()?
            .receipts
            .iter()
            .find(|(existing, _, expiry)| same_key(key, existing) && now < *expiry)
            .map(|(_, response, _)| replayed(response));
        if receipt.is_none() {
            if let Some(miss) = &self.pause_after_miss {
                miss.pause(key.operation).await;
            }
        }
        Ok(receipt)
    }

    async fn candidate_applied(
        &self,
        target: Target,
        candidate: CandidateRef,
    ) -> Result<bool, Error> {
        Ok(self.state()?.applied.contains(&(
            target.tenant_id,
            target.contract_id,
            candidate.candidate_id().get(),
            candidate.version(),
        )))
    }

    async fn commit(&self, commit: Commit) -> Result<Replay, Error> {
        self.synchronize(&commit.effect).await;
        let mut state = self.state()?;
        let now = commit.expires_at - Duration::hours(24);
        if let Some((_, previous, _)) = state
            .receipts
            .iter()
            .find(|(key, _, expiry)| same_key(&commit.key, key) && now < *expiry)
        {
            if previous.fingerprint != commit.key.fingerprint {
                return Err(Error::IdempotencyConflict);
            }
            return Ok(replayed(previous));
        }

        let applied = match commit.effect {
            Effect::Create(contract) => Some((contract, true)),
            Effect::Link {
                contract,
                expected_version,
            } => {
                compare(&state, Target::from(&contract), expected_version)?;
                Some((contract, false))
            }
            Effect::Update {
                contract,
                expected_version,
            } => {
                compare(&state, Target::from(&contract), expected_version)?;
                Some((contract, true))
            }
            Effect::Prepare(preparation) => {
                compare(&state, preparation.target, preparation.expected_version)?;
                state.preparations.insert(preparation.id, *preparation);
                None
            }
            Effect::Confirm(approval) => {
                let target = Target::from(&approval.contract);
                compare(&state, target, approval.expected_version)?;
                let preparation = state
                    .preparations
                    .get(&approval.preparation_id)
                    .ok_or(Error::NotFound)?;
                if preparation.consumed {
                    return Err(Error::ConfirmationConsumed);
                }
                if self.database_now.unwrap_or(now) >= approval.valid_until {
                    return Err(Error::ConfirmationExpired);
                }
                let applied = approval.applied_candidate.map(|candidate| {
                    (
                        target.tenant_id,
                        target.contract_id,
                        candidate.candidate_id().get(),
                        candidate.version(),
                    )
                });
                if let Some(applied) = applied {
                    if !state.applied.insert(applied) {
                        return Err(Error::AlreadyApplied);
                    }
                }
                let prepared = state
                    .preparations
                    .get_mut(&approval.preparation_id)
                    .ok_or(Error::NotFound)?;
                prepared.consumed = true;
                Some((approval.contract, applied.is_some()))
            }
        };
        if let Some((contract, new_version)) = applied {
            let target = Target::from(&contract);
            if new_version {
                state.versions.insert(
                    (
                        target.tenant_id,
                        target.contract_id,
                        contract.current().number(),
                    ),
                    contract.current().clone(),
                );
            }
            state
                .contracts
                .insert((target.tenant_id, target.contract_id), contract);
        }
        state.events.extend(commit.events);
        let result = Replay {
            fingerprint: commit.key.fingerprint,
            access: commit.access,
            response: commit.response,
            replayed: false,
        };
        let copy = Replay {
            response: result.response.clone(),
            ..result
        };
        state.receipts.push((commit.key, copy, commit.expires_at));
        Ok(result)
    }

    async fn record_rejection(&self, rejection: Rejection) -> Result<(), Error> {
        self.state()?.rejections.push(rejection);
        Ok(())
    }
}

fn compare(state: &Database, target: Target, expected: i64) -> Result<(), Error> {
    state
        .contracts
        .get(&(target.tenant_id, target.contract_id))
        .ok_or(Error::NotFound)?
        .check_draft(expected)?;
    Ok(())
}

struct ScopeState {
    source: DocumentRevisionRef,
    candidate: Option<CandidatePatch>,
    allowed: bool,
    document_visible: Result<bool, Error>,
    candidate_visible: Result<bool, Error>,
    unreadable_revision: Option<Uuid>,
    expiry: Option<DateTime<Utc>>,
}

#[derive(Clone)]
struct Owners(Arc<Mutex<ScopeState>>);

impl Owners {
    fn state(&self) -> Result<MutexGuard<'_, ScopeState>, Error> {
        self.0.lock().map_err(|_| Error::Unavailable)
    }
}

#[async_trait]
impl Authority for Owners {
    async fn authorize(
        &self,
        _: &RequestIdentity,
        _: Operation,
        access: ReplayAccess,
    ) -> Result<(), Error> {
        let state = self.state()?;
        if !state.allowed {
            return Err(Error::Forbidden);
        }
        if let ReplayAccess::Document { revision_id, .. } = access {
            if state.unreadable_revision == Some(revision_id) {
                return Err(Error::NotFound);
            }
        }
        Ok(())
    }

    async fn list_scope(&self, request: &RequestIdentity) -> Result<ReadScope, Error> {
        self.authorize(
            request,
            Operation::Read,
            ReplayAccess::Create {
                organization_unit_id: Uuid::nil(),
            },
        )
        .await?;
        Ok(ReadScope {
            tenant_wide: true,
            ..ReadScope::default()
        })
    }

    async fn active_document(
        &self,
        _: &RequestIdentity,
        _: Target,
        document: Uuid,
        revision: Uuid,
    ) -> Result<DocumentRevisionRef, Error> {
        let source = self.state()?.source;
        if document == source.document_id().get() && revision == source.revision_id().get() {
            Ok(source)
        } else {
            Err(Error::NotFound)
        }
    }

    async fn visible_document(
        &self,
        _: &RequestIdentity,
        _: Target,
        _: DocumentRevisionRef,
    ) -> Result<bool, Error> {
        self.state()?.document_visible
    }

    async fn visible_candidate(
        &self,
        _: &RequestIdentity,
        _: Target,
        _: &CandidateProvenance,
    ) -> Result<bool, Error> {
        self.state()?.candidate_visible
    }

    async fn verify_action(
        &self,
        _: &RequestIdentity,
        _: Operation,
        _: Target,
        _: DocumentRevisionRef,
        action: &Action,
    ) -> Result<VerifiedAction, Error> {
        let state = self.state()?;
        Ok(VerifiedAction {
            source: state.source,
            candidate: match action {
                Action::Apply { .. } => state
                    .candidate
                    .clone()
                    .map(|patch| VerifiedCandidate { run_no: 1, patch }),
                Action::Sign { .. } => None,
            },
            admitted_at: NOW,
            valid_until: state.expiry,
        })
    }
}

const NOW: DateTime<Utc> = DateTime::UNIX_EPOCH;

fn subject(tenant: u128, principal: u128) -> Result<RequestIdentity, Error> {
    RequestIdentity::new(
        Uuid::from_u128(tenant),
        Uuid::from_u128(principal),
        Uuid::from_u128(11),
        Uuid::from_u128(12),
        NOW + Duration::hours(1),
    )
}

fn fields(title: &str) -> Result<Fields, Error> {
    Ok(Fields::new(title, None, None, None)?)
}

fn owners() -> Result<(Owners, CandidateRef), Error> {
    let source = DocumentRevisionRef::new(
        Uuid::from_u128(5).try_into()?,
        Uuid::from_u128(6).try_into()?,
        1,
        [1; 32],
    )?;
    let candidate = CandidateRef::new(
        Uuid::from_u128(7).try_into()?,
        Uuid::from_u128(8).try_into()?,
        2,
    )?;
    let review = AcceptedReview::new(
        candidate,
        source,
        Uuid::from_u128(9).try_into()?,
        Uuid::from_u128(10).try_into()?,
    );
    let provenance = CandidateProvenance::new(
        review,
        vec![EvidenceRef::new(
            FieldName::Title,
            source.revision_id(),
            1,
            1,
        )?],
    )?;
    let patch = CandidatePatch::new(
        provenance,
        vec![CandidateValue::Title("Accepted".to_owned())],
    )?;
    Ok((
        Owners(Arc::new(Mutex::new(ScopeState {
            source,
            candidate: Some(patch),
            allowed: true,
            document_visible: Ok(true),
            candidate_visible: Ok(true),
            unreadable_revision: None,
            expiry: None,
        }))),
        candidate,
    ))
}

async fn create_and_link(
    app: &ContractService<Store, Owners>,
    request: &RequestIdentity,
) -> Result<Uuid, Error> {
    let Response::Contract { target, .. } = app
        .create(request, "create", Uuid::from_u128(3), fields("Draft")?, NOW)
        .await?
    else {
        return Err(Error::Unavailable);
    };
    let source = app.authority.state()?.source;
    app.link(
        request,
        "link",
        LinkInput {
            contract_id: target.contract_id,
            document_id: source.document_id().get(),
            revision_id: source.revision_id().get(),
            content_revision: source.content_revision(),
            expected_version: 1,
        },
        NOW,
    )
    .await?;
    Ok(target.contract_id)
}

async fn prepare_and_preview(
    app: &ContractService<Store, Owners>,
    request: &RequestIdentity,
    key: &str,
    input: ApprovalInput,
) -> Result<ConfirmInput, Error> {
    let kind = input.action.kind();
    let id = input.contract_id;
    let Response::Prepared { preparation_id, .. } = app.prepare(request, key, input, NOW).await?
    else {
        return Err(Error::Unavailable);
    };
    let preview = app.preview(request, id, preparation_id, kind, NOW).await?;
    Ok(ConfirmInput {
        contract_id: id,
        preparation_id,
        action: kind,
        expected_version: preview.expected_version,
        preview_digest: preview.preview_digest,
        confirmation_nonce: preview.confirmation_nonce,
    })
}

#[tokio::test]
async fn apply_replay_writes_one_version_and_one_event_of_each_type() -> Result<(), Error> {
    let subject = subject(1, 2)?;
    let (owners, candidate) = owners()?;
    let store = Store {
        confirmations: Some(Arc::new(tokio::sync::Barrier::new(2))),
        ..Store::default()
    };
    let app = ContractService::new(store.clone(), owners.clone());
    let id = create_and_link(&app, &subject).await?;
    let input = prepare_and_preview(
        &app,
        &subject,
        "prepare",
        ApprovalInput {
            contract_id: id,
            expected_version: 2,
            action: Action::apply(candidate, [FieldName::Title])?,
        },
    )
    .await?;

    let (left, right) = tokio::join!(
        app.confirm(&subject, "apply", input, NOW),
        app.confirm(&subject, "apply", input, NOW),
    );
    assert_eq!(left?, right?);
    assert_eq!(
        app.confirm(&subject, "duplicate", input, NOW).await,
        Err(Error::ConfirmationConsumed)
    );
    assert_eq!(
        app.prepare(
            &subject,
            "duplicate-preparation",
            ApprovalInput {
                contract_id: id,
                expected_version: 3,
                action: Action::apply(candidate, [FieldName::Title])?,
            },
            NOW
        )
        .await,
        Err(Error::AlreadyApplied)
    );
    let item = app.detail(&subject, id).await?;
    assert_eq!(item.current.fields.title(), "Accepted");
    let history = app.history(&subject, id, Page::new(20, None)?).await?;
    assert_eq!(history.items.len(), 2);
    assert_eq!(history.items[1].fields.title(), "Draft");

    let state = store.state()?;
    assert_eq!(state.applied.len(), 1);
    let applied_events: Vec<_> = state
        .events
        .iter()
        .filter(|event| event.version_no == 2)
        .map(|event| event.kind.event_type())
        .collect();
    assert_eq!(
        applied_events,
        ["contract.version_created.v1", "contract.fields_applied.v1"]
    );
    Ok(())
}

#[tokio::test]
async fn competing_preparations_cannot_both_write_the_same_version() -> Result<(), Error> {
    let actor = subject(1, 2)?;
    let (owners, candidate) = owners()?;
    let store = Store {
        confirmations: Some(Arc::new(tokio::sync::Barrier::new(2))),
        ..Store::default()
    };
    let app = ContractService::new(store.clone(), owners);
    let id = create_and_link(&app, &actor).await?;
    let input = ApprovalInput {
        contract_id: id,
        expected_version: 2,
        action: Action::apply(candidate, [FieldName::Title])?,
    };
    let first = prepare_and_preview(&app, &actor, "prepare-first", input.clone()).await?;
    let second = prepare_and_preview(&app, &actor, "prepare-second", input).await?;
    let results = tokio::join!(
        app.confirm(&actor, "apply-first", first, NOW),
        app.confirm(&actor, "apply-second", second, NOW),
    );
    assert!(matches!(
        results,
        (
            Ok(Response::Applied { .. }),
            Err(Error::Domain(ContractError::VersionConflict))
        ) | (
            Err(Error::Domain(ContractError::VersionConflict)),
            Ok(Response::Applied { .. })
        )
    ));
    assert_eq!(store.state()?.versions.len(), 2);
    Ok(())
}

#[tokio::test]
async fn invalid_actor_proof_source_expiry_and_permissions_block_apply() -> Result<(), Error> {
    let actor = subject(1, 2)?;
    let other = subject(1, 4)?;
    let outsider = subject(99, 4)?;
    let (owners, candidate) = owners()?;
    let app = ContractService::new(Store::default(), owners.clone());
    let id = create_and_link(&app, &actor).await?;
    let input = prepare_and_preview(
        &app,
        &actor,
        "prepare",
        ApprovalInput {
            contract_id: id,
            expected_version: 2,
            action: Action::apply(candidate, [FieldName::Title])?,
        },
    )
    .await?;
    assert!(matches!(
        app.preview(&other, id, input.preparation_id, ActionKind::Apply, NOW)
            .await,
        Err(Error::NotFound),
    ));
    assert_eq!(
        app.confirm(&outsider, "apply", input, NOW).await,
        Err(Error::NotFound)
    );
    let wrong = ConfirmInput {
        preview_digest: [0; 32],
        ..input
    };
    assert_eq!(
        app.confirm(&actor, "apply", wrong, NOW).await,
        Err(Error::ConfirmationMismatch)
    );
    assert_eq!(
        app.confirm(&actor, "apply", input, NOW + Duration::minutes(5))
            .await,
        Err(Error::ConfirmationExpired),
    );
    owners.state()?.allowed = false;
    assert_eq!(
        app.confirm(&actor, "apply", input, NOW).await,
        Err(Error::Forbidden)
    );
    owners.state()?.allowed = true;
    owners.state()?.expiry = Some(NOW);
    assert_eq!(
        app.confirm(&actor, "apply", input, NOW).await,
        Err(Error::Forbidden)
    );
    owners.state()?.expiry = None;
    let source = owners.state()?.source;
    owners.state()?.source = DocumentRevisionRef::new(
        source.document_id(),
        Uuid::from_u128(23).try_into()?,
        2,
        [2; 32],
    )?;
    assert_eq!(
        app.confirm(&actor, "apply", input, NOW).await,
        Err(Error::Domain(ContractError::ContentRevisionMismatch)),
    );
    owners.state()?.source = source;
    owners.state()?.candidate = None;
    assert_eq!(
        app.confirm(&actor, "apply", input, NOW).await,
        Err(Error::CandidateStale)
    );
    assert_eq!(app.detail(&actor, id).await?.current.version_no, 1);
    assert!(app
        .list(&outsider, ListFilter::default(), Page::new(5, None)?)
        .await?
        .items
        .is_empty());
    Ok(())
}

#[tokio::test]
async fn sign_uses_sealed_document_with_no_candidate_and_rejects_signed_writes() -> Result<(), Error>
{
    let actor = subject(1, 2)?;
    let (owners, _) = owners()?;
    owners.state()?.candidate = None;
    let store = Store::default();
    let app = ContractService::new(store.clone(), owners.clone());
    let id = create_and_link(&app, &actor).await?;
    app.update_draft(
        &actor,
        "update",
        UpdateInput {
            contract_id: id,
            expected_version: 2,
            fields: fields("Reviewed")?,
        },
        NOW,
    )
    .await?;
    let input = prepare_and_preview(
        &app,
        &actor,
        "prepare",
        ApprovalInput {
            contract_id: id,
            expected_version: 3,
            action: Action::Sign { version_no: 2 },
        },
    )
    .await?;
    assert!(matches!(
        app.confirm(&actor, "sign", input, NOW).await?,
        Response::Signed { .. }
    ));
    assert_eq!(
        app.update_draft(
            &actor,
            "attempt",
            UpdateInput {
                contract_id: id,
                expected_version: 4,
                fields: fields("Replacement")?,
            },
            NOW
        )
        .await,
        Err(Error::Domain(ContractError::SignedVersionImmutable))
    );
    owners.state()?.document_visible = Ok(false);
    let detail = app.detail(&actor, id).await?;
    assert_eq!(detail.current.status, ContractStatus::Signed);
    assert_eq!(detail.current.fields.title(), "Reviewed");
    assert_eq!(detail.current.source, None);
    assert_eq!(detail.linked_source, None);
    assert_eq!(store.state()?.rejections.len(), 1);
    Ok(())
}

#[tokio::test]
async fn confirm_replays_if_winner_commits_after_receipt_miss() -> Result<(), Error> {
    let actor = subject(1, 2)?;
    let (owners, candidate) = owners()?;
    let miss = Arc::new(ReplayMiss::new(Operation::Confirm(ActionKind::Apply)));
    let store = Store {
        pause_after_miss: Some(Arc::clone(&miss)),
        ..Store::default()
    };
    let app = ContractService::new(store.clone(), owners);
    let id = create_and_link(&app, &actor).await?;
    let input = prepare_and_preview(
        &app,
        &actor,
        "prepare",
        ApprovalInput {
            contract_id: id,
            expected_version: 2,
            action: Action::apply(candidate, [FieldName::Title])?,
        },
    )
    .await?;
    let (delayed, winner) = tokio::join!(app.confirm(&actor, "overlapping", input, NOW), async {
        miss.observed.notified().await;
        let result = app.confirm(&actor, "overlapping", input, NOW).await;
        miss.resume.notify_one();
        result
    });
    assert_eq!(delayed?, winner?);
    let state = store.state()?;
    assert_eq!(state.applied.len(), 1);
    assert_eq!(state.versions.len(), 2);
    assert!(state.rejections.is_empty());
    Ok(())
}

#[tokio::test]
async fn update_replays_if_winner_commits_before_loser_reads_aggregate() -> Result<(), Error> {
    let actor = subject(1, 2)?;
    let (owners, _) = owners()?;
    let miss = Arc::new(ReplayMiss::new(Operation::Update));
    let store = Store {
        pause_after_miss: Some(Arc::clone(&miss)),
        ..Store::default()
    };
    let app = ContractService::new(store.clone(), owners);
    let id = create_and_link(&app, &actor).await?;
    let input = UpdateInput {
        contract_id: id,
        expected_version: 2,
        fields: fields("Updated")?,
    };
    let (delayed, winner) = tokio::join!(
        app.update_draft(&actor, "overlapping", input.clone(), NOW),
        async {
            miss.observed.notified().await;
            let result = app.update_draft(&actor, "overlapping", input, NOW).await;
            miss.resume.notify_one();
            result
        }
    );
    assert_eq!(delayed?, winner?);
    let state = store.state()?;
    assert_eq!(state.versions.len(), 2);
    assert!(state.rejections.is_empty());
    Ok(())
}

#[tokio::test]
async fn replay_reauthorizes_original_revision_and_formal_reads_redact_unresolved_sources(
) -> Result<(), Error> {
    let actor = subject(1, 2)?;
    let (owners, candidate) = owners()?;
    let store = Store::default();
    let app = ContractService::new(store.clone(), owners.clone());
    let id = create_and_link(&app, &actor).await?;
    let source = owners.state()?.source;
    let input = prepare_and_preview(
        &app,
        &actor,
        "prepare",
        ApprovalInput {
            contract_id: id,
            expected_version: 2,
            action: Action::apply(candidate, [FieldName::Title])?,
        },
    )
    .await?;
    let result = app.confirm(&actor, "apply", input, NOW).await?;
    assert_eq!(app.confirm(&actor, "apply", input, NOW).await?, result);

    owners.state()?.unreadable_revision = Some(source.revision_id().get());
    assert_eq!(
        app.confirm(&actor, "apply", input, NOW).await,
        Err(Error::NotFound)
    );
    for error in [Error::Forbidden, Error::NotFound, Error::Unavailable] {
        owners.state()?.document_visible = Err(error);
        let detail = app.detail(&actor, id).await?;
        assert_eq!(detail.current.fields.title(), "Accepted");
        assert_eq!(detail.linked_source, None);
        assert_eq!(detail.current.source, None);
        assert_eq!(detail.current.candidate, None);
        let history = app.history(&actor, id, Page::new(20, None)?).await?;
        assert_eq!(history.items[0], detail.current);
    }

    owners.state()?.document_visible = Ok(true);
    owners.state()?.candidate_visible = Err(Error::Unavailable);
    let detail = app.detail(&actor, id).await?;
    assert_eq!(detail.current.source, Some(source));
    assert_eq!(detail.linked_source, Some(source));
    assert_eq!(detail.current.candidate, None);
    Ok(())
}

#[tokio::test]
async fn confirm_caps_commit_at_credential_expiry_and_audits_safe_references() -> Result<(), Error>
{
    let actor = subject(1, 2)?;
    let (owners, candidate) = owners()?;
    let store = Store {
        database_now: Some(NOW + Duration::seconds(10)),
        ..Store::default()
    };
    let app = ContractService::new(store.clone(), owners.clone());
    let id = create_and_link(&app, &actor).await?;
    let source = owners.state()?.source;
    let input = prepare_and_preview(
        &app,
        &actor,
        "prepare",
        ApprovalInput {
            contract_id: id,
            expected_version: 2,
            action: Action::apply(candidate, [FieldName::Title])?,
        },
    )
    .await?;
    let execution = RequestIdentity::new(
        actor.tenant_id,
        actor.principal_id,
        Uuid::from_u128(25),
        Uuid::from_u128(26),
        NOW + Duration::seconds(10),
    )?;
    assert_eq!(
        app.confirm(&execution, "apply", input, NOW).await,
        Err(Error::ConfirmationExpired)
    );
    owners.state()?.allowed = false;
    assert_eq!(
        app.confirm(&execution, "apply", input, NOW).await,
        Err(Error::Forbidden)
    );

    let state = store.state()?;
    assert!(state.applied.is_empty());
    assert_eq!(state.versions.len(), 1);
    assert_eq!(state.events.len(), 3); // Only Create and Link events.
    assert_eq!(state.rejections.len(), 2);
    let context = RejectionContext {
        preparation: Some(PreparationAuditRef {
            id: input.preparation_id,
            request_id: actor.request_id,
            trace_id: actor.trace_id,
        }),
        expected_version: 2,
        version_no: 1,
        document_id: Some(source.document_id().get()),
        revision_id: Some(source.revision_id().get()),
        content_revision: Some(source.content_revision()),
        candidate: Some(candidate),
        review_id: Some(Uuid::from_u128(9)),
    };
    for rejection in &state.rejections {
        assert_eq!(rejection.context, context);
        assert_eq!(rejection.request.request_id, execution.request_id);
        assert_eq!(rejection.request.trace_id, execution.trace_id);
    }
    assert_eq!(state.rejections[0].code, "CONFIRMATION_EXPIRED");
    assert_eq!(state.rejections[1].code, "CONTRACT_FORBIDDEN");
    Ok(())
}

#[tokio::test]
async fn create_idempotency_checks_scope_and_fingerprint() -> Result<(), Error> {
    let actor = subject(1, 2)?;
    let (owners, _) = owners()?;
    let store = Store::default();
    let app = ContractService::new(store.clone(), owners.clone());
    let org = Uuid::from_u128(3);
    let first = app
        .create(&actor, "same", org, fields(" First ")?, NOW)
        .await?;
    assert_eq!(
        app.create(&actor, "same", org, fields("First")?, NOW)
            .await?,
        first
    );
    assert_eq!(
        app.create(&actor, "same", org, fields("Other")?, NOW).await,
        Err(Error::IdempotencyConflict)
    );
    owners.state()?.allowed = false;
    assert_eq!(
        app.create(&actor, "same", org, fields("First")?, NOW).await,
        Err(Error::Forbidden)
    );
    assert_eq!(store.state()?.versions.len(), 1);
    Ok(())
}

// Rehearsal evidence only: measure completeness of observed event intents, not
// application of out-of-order facts. No broker, Inbox or receiver is simulated.
#[tokio::test]
async fn migration_event_identity_survives_reordered_delivery_and_command_replay(
) -> Result<(), Error> {
    let actor = subject(1, 2)?;
    let (owners, candidate) = owners()?;
    let store = Store::default();
    let app = ContractService::new(store.clone(), owners);
    let id = create_and_link(&app, &actor).await?;

    let mut replays = Vec::new();
    for (version, key, action) in [
        (2, "apply", Action::apply(candidate, [FieldName::Title])?),
        (3, "sign", Action::Sign { version_no: 2 }),
    ] {
        let approval = ApprovalInput {
            contract_id: id,
            expected_version: version,
            action,
        };
        let input =
            prepare_and_preview(&app, &actor, &format!("prepare-{key}"), approval.clone()).await?;
        let second = prepare_and_preview(&app, &actor, &format!("other-{key}"), approval).await?;
        assert_ne!(input.preparation_id, second.preparation_id);
        let confirmed = app.confirm(&actor, key, input, NOW).await?;
        let frozen = store.state()?.events.clone();
        assert_eq!(
            app.confirm(&actor, key, second, NOW).await,
            Err(Error::IdempotencyConflict)
        );
        assert_eq!(app.confirm(&actor, key, input, NOW).await?, confirmed);
        assert_eq!(store.state()?.events, frozen);
        replays.push((key, input, confirmed));
    }

    let events = store.state()?.events.clone();
    for (key, input, original) in replays.into_iter().rev() {
        assert_eq!(app.confirm(&actor, key, input, NOW).await?, original);
    }
    assert_eq!(store.state()?.events, events);
    assert_eq!(store.state()?.versions.len(), 2);
    assert_eq!(
        app.detail(&actor, id).await?.current.status,
        ContractStatus::Signed
    );
    assert!(events
        .iter()
        .all(|e| e.target.contract_id == id && e.target.tenant_id == actor.tenant_id));
    check_inventory(&events)?;
    Ok(())
}

fn check_inventory(events: &[Event]) -> Result<(), Error> {
    let mut expected = [
        (1, 1, "contract.created.v1"),
        (1, 1, "contract.version_created.v1"),
        (2, 1, "contract.document_revision_linked.v1"),
        (3, 2, "contract.version_created.v1"),
        (3, 2, "contract.fields_applied.v1"),
        (4, 2, "contract.version_signed.v1"),
    ];
    let mut actual: Vec<_> = events
        .iter()
        .map(|e| {
            assert!(!e.id.is_nil());
            (e.aggregate_version, e.version_no, e.kind.event_type())
        })
        .collect();
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
    let by_id = events.iter().map(|e| (e.id, e)).collect::<BTreeMap<_, _>>();
    assert_eq!(by_id.len(), expected.len());

    // A monotonic "last version" filter loses sibling events even when
    // delivered in order. A missing sibling remains invisible in both
    // version sets even after the final signature has arrived.
    let all = events.iter().collect::<Vec<_>>();
    let ordered_pairs = |rows: &[&Event]| {
        let mut pairs = rows
            .iter()
            .map(|e| (e.aggregate_version, e.version_no))
            .collect::<Vec<_>>();
        pairs.sort_unstable();
        pairs
    };
    // An extra delivery of the sibling preserves row count AND the
    // multiset of version pairs while losing the application evidence.
    let sibling = *all
        .iter()
        .find(|e| e.aggregate_version == 3 && matches!(e.kind, EventKind::VersionCreated { .. }))
        .ok_or(Error::Unavailable)?;
    let mut incomplete = all.clone();
    let missing = incomplete
        .iter_mut()
        .find(|e| matches!(e.kind, EventKind::FieldsApplied { .. }))
        .ok_or(Error::Unavailable)?;
    let missing_id = missing.id;
    *missing = sibling;

    assert_eq!(ordered_pairs(&all), ordered_pairs(&incomplete));
    assert_eq!(incomplete.len(), all.len());
    let seen = incomplete.iter().map(|e| e.id).collect::<BTreeSet<_>>();
    let ids = by_id.keys().copied().collect::<BTreeSet<_>>();
    assert_eq!(
        ids.difference(&seen).copied().collect::<Vec<_>>(),
        [missing_id]
    );

    let mut arrivals = all;
    let mut visited = 0;
    check_arrivals(&mut arrivals, 0, &by_id, &mut visited);
    assert_eq!(visited, 720);
    Ok(())
}

fn check_arrivals<'a>(
    arrivals: &mut [&'a Event],
    start: usize,
    expected: &BTreeMap<Uuid, &'a Event>,
    visited: &mut usize,
) {
    if start == arrivals.len() {
        let mut observed = BTreeMap::new();
        for &event in arrivals.iter().chain(arrivals.iter().rev()) {
            if let Some(previous) = observed.insert(event.id, event) {
                assert_eq!(previous, event);
            }
        }
        assert_eq!(&observed, expected);
        *visited += 1;
        return;
    }
    for position in start..arrivals.len() {
        arrivals.swap(start, position);
        check_arrivals(arrivals, start + 1, expected, visited);
        arrivals.swap(start, position);
    }
}
