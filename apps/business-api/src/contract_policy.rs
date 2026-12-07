//! Compose Contract permissions from PLAN-0013 Identity, Policy, and Organization.
//! Document/DI proof resolution is provided by the S4 owner gateways.

use std::{collections::BTreeMap, sync::Arc};

use chrono::{DateTime, Utc};
use contract::application::{
    ActionKind, Error, Operation, ReadScope, ReplayAccess, RequestIdentity, Target,
};
use organization::{
    domain::{OrganizationUnit, MAX_UNIT_DEPTH},
    ports::OrganizationQueryPort,
};
use policy::{
    application::{AuthorizationContext, Authorize, ResourceTarget},
    domain::{DecisionReason, ResourceScope},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct ContractPolicy {
    authorize: Arc<Authorize>,
    organization: Arc<dyn OrganizationQueryPort>,
}

#[derive(Clone)]
pub struct ContractServices {
    pub store: contract_persistence::SqlContractStore,
    pub authority: crate::contract_authority::ContractAuthority,
}

impl ContractPolicy {
    pub fn new(authorize: Arc<Authorize>, organization: Arc<dyn OrganizationQueryPort>) -> Self {
        Self {
            authorize,
            organization,
        }
    }

    pub async fn check(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        access: ReplayAccess,
    ) -> Result<(), Error> {
        self.valid_until(request, operation, access)
            .await
            .map(|_| ())
    }

    pub(crate) async fn valid_until(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        access: ReplayAccess,
    ) -> Result<Option<DateTime<Utc>>, Error> {
        let ctx = context(request)?;
        match access {
            ReplayAccess::Create {
                organization_unit_id,
            } => {
                if operation != Operation::Create {
                    return Err(Error::NotFound);
                }
                let org = self
                    .organization
                    .get_unit(request.tenant_id, organization_unit_id)
                    .await
                    .map_err(|_| Error::Unavailable)?
                    .ok_or(Error::NotFound)?;
                if org.tenant_id() != request.tenant_id || !org.is_active() {
                    return Err(Error::NotFound);
                }
                let resource = ResourceTarget {
                    org_unit_id: Some(organization_unit_id),
                    ..ResourceTarget::default()
                };
                self.require(&ctx, "contract.create", &resource, Error::Forbidden)
                    .await
            }
            ReplayAccess::Contract(target) => self.check_contract(&ctx, operation, target).await,
            ReplayAccess::Document {
                target,
                document_id,
                ..
            } => {
                self.document_access_until(&ctx, operation, target, document_id)
                    .await
            }
        }
    }

    pub(crate) async fn check_managed_document(
        &self,
        request: &RequestIdentity,
        operation: Operation,
        target: Target,
        document_id: Uuid,
    ) -> Result<(), Error> {
        self.document_access_until(&context(request)?, operation, target, document_id)
            .await
            .map(|_| ())
    }

    async fn document_access_until(
        &self,
        ctx: &AuthorizationContext,
        operation: Operation,
        target: Target,
        document_id: Uuid,
    ) -> Result<Option<DateTime<Utc>>, Error> {
        let contract = self.check_contract(ctx, operation, target).await?;
        let source = ResourceTarget {
            kind: Some("document".to_owned()),
            resource_id: Some(document_id),
            org_unit_id: Some(target.organization_unit_id),
        };
        let document = self
            .require(ctx, "document.read", &source, Error::NotFound)
            .await?;
        Ok([contract, document].into_iter().flatten().min())
    }

    pub(crate) async fn check_managed_review(
        &self,
        request: &RequestIdentity,
        target: Target,
        document_id: Uuid,
    ) -> Result<(), Error> {
        let ctx = context(request)?;
        self.check_contract(&ctx, Operation::Read, target).await?;
        let contract = ResourceTarget {
            kind: Some("contract".to_owned()),
            resource_id: Some(target.contract_id),
            org_unit_id: Some(target.organization_unit_id),
        };
        let document = ResourceTarget {
            kind: Some("document".to_owned()),
            resource_id: Some(document_id),
            org_unit_id: Some(target.organization_unit_id),
        };
        self.require(&ctx, "document.read", &document, Error::NotFound)
            .await?;
        self.require(&ctx, "contract.review", &contract, Error::Forbidden)
            .await?;
        self.require(&ctx, "document.review", &document, Error::Forbidden)
            .await?;
        Ok(())
    }

    async fn check_contract(
        &self,
        ctx: &AuthorizationContext,
        operation: Operation,
        target: Target,
    ) -> Result<Option<DateTime<Utc>>, Error> {
        if ctx.tenant_id != target.tenant_id || operation == Operation::Create {
            return Err(Error::NotFound);
        }
        let resource = ResourceTarget {
            kind: Some("contract".to_owned()),
            resource_id: Some(target.contract_id),
            org_unit_id: Some(target.organization_unit_id),
        };
        let read_until = self
            .require(ctx, "contract.read", &resource, Error::NotFound)
            .await?;
        let requested = match operation {
            Operation::Read => return Ok(read_until),
            Operation::Link
            | Operation::Update
            | Operation::Prepare(ActionKind::Apply)
            | Operation::Confirm(ActionKind::Apply) => "contract.update",
            Operation::Prepare(ActionKind::Sign) | Operation::Confirm(ActionKind::Sign) => {
                "contract.sign"
            }
            Operation::Create => return Err(Error::NotFound),
        };
        let write_until = self
            .require(ctx, requested, &resource, Error::Forbidden)
            .await?;
        Ok([read_until, write_until].into_iter().flatten().min())
    }

    async fn require(
        &self,
        ctx: &AuthorizationContext,
        key: &str,
        resource: &ResourceTarget,
        denied: Error,
    ) -> Result<Option<DateTime<Utc>>, Error> {
        let decision = self
            .authorize
            .check(ctx, key, Some(resource))
            .await
            .map_err(|_| Error::Unavailable)?;
        if decision.reason == DecisionReason::DenyInternal {
            return Err(Error::Unavailable);
        }
        if decision.allowed {
            Ok(decision.valid_until)
        } else {
            Err(denied)
        }
    }

    /// The returned scope is used in the Contract query before LIMIT or a cursor.
    pub async fn list_scope(&self, request: &RequestIdentity) -> Result<ReadScope, Error> {
        let ctx = context(request)?;
        let grants = self
            .authorize
            .granted_scopes(&ctx, "contract.read", "contract")
            .await
            .map_err(|_| Error::Unavailable)?;
        let mut scope = ReadScope::default();
        let mut subtree_roots = Vec::new();
        for grant in grants {
            match grant {
                ResourceScope::Tenant => scope.tenant_wide = true,
                ResourceScope::ResourceType { kind } if kind == "contract" => {
                    scope.tenant_wide = true;
                }
                ResourceScope::Resource { kind, resource_id } if kind == "contract" => {
                    scope.contracts.insert(resource_id);
                }
                ResourceScope::OrganizationUnit {
                    org_unit_id,
                    include_subtree,
                } => {
                    scope.organization_units.insert(org_unit_id);
                    if include_subtree {
                        subtree_roots.push(org_unit_id);
                    }
                }
                ResourceScope::ResourceType { .. } | ResourceScope::Resource { .. } => (),
            }
        }
        if scope.tenant_wide || subtree_roots.is_empty() {
            return Ok(scope);
        }

        let units = self
            .organization
            .list_units(request.tenant_id)
            .await
            .map_err(|_| Error::Unavailable)?;
        if units
            .iter()
            .any(|unit| unit.tenant_id() != request.tenant_id)
        {
            return Err(Error::Unavailable);
        }
        expand_organization_scope(&mut scope, &units, subtree_roots);
        Ok(scope)
    }

    /// Unfiltered governance summaries require authority over both managed resource types.
    pub(crate) async fn can_read_all_managed_sources(
        &self,
        request: &RequestIdentity,
    ) -> Result<bool, Error> {
        let ctx = context(request)?;
        for (permission, resource_type) in
            [("contract.read", "contract"), ("document.read", "document")]
        {
            let grants = self
                .authorize
                .granted_scopes(&ctx, permission, resource_type)
                .await
                .map_err(|_| Error::Unavailable)?;
            if !grants.iter().any(|scope| match scope {
                ResourceScope::Tenant => true,
                ResourceScope::ResourceType { kind } => kind == resource_type,
                _ => false,
            }) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn expand_organization_scope(
    scope: &mut ReadScope,
    units: &[OrganizationUnit],
    mut subtree_roots: Vec<Uuid>,
) {
    let units: BTreeMap<_, _> = units.iter().map(|unit| (unit.unit_id(), unit)).collect();
    let is_active = |id: &Uuid| units.get(id).is_some_and(|unit| unit.is_active());
    scope.organization_units.retain(is_active);
    subtree_roots.retain(is_active);
    for unit in units.values().filter(|unit| unit.is_active()) {
        if subtree_roots
            .iter()
            .any(|root| inside_subtree(&units, unit.unit_id(), *root))
        {
            scope.organization_units.insert(unit.unit_id());
        }
    }
}

fn inside_subtree(units: &BTreeMap<Uuid, &OrganizationUnit>, unit: Uuid, root: Uuid) -> bool {
    let mut current = unit;
    for _ in 0..MAX_UNIT_DEPTH {
        let Some(parent) = units.get(&current).and_then(|unit| unit.parent_id()) else {
            return false;
        };
        if parent == root {
            return true;
        }
        current = parent;
    }
    false
}

fn context(request: &RequestIdentity) -> Result<AuthorizationContext, Error> {
    if request.credential_expires_at <= Utc::now() {
        return Err(Error::Forbidden);
    }
    Ok(AuthorizationContext::new(
        request.principal_id,
        request.tenant_id,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use organization::domain::{
        OrganizationDomainError, OrganizationUnitStatus, OrganizationUnitType,
        RehydrateOrganizationUnit,
    };

    fn unit(
        id: u128,
        parent: Option<u128>,
        status: OrganizationUnitStatus,
    ) -> Result<OrganizationUnit, OrganizationDomainError> {
        let now = Utc::now();
        OrganizationUnit::rehydrate(RehydrateOrganizationUnit {
            unit_id: Uuid::from_u128(id),
            tenant_id: Uuid::from_u128(100),
            parent_id: parent.map(Uuid::from_u128),
            unit_type: OrganizationUnitType::Department,
            name: "Sales".to_owned(),
            status,
            created_at: now,
            updated_at: now,
            version: 1,
        })
    }

    #[test]
    fn organization_snapshot_revokes_missing_and_disabled_scope_endpoints(
    ) -> Result<(), OrganizationDomainError> {
        use OrganizationUnitStatus::{Active, Disabled};

        let units = [
            unit(1, None, Disabled)?,
            unit(3, None, Active)?,
            unit(4, Some(1), Active)?,
            unit(5, Some(2), Active)?,
            unit(6, Some(3), Disabled)?,
            unit(7, Some(6), Active)?,
            unit(8, None, Active)?,
            unit(9, None, Disabled)?,
        ];
        let mut scope = ReadScope {
            organization_units: [1, 2, 3, 8, 9, 10].map(Uuid::from_u128).into(),
            ..ReadScope::default()
        };
        expand_organization_scope(&mut scope, &units, [1, 2, 3].map(Uuid::from_u128).into());

        assert_eq!(
            scope.organization_units,
            [3, 7, 8].map(Uuid::from_u128).into()
        );
        Ok(())
    }

    #[test]
    fn organization_snapshot_uses_the_same_depth_limit_as_policy(
    ) -> Result<(), OrganizationDomainError> {
        let farthest = (MAX_UNIT_DEPTH as u128) + 1;
        let units = (1..=farthest + 1)
            .map(|id| {
                unit(
                    id,
                    (id > 1).then_some(id - 1),
                    OrganizationUnitStatus::Active,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let root = Uuid::from_u128(1);
        let mut scope = ReadScope {
            organization_units: [root].into(),
            ..ReadScope::default()
        };
        expand_organization_scope(&mut scope, &units, vec![root]);

        assert!(scope
            .organization_units
            .contains(&Uuid::from_u128(farthest)));
        assert!(!scope
            .organization_units
            .contains(&Uuid::from_u128(farthest + 1)));
        Ok(())
    }
}
