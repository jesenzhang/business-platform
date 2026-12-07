use async_trait::async_trait;
use audit::{AuditChainScope, AuditQuery};
use chrono::{Duration, Utc};
use contract::{
    application::{
        Action, ActionKind, Approval, ApprovalInput, Authority, Commit, ConfirmInput,
        ContractService, ContractStore, Effect, Error, Event, EventKind, LinkInput, ListFilter,
        Operation, Page, ReadScope, ReplayAccess, RequestIdentity, Response, Target,
        VerifiedAction, VerifiedCandidate, VersionOrigin, WriteKey,
    },
    domain::{
        AcceptedReview, CandidatePatch, CandidateProvenance, CandidateRef, CandidateValue,
        Contract, ContractError, DocumentRevisionRef, EvidenceRef, FieldName, Fields,
    },
};
use contract_persistence::SqlContractStore;
use uuid::Uuid;

struct Owners {
    source: DocumentRevisionRef,
    candidate: CandidatePatch,
}

impl Owners {
    fn new() -> Result<Self, Error> {
        let source = DocumentRevisionRef::new(
            Uuid::now_v7().try_into()?,
            Uuid::now_v7().try_into()?,
            1,
            [3; 32],
        )?;
        let candidate =
            CandidateRef::new(Uuid::now_v7().try_into()?, Uuid::now_v7().try_into()?, 1)?;
        let review = AcceptedReview::new(
            candidate,
            source,
            Uuid::now_v7().try_into()?,
            Uuid::now_v7().try_into()?,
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
        let candidate = CandidatePatch::new(
            provenance,
            vec![CandidateValue::Title("Accepted title".into())],
        )?;
        Ok(Self { source, candidate })
    }
}

#[async_trait]
impl Authority for Owners {
    async fn authorize(
        &self,
        request: &RequestIdentity,
        _: Operation,
        access: ReplayAccess,
    ) -> Result<(), Error> {
        if access
            .tenant_id()
            .is_some_and(|tenant| tenant != request.tenant_id)
        {
            return Err(Error::NotFound);
        }
        if let ReplayAccess::Document {
            document_id,
            revision_id,
            ..
        } = access
        {
            if document_id != self.source.document_id().get()
                || revision_id != self.source.revision_id().get()
            {
                return Err(Error::NotFound);
            }
        }
        Ok(())
    }

    async fn list_scope(&self, _: &RequestIdentity) -> Result<ReadScope, Error> {
        Ok(ReadScope {
            tenant_wide: true,
            ..ReadScope::default()
        })
    }

    async fn active_document(
        &self,
        _: &RequestIdentity,
        _: Target,
        doc: Uuid,
        rev: Uuid,
    ) -> Result<DocumentRevisionRef, Error> {
        if (doc, rev)
            != (
                self.source.document_id().get(),
                self.source.revision_id().get(),
            )
        {
            return Err(Error::NotFound);
        }
        Ok(self.source)
    }

    async fn visible_document(
        &self,
        _: &RequestIdentity,
        _: Target,
        document: DocumentRevisionRef,
    ) -> Result<bool, Error> {
        Ok(document == self.source)
    }

    async fn visible_candidate(
        &self,
        _: &RequestIdentity,
        _: Target,
        _: &CandidateProvenance,
    ) -> Result<bool, Error> {
        Ok(true)
    }

    async fn verify_action(
        &self,
        _: &RequestIdentity,
        _: Operation,
        _: Target,
        _: DocumentRevisionRef,
        action: &Action,
    ) -> Result<VerifiedAction, Error> {
        let candidate = matches!(action, Action::Apply { .. }).then(|| VerifiedCandidate {
            run_no: 1,
            patch: self.candidate.clone(),
        });
        Ok(VerifiedAction {
            source: self.source,
            candidate,
            admitted_at: Utc::now(),
            valid_until: None,
        })
    }
}

fn actor() -> Result<RequestIdentity, Error> {
    RequestIdentity::new(
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Utc::now() + Duration::minutes(10),
    )
}

fn fields(title: &str) -> Result<Fields, Error> {
    Ok(Fields::new(title, None, None, None)?)
}

async fn prepared(
    app: &ContractService<SqlContractStore, Owners>,
    actor: &RequestIdentity,
    input: ApprovalInput,
    key: &str,
) -> Result<ConfirmInput, Error> {
    let action = input.action.kind();
    let contract_id = input.contract_id;
    let Response::Prepared { preparation_id, .. } =
        app.prepare(actor, key, input, Utc::now()).await?
    else {
        return Err(Error::Unavailable);
    };
    let preview = app
        .preview(actor, contract_id, preparation_id, action, Utc::now())
        .await?;
    Ok(ConfirmInput {
        contract_id,
        preparation_id,
        action,
        expected_version: preview.expected_version,
        preview_digest: preview.preview_digest,
        confirmation_nonce: preview.confirmation_nonce,
    })
}

struct Fixture {
    actor: RequestIdentity,
    other_tenant: Uuid,
    target: Target,
    version_events: usize,
}

async fn check_create(
    app: &ContractService<SqlContractStore, Owners>,
    request: &RequestIdentity,
    stranger: &RequestIdentity,
) -> Result<Target, Error> {
    let org = Uuid::now_v7();
    let left_fields = fields("Draft contract")?;
    let (left, right) = tokio::join!(
        app.create(request, "create", org, left_fields.clone(), Utc::now()),
        app.create(request, "create", org, left_fields, Utc::now()),
    );
    let left = left?;
    assert_eq!(left, right?);
    let Response::Contract { target, .. } = left else {
        return Err(Error::Unavailable);
    };
    assert_eq!(
        app.create(request, "create", org, fields("Different")?, Utc::now())
            .await,
        Err(Error::IdempotencyConflict),
    );
    let Response::Contract {
        target: foreign, ..
    } = app
        .create(
            stranger,
            "foreign",
            org,
            fields("Forbidden title")?,
            Utc::now(),
        )
        .await?
    else {
        return Err(Error::Unavailable);
    };
    assert_eq!(
        app.detail(request, foreign.contract_id).await,
        Err(Error::NotFound)
    );
    assert_eq!(
        app.detail(stranger, target.contract_id).await,
        Err(Error::NotFound)
    );
    Ok(target)
}

async fn full_store_contract(
    store: SqlContractStore,
    postgres: Option<&sqlx::PgPool>,
) -> Result<Fixture, Error> {
    let request = actor()?;
    let stranger = actor()?;
    let owners = Owners::new()?;
    let source = owners.source;
    let patch = owners.candidate.clone();
    let candidate = owners.candidate.provenance().review().candidate();
    let app = ContractService::new(store.clone(), owners);
    let target = check_create(&app, &request, &stranger).await?;
    let id = target.contract_id;
    app.link(
        &request,
        "link",
        LinkInput {
            contract_id: id,
            document_id: source.document_id().get(),
            revision_id: source.revision_id().get(),
            content_revision: source.content_revision(),
            expected_version: 1,
        },
        Utc::now(),
    )
    .await?;
    let prepare = ApprovalInput {
        contract_id: id,
        expected_version: 2,
        action: Action::apply(candidate, [FieldName::Title])?,
    };
    let confirm = prepared(&app, &request, prepare.clone(), "prepare-1").await?;
    require_database_deadline(&store, request, target, confirm, patch, postgres).await?;
    let competing = prepared(&app, &request, prepare, "prepare-2").await?;

    let (first, second) = tokio::join!(
        app.confirm(&request, "confirm-1", confirm, Utc::now()),
        app.confirm(&request, "confirm-2", competing, Utc::now()),
    );
    let (result, loser) = match (&first, &second) {
        (Ok(_), Err(_)) => (first?, second),
        (Err(_), Ok(_)) => (second?, first),
        _ => return Err(Error::Unavailable),
    };
    assert!(matches!(
        loser,
        Err(Error::Domain(ContractError::VersionConflict) | Error::AlreadyApplied)
    ));
    assert!(matches!(result, Response::Applied { version_no: 2, .. }));
    let history = app.history(&request, id, Page::new(1, None)?).await?;
    assert_eq!(history.items[0].fields.title(), "Accepted title");
    let page = app
        .history(&request, id, Page::new(1, history.next_cursor)?)
        .await?;
    assert_eq!(page.items[0].fields.title(), "Draft contract");

    let sign = prepared(
        &app,
        &request,
        ApprovalInput {
            contract_id: id,
            expected_version: 3,
            action: Action::Sign { version_no: 2 },
        },
        "prepare-sign",
    )
    .await?;
    assert!(matches!(
        app.confirm(&request, "sign", sign, Utc::now()).await?,
        Response::Signed { .. }
    ));
    assert_eq!(
        app.confirm(&request, "sign", sign, Utc::now()).await?,
        app.confirm(&request, "sign", sign, Utc::now()).await?
    );
    assert!(store.candidate_applied(target, candidate).await?);

    Ok(Fixture {
        actor: request,
        other_tenant: stranger.tenant_id,
        target,
        version_events: 2,
    })
}

async fn require_database_deadline(
    store: &SqlContractStore,
    request: RequestIdentity,
    target: Target,
    input: ConfirmInput,
    patch: CandidatePatch,
    postgres: Option<&sqlx::PgPool>,
) -> Result<(), Error> {
    let mut contract = store
        .get(target.tenant_id, target.contract_id)
        .await?
        .ok_or(Error::Unavailable)?;
    let source = patch.provenance().review().source();
    let candidate = patch.provenance().review().candidate();
    contract.apply_candidate(
        input.expected_version,
        patch,
        request.principal_id.try_into()?,
        Utc::now(),
    )?;
    let key = WriteKey {
        tenant_id: request.tenant_id,
        principal_id: request.principal_id,
        operation: Operation::Confirm(ActionKind::Apply),
        key: "expired-at-database".to_owned(),
        fingerprint: [2; 32],
    };
    let event = Event {
        id: Uuid::now_v7(),
        target,
        aggregate_version: contract.aggregate_version(),
        version_no: contract.current().number(),
        kind: EventKind::VersionCreated {
            source_kind: VersionOrigin::Candidate,
        },
    };
    let event_id = event.id;
    let command = Commit {
        request,
        key: key.clone(),
        access: ReplayAccess::Document {
            target,
            document_id: source.document_id().get(),
            revision_id: source.revision_id().get(),
        },
        response: Response::Applied {
            target,
            aggregate_version: contract.aggregate_version(),
            version_no: contract.current().number(),
            applied_fields: [FieldName::Title].into(),
        },
        effect: Effect::Confirm(Box::new(Approval {
            preparation_id: input.preparation_id,
            original_request: request,
            contract,
            expected_version: input.expected_version,
            valid_until: Utc::now() - Duration::milliseconds(1),
            applied_candidate: Some(candidate),
        })),
        events: vec![event],
        expires_at: Utc::now() + Duration::hours(24),
    };
    let result = if let Some(pool) = postgres {
        confirm_after_aggregate_lock_wait(pool, store, target, command).await
    } else {
        store.commit(command).await
    };
    assert!(matches!(result, Err(Error::ConfirmationExpired)));
    let saved = store
        .preparation(
            request.tenant_id,
            request.principal_id,
            target.contract_id,
            input.preparation_id,
        )
        .await?
        .ok_or(Error::Unavailable)?;
    assert!(!saved.consumed);
    assert!(store.replay(&key, Utc::now()).await?.is_none());
    assert!(!store.candidate_applied(target, candidate).await?);
    let unchanged = store
        .get(target.tenant_id, target.contract_id)
        .await?
        .ok_or(Error::Unavailable)?;
    assert_eq!(unchanged.aggregate_version(), input.expected_version);
    if let Some(pool) = postgres {
        let produced = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM outbox_events WHERE event_id=$1)",
        )
        .bind(event_id)
        .fetch_one(pool)
        .await
        .map_err(|_| Error::Unavailable)?;
        assert!(!produced);
    }
    Ok(())
}

async fn confirm_after_aggregate_lock_wait(
    pool: &sqlx::PgPool,
    store: &SqlContractStore,
    target: Target,
    mut command: Commit,
) -> Result<contract::application::Replay, Error> {
    let mut blocker = pool.begin().await.map_err(|_| Error::Unavailable)?;
    sqlx::query("SELECT aggregate_version FROM contract_aggregates WHERE tenant_id=$1 AND contract_id=$2 FOR UPDATE")
        .bind(target.tenant_id.to_string()).bind(target.contract_id.to_string())
        .fetch_one(&mut *blocker).await.map_err(|_| Error::Unavailable)?;
    let Effect::Confirm(approval) = &mut command.effect else {
        return Err(Error::Unavailable);
    };
    approval.valid_until = load_expiring_policy_grant(pool, command.request, target).await?;
    let past_expiry = (approval.valid_until - Utc::now())
        .to_std()
        .map_err(|_| Error::ConfirmationExpired)?
        + std::time::Duration::from_millis(100);
    let mut confirmation = std::pin::pin!(store.commit(command));
    assert!(tokio::time::timeout(past_expiry, &mut confirmation)
        .await
        .is_err());
    blocker.commit().await.map_err(|_| Error::Unavailable)?;
    confirmation.await
}

async fn load_expiring_policy_grant(
    pool: &sqlx::PgPool,
    request: RequestIdentity,
    target: Target,
) -> Result<chrono::DateTime<Utc>, Error> {
    use policy::{
        domain::ResourceScope,
        ports::{
            BindRoleCommit, CreateRoleCommit, MutationActorKind, MutationContext,
            SetRolePermissionsCommit,
        },
    };
    use std::sync::Arc;
    let policy = Arc::new(policy_postgres::PostgresPolicyStore::new(pool.clone()));
    let command = policy.command_port();
    let audit = || MutationContext {
        actor_id: request.principal_id.to_string(),
        actor_kind: MutationActorKind::User,
        operation_id: Uuid::now_v7(),
        trace_id: None,
        reason: None,
    };
    let role = command
        .create_role(CreateRoleCommit {
            tenant_id: target.tenant_id,
            role_id: None,
            stable_key: "test-live-deadline".to_owned(),
            display_name: "Expiring test role".to_owned(),
            audit: audit(),
            idempotency_key: None,
            now: Utc::now(),
        })
        .await
        .map_err(|_| Error::Unavailable)?
        .role;
    command
        .set_role_permissions(SetRolePermissionsCommit {
            tenant_id: target.tenant_id,
            role_id: role.role_id(),
            permission_keys: vec!["contract.update".to_owned()],
            expected_version: role.version().value(),
            audit: audit(),
            idempotency_key: None,
            now: Utc::now(),
        })
        .await
        .map_err(|_| Error::Unavailable)?;
    let now = Utc::now();
    let persisted = command
        .bind_role(BindRoleCommit {
            tenant_id: target.tenant_id,
            binding_id: None,
            user_id: request.principal_id,
            role_id: role.role_id(),
            scope: ResourceScope::Resource {
                kind: "contract".to_owned(),
                resource_id: target.contract_id,
            },
            effective_at: now,
            expires_at: Some(now + Duration::seconds(3)),
            audit: audit(),
            idempotency_key: None,
            now,
        })
        .await
        .map_err(|_| Error::Unavailable)?
        .binding;
    let grant = policy
        .query_port()
        .get_binding(target.tenant_id, persisted.binding_id())
        .await
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::Unavailable)?;
    assert!(grant.is_active());
    grant.expires_at().ok_or(Error::Unavailable)
}

async fn check_committed_state(store: &SqlContractStore, fixture: &Fixture) -> Result<(), Error> {
    let contract = store
        .get(fixture.actor.tenant_id, fixture.target.contract_id)
        .await?
        .ok_or(Error::Unavailable)?;
    assert_eq!(contract.aggregate_version(), 4);
    assert_eq!(contract.current().number(), 2);
    assert_eq!(contract.current().fields().title(), "Accepted title");
    assert!(contract.signature().is_some());

    let scope = ReadScope {
        tenant_wide: false,
        contracts: [fixture.target.contract_id].into(),
        ..ReadScope::default()
    };
    let page = store
        .list(
            fixture.actor.tenant_id,
            &scope,
            &ListFilter::default(),
            &Page::new(1, None)?,
        )
        .await?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].target, fixture.target);
    assert!(store
        .get(fixture.other_tenant, fixture.target.contract_id)
        .await?
        .is_none());
    assert!(store
        .list(
            fixture.other_tenant,
            &scope,
            &ListFilter::default(),
            &Page::new(1, None)?
        )
        .await?
        .items
        .is_empty());
    Ok(())
}

async fn check_rollback(
    store: &SqlContractStore,
    event_id: Uuid,
    request: RequestIdentity,
) -> Result<(), Error> {
    let contract = Contract::create(
        Uuid::now_v7().try_into()?,
        request.tenant_id.try_into()?,
        Uuid::now_v7().try_into()?,
        fields("Rolled back")?,
        request.principal_id.try_into()?,
        Utc::now(),
    )?;
    let target = Target::from(&contract);
    let key = WriteKey {
        tenant_id: request.tenant_id,
        principal_id: request.principal_id,
        operation: Operation::Create,
        key: "fail-outbox".into(),
        fingerprint: [7; 32],
    };
    let result = store
        .commit(Commit {
            request,
            key: key.clone(),
            access: ReplayAccess::Create {
                organization_unit_id: target.organization_unit_id,
            },
            effect: Effect::Create(contract),
            response: Response::Contract {
                target,
                aggregate_version: 1,
                version_no: 1,
                status: contract::domain::ContractStatus::Draft,
            },
            events: vec![Event {
                id: event_id,
                target,
                aggregate_version: 1,
                version_no: 1,
                kind: EventKind::Created {
                    organization_unit_id: target.organization_unit_id,
                },
            }],
            expires_at: Utc::now() + Duration::hours(24),
        })
        .await;
    assert!(matches!(result, Err(Error::Unavailable)));
    assert!(store
        .get(target.tenant_id, target.contract_id)
        .await?
        .is_none());
    assert!(store.replay(&key, Utc::now()).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn sqlite_persistence_contract() -> Result<(), Box<dyn std::error::Error>> {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    document_sqlite::MIGRATOR.run(&pool).await?;
    document_processing_sqlite::run_migrations(&pool).await?;
    contract_persistence::run_sqlite_migrations(&pool).await?;
    contract_persistence::run_sqlite_migrations(&pool).await?;
    let store = SqlContractStore::sqlite(pool.clone());
    let fixture = full_store_contract(store.clone(), None).await?;
    check_committed_state(&store, &fixture).await?;
    let query = audit_sqlite::SqliteAuditStore::new(pool.clone());
    let scope = AuditChainScope {
        tenant_id: fixture.actor.tenant_id,
        from: None,
        to: None,
    };
    let before = query.verify_chain(scope.clone()).await?;
    assert!(before.valid);
    let outbox: String =
        sqlx::query_scalar("SELECT event_id FROM outbox_events WHERE tenant_id=$1 LIMIT 1")
            .bind(fixture.actor.tenant_id.to_string())
            .fetch_one(&pool)
            .await?;
    check_rollback(&store, Uuid::parse_str(&outbox)?, fixture.actor).await?;
    assert_eq!(query.verify_chain(scope).await?, before);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database configured via DATABASE_URL; run in the real-infrastructure CI job"]
async fn postgres_persistence_contract() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    runtime_migration::MIGRATOR.run(&pool).await?;
    let store = SqlContractStore::postgres(pool.clone());
    let fixture = full_store_contract(store.clone(), Some(&pool)).await?;
    let query = audit_postgres::PostgresAuditStore::new(pool.clone());
    let scope = AuditChainScope {
        tenant_id: fixture.actor.tenant_id,
        from: None,
        to: None,
    };
    let before = query.verify_chain(scope.clone()).await?;
    assert!(before.valid);
    let (outbox,): (Uuid,) =
        sqlx::query_as("SELECT event_id FROM outbox_events WHERE tenant_id=$1 LIMIT 1")
            .bind(fixture.actor.tenant_id.to_string())
            .fetch_one(&pool)
            .await?;
    check_rollback(&store, outbox, fixture.actor).await?;
    assert_eq!(query.verify_chain(scope).await?, before);
    let version_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE tenant_id=$1 AND event_type='contract.version_created.v1'",
    ).bind(fixture.actor.tenant_id.to_string()).fetch_one(&pool).await?;
    assert_eq!(usize::try_from(version_events)?, fixture.version_events);
    pool.close().await;
    let restarted = sqlx::PgPool::connect(&url).await?;
    check_committed_state(&SqlContractStore::postgres(restarted.clone()), &fixture).await?;

    // CI shares other suites' database. Only remove the outbox entries owned by these tenants.
    sqlx::query("DELETE FROM outbox_events WHERE tenant_id IN ($1,$2)")
        .bind(fixture.actor.tenant_id.to_string())
        .bind(fixture.other_tenant.to_string())
        .execute(&restarted)
        .await?;
    Ok(())
}
