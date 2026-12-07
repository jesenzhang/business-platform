use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Utc};
use contract::{
    application::{
        Commit, ContractStore, Error, ListFilter, ListItem, ListPage, Page, Preparation, ReadScope,
        Rejection, Replay, ReplayAccess, Target, WriteKey,
    },
    domain::{CandidateRef, Contract, ContractState, ContractStatus, ContractVersion},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    codec::{decode, encode, Snapshot, SourceSnapshot, StoredPreparation},
    database::{on_pool, Pool},
    writes, SqlContractStore,
};

#[derive(sqlx::FromRow)]
struct AggregateRow {
    organization_unit_id: String,
    aggregate_version: i64,
    current_version: i64,
    created_at_us: i64,
    linked_source: Option<String>,
    signature: Option<String>,
    snapshot: String,
}

impl AggregateRow {
    fn restore(self, tenant_id: Uuid, id: Uuid) -> Result<Contract, Error> {
        let current = decode::<Snapshot>(&self.snapshot)?.restore()?;
        if current.number() != self.current_version {
            return Err(Error::Unavailable);
        }
        let org = parse_id(&self.organization_unit_id)?;
        let linked_source = self
            .linked_source
            .as_deref()
            .map(decode::<SourceSnapshot>)
            .transpose()?
            .map(SourceSnapshot::restore)
            .transpose()?;
        let signature = self.signature.as_deref().map(decode).transpose()?;
        Contract::rehydrate(ContractState {
            id: id.try_into()?,
            tenant_id: tenant_id.try_into()?,
            organization_unit_id: org.try_into()?,
            aggregate_version: self.aggregate_version,
            created_at: restore_time(self.created_at_us)?,
            current,
            linked_source,
            signature,
        })
        .map_err(|_| Error::Unavailable)
    }
}

#[derive(sqlx::FromRow)]
struct ListingRow {
    organization_unit_id: String,
    contract_id: String,
    aggregate_version: i64,
    current_version: i64,
    created_at_us: i64,
    signature: Option<String>,
    snapshot: String,
}

impl ListingRow {
    fn restore(self, tenant_id: Uuid) -> Result<ListItem, Error> {
        let current = decode::<Snapshot>(&self.snapshot)?.restore()?;
        if current.number() != self.current_version {
            return Err(Error::Unavailable);
        }
        Ok(ListItem {
            target: Target {
                tenant_id,
                organization_unit_id: parse_id(&self.organization_unit_id)?,
                contract_id: parse_id(&self.contract_id)?,
            },
            created_at: restore_time(self.created_at_us)?,
            status: if self.signature.is_some() {
                ContractStatus::Signed
            } else {
                ContractStatus::Draft
            },
            title: current.fields().title().to_owned(),
            aggregate_version: self.aggregate_version,
            version_no: self.current_version,
        })
    }
}

#[derive(sqlx::FromRow)]
struct PreparationRow {
    preparation: String,
    expires_at_us: i64,
    consumed: i64,
    organization_unit_id: String,
}

#[derive(sqlx::FromRow)]
pub(crate) struct ReceiptRow {
    fingerprint: String,
    access: String,
    response: String,
}

impl ReceiptRow {
    pub(crate) fn restore(self, key: &WriteKey) -> Result<Replay, Error> {
        let mut fingerprint = [0; 32];
        hex::decode_to_slice(&self.fingerprint, &mut fingerprint)
            .map_err(|_| Error::Unavailable)?;
        let access: ReplayAccess = decode(&self.access)?;
        if access
            .tenant_id()
            .is_some_and(|tenant| tenant != key.tenant_id)
        {
            return Err(Error::Unavailable);
        }
        Ok(Replay {
            fingerprint,
            access,
            response: decode(&self.response)?,
            replayed: true,
        })
    }
}

#[derive(Serialize, Deserialize, Eq, PartialEq)]
struct ListCursor {
    version: u16,
    tenant_id: Uuid,
    org: Option<Uuid>,
    status: Option<ContractStatus>,
    created_at_us: i64,
    id: Uuid,
}

#[derive(Serialize, Deserialize, Eq, PartialEq)]
struct HistoryCursor {
    version: u16,
    target: Target,
    before: i64,
}

fn cursor<T: serde::de::DeserializeOwned>(token: &str) -> Result<T, Error> {
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::InvalidRequest)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidRequest)
}

fn token(value: impl Serialize) -> Result<String, Error> {
    Ok(URL_SAFE_NO_PAD.encode(encode(value)?))
}

const PG_LIST: &str = "
    SELECT c.organization_unit_id, c.contract_id, c.aggregate_version, c.current_version,
           c.created_at_us, c.signature, v.snapshot
    FROM contract_aggregates c JOIN contract_versions v
        ON v.tenant_id = c.tenant_id AND v.contract_id = c.contract_id
        AND v.version_no = c.current_version
    WHERE c.tenant_id = $1
        AND ($2 = '' OR c.organization_unit_id = $2)
        AND ($3 = -1 OR (c.signature IS NOT NULL) = ($3 = 1))
        AND ($4 = 1
            OR c.organization_unit_id IN (SELECT jsonb_array_elements_text($5::jsonb))
            OR c.contract_id IN (SELECT jsonb_array_elements_text($6::jsonb)))
        AND (c.created_at_us < $7 OR (c.created_at_us = $7 AND c.contract_id < $8))
    ORDER BY c.created_at_us DESC, c.contract_id DESC LIMIT $9";

const SQLITE_LIST: &str = "
    SELECT c.organization_unit_id, c.contract_id, c.aggregate_version, c.current_version,
           c.created_at_us, c.signature, v.snapshot
    FROM contract_aggregates c JOIN contract_versions v
        ON v.tenant_id = c.tenant_id AND v.contract_id = c.contract_id
        AND v.version_no = c.current_version
    WHERE c.tenant_id = $1
        AND ($2 = '' OR c.organization_unit_id = $2)
        AND ($3 = -1 OR (c.signature IS NOT NULL) = ($3 = 1))
        AND ($4 = 1
            OR c.organization_unit_id IN (SELECT value FROM json_each($5))
            OR c.contract_id IN (SELECT value FROM json_each($6)))
        AND (c.created_at_us < $7 OR (c.created_at_us = $7 AND c.contract_id < $8))
    ORDER BY c.created_at_us DESC, c.contract_id DESC LIMIT $9";

pub(crate) const READ_RECEIPT: &str = "SELECT fingerprint, access, response FROM contract_idempotency
    WHERE tenant_id = $1 AND principal_id = $2 AND operation = $3 AND idempotency_key = $4 AND expires_at_us > $5";

#[async_trait::async_trait]
impl ContractStore for SqlContractStore {
    async fn retains_source(
        &self,
        target: Target,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<bool, Error> {
        const PG: &str = "SELECT EXISTS (
            SELECT 1 FROM contract_aggregates c WHERE c.tenant_id=$1 AND c.contract_id=$2
                AND ((c.linked_source::jsonb->>'document_id'=$3 AND c.linked_source::jsonb->>'revision_id'=$4)
                    OR EXISTS (SELECT 1 FROM contract_versions v WHERE v.tenant_id=c.tenant_id AND v.contract_id=c.contract_id
                        AND v.snapshot::jsonb->'source'->>'document_id'=$3 AND v.snapshot::jsonb->'source'->>'revision_id'=$4))
        )";
        const SQLITE: &str = "SELECT EXISTS (
            SELECT 1 FROM contract_aggregates c WHERE c.tenant_id=$1 AND c.contract_id=$2
                AND ((json_extract(c.linked_source,'$.document_id')=$3 AND json_extract(c.linked_source,'$.revision_id')=$4)
                    OR EXISTS (SELECT 1 FROM contract_versions v WHERE v.tenant_id=c.tenant_id AND v.contract_id=c.contract_id
                        AND json_extract(v.snapshot,'$.source.document_id')=$3 AND json_extract(v.snapshot,'$.source.revision_id')=$4))
        )";
        let statement = match self.pool {
            Pool::Postgres(_) => PG,
            Pool::Sqlite(_) => SQLITE,
        };
        on_pool!(&self.pool, pool => sqlx::query_scalar(statement)
            .bind(target.tenant_id.to_string())
            .bind(target.contract_id.to_string())
            .bind(document_id.to_string())
            .bind(revision_id.to_string())
            .fetch_one(pool).await
        )
        .map_err(|_| Error::Unavailable)
    }
    async fn get(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<Contract>, Error> {
        let row: Option<AggregateRow> = on_pool!(&self.pool, pool => sqlx::query_as(
            "SELECT c.organization_unit_id, c.aggregate_version, c.current_version, c.created_at_us,
                    c.linked_source, c.signature, v.snapshot
             FROM contract_aggregates c JOIN contract_versions v ON v.tenant_id = c.tenant_id
                AND v.contract_id = c.contract_id AND v.version_no = c.current_version
             WHERE c.tenant_id = $1 AND c.contract_id = $2")
            .bind(tenant_id.to_string()).bind(id.to_string()).fetch_optional(pool).await
        )
        .map_err(|_| Error::Unavailable)?;
        row.map(|row| row.restore(tenant_id, id)).transpose()
    }

    async fn list(
        &self,
        tenant_id: Uuid,
        scope: &ReadScope,
        filter: &ListFilter,
        page: &Page,
    ) -> Result<ListPage, Error> {
        let at = page.cursor().map(cursor::<ListCursor>).transpose()?;
        if at.as_ref().is_some_and(|key| {
            key.version != 1
                || key.tenant_id != tenant_id
                || key.org != filter.organization_unit_id
                || key.status != filter.status
                || key.id.is_nil()
        }) {
            return Err(Error::InvalidRequest);
        }

        let org = filter
            .organization_unit_id
            .map_or_else(String::new, |id| id.to_string());
        let status: i64 = match filter.status {
            None => -1,
            Some(ContractStatus::Draft) => 0,
            Some(ContractStatus::Signed) => 1,
        };
        let orgs = encode(&scope.organization_units)?;
        let ids = encode(&scope.contracts)?;
        let before = at.as_ref().map_or(i64::MAX, |key| key.created_at_us);
        let before_id = at
            .as_ref()
            .map_or_else(String::new, |key| key.id.to_string());
        let sql = match &self.pool {
            Pool::Postgres(_) => PG_LIST,
            Pool::Sqlite(_) => SQLITE_LIST,
        };
        let rows: Vec<ListingRow> = on_pool!(&self.pool, pool => sqlx::query_as(sql)
            .bind(tenant_id.to_string()).bind(org).bind(status).bind(i64::from(scope.tenant_wide))
            .bind(orgs).bind(ids).bind(before).bind(before_id)
            .bind(i64::from(page.limit()) + 1).fetch_all(pool).await
        )
        .map_err(|_| Error::Unavailable)?;

        let has_more = rows.len() > usize::from(page.limit());
        let items = rows
            .into_iter()
            .take(usize::from(page.limit()))
            .map(|row| row.restore(tenant_id))
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = items
            .last()
            .filter(|_| has_more)
            .map(|last| {
                token(ListCursor {
                    version: 1,
                    tenant_id,
                    org: filter.organization_unit_id,
                    status: filter.status,
                    created_at_us: last.created_at.timestamp_micros(),
                    id: last.target.contract_id,
                })
            })
            .transpose()?;
        Ok(ListPage { items, next_cursor })
    }

    async fn versions(
        &self,
        target: Target,
        through_version: i64,
        page: &Page,
    ) -> Result<(Vec<ContractVersion>, Option<String>), Error> {
        let before = page.cursor().map(cursor::<HistoryCursor>).transpose()?;
        if before
            .as_ref()
            .is_some_and(|key| key.version != 1 || key.target != target || key.before < 1)
        {
            return Err(Error::InvalidRequest);
        }

        let rows: Vec<(i64, String)> = on_pool!(&self.pool, pool => sqlx::query_as(
            "SELECT version_no, snapshot FROM contract_versions
             WHERE tenant_id = $1 AND contract_id = $2 AND version_no <= $3
                 AND ($4 = 0 OR version_no < $4)
             ORDER BY version_no DESC LIMIT $5")
            .bind(target.tenant_id.to_string()).bind(target.contract_id.to_string()).bind(through_version)
            .bind(before.map_or(0, |cursor| cursor.before))
            .bind(i64::from(page.limit()) + 1).fetch_all(pool).await
        ).map_err(|_| Error::Unavailable)?;
        let has_more = rows.len() > usize::from(page.limit());
        let versions = rows
            .into_iter()
            .take(usize::from(page.limit()))
            .map(|(number, state)| {
                let version = decode::<Snapshot>(&state)?.restore()?;
                if version.number() != number {
                    return Err(Error::Unavailable);
                }
                Ok(version)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = versions
            .last()
            .filter(|_| has_more)
            .map(|last| {
                token(HistoryCursor {
                    version: 1,
                    target,
                    before: last.number(),
                })
            })
            .transpose()?;
        Ok((versions, next_cursor))
    }

    async fn preparation(
        &self,
        tenant_id: Uuid,
        principal_id: Uuid,
        contract_id: Uuid,
        preparation_id: Uuid,
    ) -> Result<Option<Preparation>, Error> {
        let row: Option<PreparationRow> = on_pool!(&self.pool, pool => sqlx::query_as(
            "SELECT p.preparation, p.expires_at_us, p.consumed, c.organization_unit_id
             FROM contract_preparations p JOIN contract_aggregates c
                 ON c.tenant_id = p.tenant_id AND c.contract_id = p.contract_id
             WHERE p.tenant_id = $1 AND p.principal_id = $2 AND p.contract_id = $3 AND p.preparation_id = $4")
            .bind(tenant_id.to_string()).bind(principal_id.to_string())
            .bind(contract_id.to_string()).bind(preparation_id.to_string())
            .fetch_optional(pool).await
        ).map_err(|_| Error::Unavailable)?;
        row.map(|row| {
            decode::<StoredPreparation>(&row.preparation)?.restore(
                Target {
                    tenant_id,
                    contract_id,
                    organization_unit_id: parse_id(&row.organization_unit_id)?,
                },
                principal_id,
                preparation_id,
                restore_time(row.expires_at_us)?,
                row.consumed == 1,
            )
        })
        .transpose()
    }

    async fn replay(&self, key: &WriteKey, now: DateTime<Utc>) -> Result<Option<Replay>, Error> {
        let row: Option<ReceiptRow> = on_pool!(&self.pool, pool => sqlx::query_as(READ_RECEIPT)
            .bind(key.tenant_id.to_string()).bind(key.principal_id.to_string())
            .bind(writes::operation_name(key.operation)).bind(&key.key)
            .bind(now.timestamp_micros()).fetch_optional(pool).await
        )
        .map_err(|_| Error::Unavailable)?;
        row.map(|row| row.restore(key)).transpose()
    }

    async fn candidate_applied(
        &self,
        target: Target,
        candidate: CandidateRef,
    ) -> Result<bool, Error> {
        let found: Option<i64> = on_pool!(&self.pool, pool => sqlx::query_scalar(
            "SELECT candidate_version FROM contract_candidate_applications
             WHERE tenant_id=$1 AND contract_id=$2 AND candidate_id=$3 AND candidate_version=$4")
            .bind(target.tenant_id.to_string()).bind(target.contract_id.to_string())
            .bind(candidate.candidate_id().get().to_string()).bind(candidate.version())
            .fetch_optional(pool).await
        )
        .map_err(|_| Error::Unavailable)?;
        Ok(found.is_some())
    }

    async fn commit(&self, commit: Commit) -> Result<Replay, Error> {
        writes::commit(&self.pool, commit).await
    }

    async fn record_rejection(&self, rejection: Rejection) -> Result<(), Error> {
        writes::record_rejection(&self.pool, rejection).await
    }
}

pub(crate) fn parse_id(value: &str) -> Result<Uuid, Error> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or(Error::Unavailable)
}

pub(crate) fn restore_time(value: i64) -> Result<DateTime<Utc>, Error> {
    DateTime::from_timestamp_micros(value).ok_or(Error::Unavailable)
}
