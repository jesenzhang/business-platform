use audit::{AuditAction, AuditActor, AuditActorType, AuditEvent, AuditResource, AuditResult};
use chrono::{DateTime, Utc};
use contract::{
    application::{
        ActionKind, Approval, Commit, Effect, Error, Event, EventKind, Operation, Preparation,
        Rejection, RejectionContext, Replay, ReplayAccess, RequestIdentity, Target,
    },
    domain::{AcceptedReview, CandidateProvenance, Contract, ContractError, DocumentRevisionRef},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    codec::{encode, encode_preparation},
    database::{on_transaction, Pool, WriteTransaction},
    reads::{restore_time, ReceiptRow, READ_RECEIPT},
};

pub(crate) const fn operation_name(operation: Operation) -> &'static str {
    match operation {
        Operation::Create => "contract.create",
        Operation::Read => "contract.read",
        Operation::Link => "contract.document_link",
        Operation::Update => "contract.update_draft",
        Operation::Prepare(ActionKind::Apply) => "contract.prepare_apply",
        Operation::Prepare(ActionKind::Sign) => "contract.prepare_sign",
        Operation::Confirm(ActionKind::Apply) => "contract.apply",
        Operation::Confirm(ActionKind::Sign) => "contract.sign",
    }
}

pub(crate) async fn commit(pool: &Pool, command: Commit) -> Result<Replay, Error> {
    let mut tx = pool.begin().await?;
    let time_us = tx.clock_us().await?;
    if time_us >= command.request.credential_expires_at.timestamp_micros() {
        return Err(Error::Forbidden);
    }
    validate_scope(&command)?;

    if let Some(prior) = reserve_receipt(&mut tx, &command, time_us).await? {
        tx.commit().await?;
        return Ok(prior);
    }

    let now = restore_time(time_us)?;
    let metadata = apply_effect(&mut tx, &command.effect).await?;
    let request = command.request;
    let operation = command.key.operation;
    let audit_event = build_audit(
        request,
        metadata.target,
        operation,
        metadata.rejection_context,
        None,
        now,
    )?;
    for event in &command.events {
        if event.target != metadata.target {
            return Err(Error::Unavailable);
        }
        let correlation = metadata
            .rejection_context
            .preparation
            .map_or(request.request_id, |origin| origin.request_id);
        outbox(&mut tx, event, request, correlation, now).await?;
    }
    // Append last so the tenant audit lock does not cover the Outbox writes.
    // Both records still commit with the aggregate and its idempotency receipt.
    tx.audit(&audit_event).await?;
    tx.commit().await?;
    Ok(Replay {
        fingerprint: command.key.fingerprint,
        access: command.access,
        response: command.response,
        replayed: false,
    })
}

fn validate_scope(command: &Commit) -> Result<(), Error> {
    let request = command.request;
    if request.tenant_id != command.key.tenant_id
        || request.principal_id != command.key.principal_id
    {
        return Err(Error::NotFound);
    }
    let target = match &command.effect {
        Effect::Create(contract)
        | Effect::Link { contract, .. }
        | Effect::Update { contract, .. } => Target::from(contract),
        Effect::Prepare(preparation) => {
            if preparation.original_request.principal_id != request.principal_id
                || preparation.original_request.tenant_id != request.tenant_id
            {
                return Err(Error::NotFound);
            }
            preparation.target
        }
        Effect::Confirm(approval) => {
            if approval.original_request.principal_id != request.principal_id
                || approval.original_request.tenant_id != request.tenant_id
            {
                return Err(Error::NotFound);
            }
            Target::from(&approval.contract)
        }
    };
    if target.tenant_id != request.tenant_id {
        return Err(Error::NotFound);
    }
    let matches_scope = match command.access {
        ReplayAccess::Create {
            organization_unit_id,
        } => {
            matches!(command.effect, Effect::Create(_))
                && target.organization_unit_id == organization_unit_id
        }
        ReplayAccess::Contract(scope) | ReplayAccess::Document { target: scope, .. } => {
            target == scope
        }
    };
    if !matches_scope {
        return Err(Error::Unavailable);
    }
    Ok(())
}

async fn reserve_receipt(
    tx: &mut WriteTransaction,
    command: &Commit,
    now: i64,
) -> Result<Option<Replay>, Error> {
    let key = &command.key;
    let actor = key.principal_id.to_string();
    let tenant = key.tenant_id.to_string();
    let operation = operation_name(key.operation);
    let access = encode(command.access)?;
    let response = encode(&command.response)?;
    let inserted = on_transaction!(tx, connection => sqlx::query(
        "INSERT INTO contract_idempotency
         (tenant_id, principal_id, operation, idempotency_key, fingerprint, expires_at_us, access, response)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT (tenant_id, principal_id, operation, idempotency_key) DO UPDATE SET
            fingerprint=excluded.fingerprint, expires_at_us=excluded.expires_at_us,
            access=excluded.access, response=excluded.response
         WHERE contract_idempotency.expires_at_us <= $9")
        .bind(&tenant).bind(&actor).bind(operation).bind(&key.key)
        .bind(hex::encode(key.fingerprint)).bind(command.expires_at.timestamp_micros())
        .bind(access).bind(response).bind(now)
        .execute(&mut **connection).await.map(|result| result.rows_affected())
    ).map_err(|_| Error::Unavailable)?;
    if inserted == 1 {
        return Ok(None);
    }
    let row: ReceiptRow = on_transaction!(tx, connection => sqlx::query_as(READ_RECEIPT)
        .bind(tenant).bind(actor).bind(operation).bind(&key.key).bind(now)
        .fetch_one(&mut **connection).await
    )
    .map_err(|_| Error::Unavailable)?;
    let previous = row.restore(key)?;
    if previous.fingerprint != key.fingerprint {
        return Err(Error::IdempotencyConflict);
    }
    Ok(Some(previous))
}

struct AuditMetadata {
    target: Target,
    rejection_context: RejectionContext,
}

async fn apply_effect(tx: &mut WriteTransaction, effect: &Effect) -> Result<AuditMetadata, Error> {
    let (contract, previous_version, original) = match effect {
        Effect::Create(contract) => {
            insert_aggregate(tx, contract).await?;
            insert_version(tx, contract).await?;
            (contract, 0, None)
        }
        Effect::Link {
            contract,
            expected_version,
        } => {
            update_aggregate(tx, contract, *expected_version).await?;
            (contract, *expected_version, None)
        }
        Effect::Update {
            contract,
            expected_version,
        } => {
            update_aggregate(tx, contract, *expected_version).await?;
            insert_version(tx, contract).await?;
            (contract, *expected_version, None)
        }
        Effect::Prepare(preparation) => {
            insert_preparation(tx, preparation).await?;
            return Ok(AuditMetadata {
                target: preparation.target,
                rejection_context: preparation.rejection_context(),
            });
        }
        Effect::Confirm(approval) => {
            confirm(tx, approval).await?;
            (
                &approval.contract,
                approval.expected_version,
                Some(contract::application::PreparationAuditRef {
                    id: approval.preparation_id,
                    request_id: approval.original_request.request_id,
                    trace_id: approval.original_request.trace_id,
                }),
            )
        }
    };
    let candidate = contract
        .current()
        .candidate()
        .map(CandidateProvenance::review);
    let source = contract.linked_source();
    Ok(AuditMetadata {
        target: Target::from(contract),
        rejection_context: RejectionContext {
            preparation: original,
            expected_version: previous_version,
            version_no: contract.current().number(),
            document_id: source.map(|value| value.document_id().get()),
            revision_id: source.map(|value| value.revision_id().get()),
            content_revision: source.map(DocumentRevisionRef::content_revision),
            candidate: candidate.map(AcceptedReview::candidate),
            review_id: candidate.map(|value| value.review_id().get()),
        },
    })
}

async fn insert_aggregate(tx: &mut WriteTransaction, contract: &Contract) -> Result<(), Error> {
    on_transaction!(tx, connection => sqlx::query(
        "INSERT INTO contract_aggregates
           (tenant_id, contract_id, organization_unit_id, aggregate_version, current_version, created_at_us)
         VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(contract.tenant_id().get().to_string()).bind(contract.id().get().to_string())
        .bind(contract.organization_unit_id().get().to_string())
        .bind(contract.aggregate_version()).bind(contract.current().number())
        .bind(contract.created_at().timestamp_micros())
        .execute(&mut **connection).await.map(|_| ())
    ).map_err(|_| Error::Unavailable)
}

async fn update_aggregate(
    tx: &mut WriteTransaction,
    contract: &Contract,
    expected_version: i64,
) -> Result<(), Error> {
    if expected_version.checked_add(1) != Some(contract.aggregate_version()) {
        return Err(Error::Unavailable);
    }
    let source = contract.linked_source().map(encode).transpose()?;
    let signature = contract.signature().map(encode).transpose()?;
    let rows = on_transaction!(tx, connection => sqlx::query(
        "UPDATE contract_aggregates SET aggregate_version=$1, current_version=$2, linked_source=$3, signature=$4
         WHERE tenant_id=$5 AND contract_id=$6 AND aggregate_version=$7 AND signature IS NULL")
        .bind(contract.aggregate_version()).bind(contract.current().number()).bind(source).bind(signature)
        .bind(contract.tenant_id().get().to_string()).bind(contract.id().get().to_string()).bind(expected_version)
        .execute(&mut **connection).await.map(|result| result.rows_affected())
    ).map_err(|_| Error::Unavailable)?;
    if rows == 0 {
        return Err(ContractError::VersionConflict.into());
    }
    Ok(())
}

async fn insert_version(tx: &mut WriteTransaction, contract: &Contract) -> Result<(), Error> {
    let snapshot = encode(contract.current())?;
    on_transaction!(tx, connection => sqlx::query(
        "INSERT INTO contract_versions (tenant_id,contract_id,version_no,snapshot) VALUES ($1,$2,$3,$4)")
        .bind(contract.tenant_id().get().to_string()).bind(contract.id().get().to_string())
        .bind(contract.current().number()).bind(snapshot)
        .execute(&mut **connection).await.map(|_| ())
    ).map_err(|_| Error::Unavailable)
}

async fn insert_preparation(
    tx: &mut WriteTransaction,
    preparation: &Preparation,
) -> Result<(), Error> {
    let serialized = encode_preparation(preparation)?;
    let rows = on_transaction!(tx, connection => sqlx::query(
        "INSERT INTO contract_preparations
           (tenant_id, contract_id, principal_id, preparation_id, expires_at_us, preparation)
         SELECT c.tenant_id, c.contract_id, $1, $2, $3, $4 FROM contract_aggregates c
         WHERE c.tenant_id=$5 AND c.contract_id=$6 AND c.aggregate_version=$7 AND c.signature IS NULL")
        .bind(preparation.original_request.principal_id.to_string()).bind(preparation.id.to_string())
        .bind(preparation.expires_at.timestamp_micros()).bind(serialized)
        .bind(preparation.target.tenant_id.to_string()).bind(preparation.target.contract_id.to_string())
        .bind(preparation.expected_version)
        .execute(&mut **connection).await.map(|result| result.rows_affected())
    ).map_err(|_| Error::Unavailable)?;
    if rows == 0 {
        return Err(ContractError::VersionConflict.into());
    }
    Ok(())
}

const PG_CONSUME: &str = "
    UPDATE contract_preparations SET consumed=1
    WHERE tenant_id=$1 AND contract_id=$2 AND principal_id=$3 AND preparation_id=$4 AND consumed=0
        AND LEAST(expires_at_us,$5) > floor(extract(epoch FROM clock_timestamp()) * 1000000)::bigint";

const SQLITE_CONSUME: &str = "
    UPDATE contract_preparations SET consumed=1
    WHERE tenant_id=$1 AND contract_id=$2 AND principal_id=$3 AND preparation_id=$4 AND consumed=0
        AND min(expires_at_us,$5) >
            CAST(strftime('%s','now') AS INTEGER) * 1000000
              + CAST(substr(strftime('%f','now'),4,3) AS INTEGER) * 1000 + 999";

async fn confirm(tx: &mut WriteTransaction, approval: &Approval) -> Result<(), Error> {
    let contract = &approval.contract;
    // Acquire the aggregate write lock before checking the database deadline.
    // A contender may hold it past expiry even if the preparation is unlocked.
    update_aggregate(tx, contract, approval.expected_version).await?;

    let tenant_id = contract.tenant_id().get().to_string();
    let contract_id = contract.id().get().to_string();
    let principal_id = approval.original_request.principal_id.to_string();
    let prep_id = approval.preparation_id.to_string();
    let consume = match tx {
        WriteTransaction::Postgres(_) => PG_CONSUME,
        WriteTransaction::Sqlite(_) => SQLITE_CONSUME,
    };
    let rows = on_transaction!(tx, connection => sqlx::query(consume)
        .bind(&tenant_id).bind(&contract_id).bind(&principal_id).bind(&prep_id)
        .bind(approval.valid_until.timestamp_micros())
        .execute(&mut **connection).await.map(|result| result.rows_affected())
    )
    .map_err(|_| Error::Unavailable)?;
    if rows == 0 {
        let consumed: Option<i64> = on_transaction!(tx, connection => sqlx::query_scalar(
           "SELECT consumed FROM contract_preparations
            WHERE tenant_id=$1 AND contract_id=$2 AND principal_id=$3 AND preparation_id=$4")
            .bind(&tenant_id).bind(&contract_id).bind(&principal_id).bind(&prep_id)
            .fetch_optional(&mut **connection).await
        )
        .map_err(|_| Error::Unavailable)?;
        return Err(match consumed {
            Some(0) => Error::ConfirmationExpired,
            Some(1) => Error::ConfirmationConsumed,
            _ => Error::NotFound,
        });
    }

    if let Some(candidate) = approval.applied_candidate {
        let rows = on_transaction!(tx, connection => sqlx::query(
            "INSERT INTO contract_candidate_applications (tenant_id,contract_id,candidate_id,candidate_version)
             VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(tenant_id).bind(contract_id).bind(candidate.candidate_id().get().to_string())
            .bind(candidate.version()).execute(&mut **connection).await.map(|result| result.rows_affected())
        ).map_err(|_| Error::Unavailable)?;
        if rows == 0 {
            return Err(Error::AlreadyApplied);
        }
        insert_version(tx, contract).await?;
    }
    Ok(())
}

pub(crate) async fn record_rejection(pool: &Pool, rejection: Rejection) -> Result<(), Error> {
    if rejection.request.tenant_id != rejection.target.tenant_id {
        return Err(Error::NotFound);
    }
    let mut tx = pool.begin().await?;
    let now = restore_time(tx.clock_us().await?)?;
    let event = build_audit(
        rejection.request,
        rejection.target,
        rejection.operation,
        rejection.context,
        Some(rejection.code),
        now,
    )?;
    tx.audit(&event).await?;
    tx.commit().await
}

fn build_audit(
    request: RequestIdentity,
    target: Target,
    operation: Operation,
    context: RejectionContext,
    code: Option<&str>,
    now: DateTime<Utc>,
) -> Result<AuditEvent, Error> {
    let preparation = context.preparation.map(|source| json!({
        "preparation_id": source.id, "request_id": source.request_id, "trace_id": source.trace_id,
    }));
    let details = json!({
        "expected_version": context.expected_version,
        "version_no": context.version_no,
        "document_id": context.document_id,
        "revision_id": context.revision_id,
        "content_revision": context.content_revision,
        "candidate": context.candidate,
        "review_id": context.review_id,
        "preparation": preparation,
    });
    let result = match code {
        None => AuditResult::Succeeded,
        Some("CONTRACT_FORBIDDEN") => AuditResult::Denied,
        _ => AuditResult::Failed,
    };
    AuditEvent::new(
        Uuid::now_v7(),
        target.tenant_id,
        AuditActor {
            actor_type: AuditActorType::User,
            actor_id: request.principal_id,
        },
        AuditAction::new(operation_name(operation)).map_err(|_| Error::Unavailable)?,
        AuditResource::new("contract", target.contract_id.to_string())
            .map_err(|_| Error::Unavailable)?,
        request.request_id,
        context.preparation.map(|source| source.request_id),
        Some(request.request_id),
        Some(request.trace_id.to_string()),
        None,
        result,
        code.map(str::to_owned),
        None,
        None,
        Vec::new(),
        details,
        "v1",
        now,
    )
    .map_err(|_| Error::Unavailable)
}

async fn outbox(
    tx: &mut WriteTransaction,
    event: &Event,
    request: RequestIdentity,
    correlation: Uuid,
    now: DateTime<Utc>,
) -> Result<(), Error> {
    let payload = json!({
        "event_id": event.id, "event_type": event.kind.event_type(), "schema_version": 1,
        "occurred_at": now, "producer": "contract", "correlation_id": correlation,
        "causation_id": request.request_id, "trace_id": request.trace_id, "tenant_id": event.target.tenant_id,
        "subject_ref": { "resource_kind": "contract", "resource_id": event.target.contract_id },
        "payload": event_payload(event)?,
    });
    let tenant = event.target.tenant_id.to_string();
    let target = event.target.contract_id.to_string();
    let trace = request.trace_id.to_string();

    match tx {
        WriteTransaction::Postgres(connection) => sqlx::query(
            "INSERT INTO outbox_events
            (event_id,event_type,tenant_id,aggregate_id,aggregate_type,payload,schema_version,trace_id,occurred_at)
            VALUES ($1,$2,$3,$4,'contract',$5,'v1',$6,$7)")
            .bind(event.id)
            .bind(event.kind.event_type())
            .bind(tenant)
            .bind(target)
            .bind(payload)
            .bind(trace)
            .bind(now)
            .execute(&mut **connection)
            .await
            .map(|_| ()),
        // The SQLite platform catalog keeps the trace in the event envelope.
        WriteTransaction::Sqlite(connection) => sqlx::query(
            "INSERT INTO outbox_events
            (event_id,event_type,tenant_id,aggregate_id,aggregate_type,payload,schema_version,occurred_at)
            VALUES ($1,$2,$3,$4,'contract',$5,'v1',$6)")
            .bind(event.id.to_string())
            .bind(event.kind.event_type())
            .bind(tenant)
            .bind(target)
            .bind(payload.to_string())
            .bind(now.to_rfc3339())
            .execute(&mut **connection)
            .await
            .map(|_| ()),
    }
    .map_err(|_| Error::Unavailable)
}

fn event_payload(event: &Event) -> Result<Value, Error> {
    let mut payload = match &event.kind {
        EventKind::Created {
            organization_unit_id,
        } => json!({ "organization_unit_id": organization_unit_id }),
        EventKind::DocumentLinked {
            document_id,
            revision_id,
            content_revision,
        } => json!({
            "document_id": document_id, "revision_id": revision_id, "content_revision": content_revision,
        }),
        EventKind::VersionCreated { source_kind } => json!({ "source_kind": source_kind }),
        EventKind::FieldsApplied {
            candidate_id,
            candidate_version,
            review_id,
            revision_id,
            changed_fields,
        } => json!({
            "candidate_id": candidate_id, "candidate_version": candidate_version,
            "review_id": review_id, "revision_id": revision_id, "changed_fields": changed_fields,
        }),
        EventKind::VersionSigned {
            document_id,
            revision_id,
            signed_at,
        } => json!({
            "document_id": document_id, "revision_id": revision_id, "signed_at": signed_at,
        }),
    };
    let fields = payload.as_object_mut().ok_or(Error::Unavailable)?;
    fields.insert("contract_id".to_owned(), json!(event.target.contract_id));
    fields.insert(
        "aggregate_version".to_owned(),
        json!(event.aggregate_version),
    );
    fields.insert("version_no".to_owned(), json!(event.version_no));
    Ok(payload)
}
