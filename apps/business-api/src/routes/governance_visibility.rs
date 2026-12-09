use std::collections::{HashMap, HashSet};

use audit::{
    AuditChainScope, AuditChainVerification, AuditCursor, AuditError, AuditEvent, AuditPage,
    AuditQueryRequest,
};
use contract::application::Error as ContractError;
use data_integrity::{
    FindingStatus, IntegrityFinding, IntegrityScanRun, IntegrityScanScope, PROCESSING_JOB_RESOURCE,
};
use document_processing::FieldExtractionProfile;
use uuid::Uuid;

use crate::{api_error::ApiError, state::GovernanceServices};

use super::contracts::{ContractRequest, ManagedAccess};

const QUERY_WINDOW: u16 = 200;

pub(super) struct GovernanceVisibility<'a> {
    contract: Option<&'a ContractRequest>,
    services: &'a GovernanceServices,
    tenant_id: Uuid,
    visible: HashMap<(String, String), bool>,
}

impl<'a> GovernanceVisibility<'a> {
    pub fn new(
        contract: Option<&'a ContractRequest>,
        services: &'a GovernanceServices,
        tenant_id: Uuid,
    ) -> Self {
        Self {
            contract,
            services,
            tenant_id,
            visible: HashMap::new(),
        }
    }

    pub async fn scan(&mut self, scope: &IntegrityScanScope) -> Result<bool, ApiError> {
        if scope.tenant_id != Some(self.tenant_id) {
            return Ok(false);
        }
        match scope.historical_processing_job_id() {
            Ok(Some(id)) => {
                return self
                    .resource(PROCESSING_JOB_RESOURCE, &id.to_string())
                    .await
            }
            Ok(None) => (),
            Err(_) => return Ok(false),
        }
        self.can_read_all_managed_sources().await
    }

    async fn can_read_all_managed_sources(&self) -> Result<bool, ApiError> {
        let Some(contract) = self.contract else {
            return Ok(true);
        };
        match contract
            .services
            .authority
            .policy
            .can_read_all_managed_sources(&contract.identity)
            .await
        {
            Ok(allowed) => Ok(allowed),
            Err(ContractError::Forbidden) => Ok(false),
            Err(_) => Err(ApiError::service_unavailable("contract authority")),
        }
    }

    pub async fn scans(&mut self, limit: u16) -> Result<Vec<IntegrityScanRun>, ApiError> {
        let query = &self.services.integrity_queries;
        let tenant = Some(self.tenant_id);
        let unavailable = |_| ApiError::service_unavailable("integrity scan query");
        if self.contract.is_none() {
            return query
                .list_scan_runs(tenant, limit)
                .await
                .map_err(unavailable);
        }
        let limit = usize::from(limit.clamp(1, QUERY_WINDOW));
        let mut visible = Vec::with_capacity(limit);
        let mut before = None;
        loop {
            let page = query
                .scan_window(tenant, before, QUERY_WINDOW)
                .await
                .map_err(unavailable)?;
            let end = page.len() < usize::from(QUERY_WINDOW);
            before = page.last().map(|run| run.id);
            for run in page {
                if let Some(run) = self.readable_scan(run).await? {
                    visible.push(run);
                    if visible.len() == limit {
                        return Ok(visible);
                    }
                }
            }
            if end {
                return Ok(visible);
            }
        }
    }

    pub async fn readable_scan(
        &mut self,
        mut run: IntegrityScanRun,
    ) -> Result<Option<IntegrityScanRun>, ApiError> {
        if run.tenant_id != Some(self.tenant_id) || !self.scan(&run.scope).await? {
            return Ok(None);
        }
        // Reflect the processing scope actually used, including for rows written before validation.
        let job_id = run
            .scope
            .historical_processing_job_id()
            .map_err(|_| ApiError::service_unavailable("integrity scan query"))?;
        if job_id.is_some() || run.scope.resource_type.is_some() {
            run.scope.resource_type = Some(PROCESSING_JOB_RESOURCE.to_string());
        }
        run.scope.resource_id = job_id.map(|id| id.to_string());
        Ok(Some(run))
    }

    pub async fn resource(&mut self, kind: &str, id: &str) -> Result<bool, ApiError> {
        let Some(contract) = self.contract else {
            return Ok(true);
        };
        if !matches!(
            kind,
            "contract" | "document" | "processing_job" | "repair_run" | "integrity_finding"
        ) {
            return Ok(true);
        }
        let Ok(resource_id) = Uuid::parse_str(id) else {
            return Ok(false);
        };
        let key = (kind.to_owned(), id.to_owned());
        if let Some(allowed) = self.visible.get(&key) {
            return Ok(*allowed);
        }
        let allowed = match kind {
            "repair_run" => {
                let run = self
                    .services
                    .repair_persistence
                    .load_run(resource_id)
                    .await
                    .map_err(|_| ApiError::service_unavailable("repair authority"))?;
                match run.filter(|run| run.tenant_id() == self.tenant_id) {
                    Some(run) => {
                        let target = &run.command().target;
                        Self::owner_resource(contract, &target.resource_type, &target.resource_id)
                            .await?
                    }
                    None => false,
                }
            }
            "integrity_finding" => {
                let finding = self
                    .services
                    .integrity_persistence
                    .load_finding(resource_id)
                    .await
                    .map_err(|_| ApiError::service_unavailable("integrity authority"))?;
                match finding.filter(|finding| finding.tenant_id() == self.tenant_id) {
                    Some(finding) => {
                        Self::owner_resource(
                            contract,
                            finding.resource_type(),
                            finding.resource_id(),
                        )
                        .await?
                    }
                    None => false,
                }
            }
            _ => Self::owner_resource(contract, kind, id).await?,
        };
        self.visible.insert(key, allowed);
        Ok(allowed)
    }

    async fn owner_resource(
        contract: &ContractRequest,
        kind: &str,
        id: &str,
    ) -> Result<bool, ApiError> {
        let Ok(id) = Uuid::parse_str(id) else {
            return Ok(false);
        };
        let tenant = contract.identity.tenant_id;
        match kind {
            "contract" => match contract.app().detail(&contract.identity, id).await {
                Ok(_) => Ok(true),
                Err(ContractError::NotFound | ContractError::Forbidden) => Ok(false),
                Err(_) => Err(ApiError::service_unavailable("contract authority")),
            },
            "document" => Self::document(contract, id, false).await,
            "processing_job" => {
                let detail = contract
                    .services
                    .authority
                    .jobs
                    .detail(tenant, id)
                    .await
                    .map_err(|_| ApiError::service_unavailable("processing authority"))?;
                let Some(detail) = detail else {
                    return Ok(false);
                };
                Self::document(
                    contract,
                    detail.job.document_id(),
                    detail.job.extraction_profile() != FieldExtractionProfile::DocumentGenericV1,
                )
                .await
            }
            _ => Ok(false),
        }
    }

    async fn document(
        contract: &ContractRequest,
        id: Uuid,
        must_be_managed: bool,
    ) -> Result<bool, ApiError> {
        match contract
            .managed_target(contract.identity.tenant_id, id, ManagedAccess::Read)
            .await
        {
            Ok(target) => Ok(target.is_some() || !must_be_managed),
            Err(error)
                if matches!(
                    error.error,
                    shared_kernel::error::AppError::NotFound { .. }
                        | shared_kernel::error::AppError::Forbidden(_)
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub async fn audit(&mut self, event: &AuditEvent) -> Result<bool, ApiError> {
        let resource = event.resource();
        if !self
            .resource(&resource.resource_type, &resource.resource_id)
            .await?
        {
            return Ok(false);
        }
        let Some(contract) = self.contract else {
            return Ok(true);
        };
        if resource.resource_type != "contract" {
            return Ok(true);
        }
        let details = event.details();
        let has_source = ["document_id", "revision_id", "candidate", "review_id"]
            .iter()
            .any(|key| details.get(key).is_some_and(|value| !value.is_null()));
        if !has_source {
            return Ok(true);
        }
        let ids = [
            Some(resource.resource_id.as_str()),
            details
                .get("document_id")
                .and_then(serde_json::Value::as_str),
            details
                .get("revision_id")
                .and_then(serde_json::Value::as_str),
        ];
        let [Some(contract_id), Some(document_id), Some(revision_id)] =
            ids.map(|id| id.and_then(|value| Uuid::parse_str(value).ok()))
        else {
            return Ok(false);
        };
        let target = match contract
            .managed_target(self.tenant_id, document_id, ManagedAccess::Read)
            .await
        {
            Ok(Some(target)) if target.contract_id == contract_id => target,
            Ok(_) => return Ok(false),
            Err(error)
                if matches!(
                    error.error,
                    shared_kernel::error::AppError::NotFound { .. }
                        | shared_kernel::error::AppError::Forbidden(_)
                ) =>
            {
                return Ok(false)
            }
            Err(error) => return Err(error),
        };
        // Audit records remain readable after the exact source drops out of Contract history.
        match contract
            .services
            .authority
            .managed_revision(target, document_id, revision_id)
            .await
        {
            Ok(_) => Ok(true),
            Err(ContractError::NotFound | ContractError::Forbidden | ContractError::Domain(_)) => {
                Ok(false)
            }
            Err(_) => Err(ApiError::service_unavailable("document authority")),
        }
    }

    pub async fn audit_page(
        &mut self,
        mut request: AuditQueryRequest,
    ) -> Result<AuditPage, ApiError> {
        let query = &self.services.audit_queries;
        if self.contract.is_none() {
            return query
                .list(request)
                .await
                .map_err(|_| ApiError::service_unavailable("audit query"));
        }
        let limit = usize::from(request.limit.clamp(1, QUERY_WINDOW));
        request.limit = QUERY_WINDOW;
        let mut items: Vec<AuditEvent> = Vec::with_capacity(limit);
        loop {
            let page = query
                .list(request.clone())
                .await
                .map_err(|_| ApiError::service_unavailable("audit query"))?;
            let end = page.items.len() < usize::from(QUERY_WINDOW);
            for event in page.items {
                if self.audit(&event).await? {
                    if items.len() == limit {
                        let next_cursor = items.last().map(cursor);
                        return Ok(AuditPage { items, next_cursor });
                    }
                    items.push(event);
                }
            }
            if end || page.next_cursor.is_none() {
                return Ok(AuditPage {
                    items,
                    next_cursor: None,
                });
            }
            request.cursor = page.next_cursor;
        }
    }

    pub async fn verify_audit(
        &mut self,
        scope: AuditChainScope,
    ) -> Result<AuditChainVerification, ApiError> {
        let query = &self.services.audit_queries;
        if self.contract.is_none() {
            return query
                .verify_chain(scope)
                .await
                .map_err(|_| ApiError::service_unavailable("audit verification"));
        }
        if !self.can_read_all_managed_sources().await? {
            return Err(chain_permission());
        }
        let mut visible = HashSet::new();
        let mut request = AuditQueryRequest {
            tenant_id: self.tenant_id,
            limit: QUERY_WINDOW,
            ..Default::default()
        };
        loop {
            let page = query
                .list(request.clone())
                .await
                .map_err(|_| ApiError::service_unavailable("audit query"))?;
            let end = page.items.len() < usize::from(QUERY_WINDOW);
            for event in page.items {
                if !self.audit(&event).await? {
                    return Err(chain_permission());
                }
                visible.insert(event.id());
            }
            if end || page.next_cursor.is_none() {
                break;
            }
            request.cursor = page.next_cursor;
        }
        query
            .verify_visible_chain(scope, &visible)
            .await
            .map_err(|error| match error {
                AuditError::ScopeDenied => chain_permission(),
                _ => ApiError::service_unavailable("audit verification"),
            })
    }

    pub async fn findings(
        &mut self,
        status: Option<FindingStatus>,
        limit: Option<u16>,
    ) -> Result<(Vec<IntegrityFinding>, u64), ApiError> {
        let query = &self.services.integrity_queries;
        let unavailable = |_| ApiError::service_unavailable("integrity query");
        if self.contract.is_none() {
            return match limit {
                Some(limit) => query
                    .list_findings(self.tenant_id, status, limit)
                    .await
                    .map(|rows| (rows, 0))
                    .map_err(unavailable),
                None => query
                    .count_unresolved(self.tenant_id)
                    .await
                    .map(|count| (Vec::new(), count))
                    .map_err(unavailable),
            };
        }
        let limit = limit.map(|value| usize::from(value.clamp(1, QUERY_WINDOW)));
        let mut items = Vec::with_capacity(limit.unwrap_or_default());
        let mut count = 0_u64;
        let mut before = None;
        loop {
            let page = query
                .finding_window(
                    self.tenant_id,
                    status,
                    limit.is_none(),
                    before,
                    QUERY_WINDOW,
                )
                .await
                .map_err(unavailable)?;
            let end = page.len() < usize::from(QUERY_WINDOW);
            before = page
                .last()
                .map(|finding| (finding.last_detected_at(), finding.id()));
            for finding in page {
                if self
                    .resource(finding.resource_type(), finding.resource_id())
                    .await?
                {
                    count = count.saturating_add(1);
                    if let Some(limit) = limit {
                        items.push(finding);
                        if items.len() == limit {
                            return Ok((items, count));
                        }
                    }
                }
            }
            if end {
                return Ok((items, count));
            }
        }
    }
}

fn cursor(event: &AuditEvent) -> AuditCursor {
    AuditCursor {
        version: 1,
        stream_sequence: event.stream_sequence(),
        occurred_at: event.occurred_at(),
        id: event.id(),
    }
}

fn chain_permission() -> ApiError {
    ApiError::from(shared_kernel::error::AppError::Forbidden(
        "audit verification requires access to the entire chain".to_owned(),
    ))
}
