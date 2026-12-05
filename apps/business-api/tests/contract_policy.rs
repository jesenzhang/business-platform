use std::sync::Arc;

use business_api::{
    contract_policy::ContractPolicy,
    platform_authorization::{IdentitySubjectStatusBridge, OrganizationScopeBridge},
};
use chrono::{Duration, Utc};
use contract::application::{ActionKind, Error, Operation, ReplayAccess, RequestIdentity, Target};
use identity::application::TenantAccessChecker;
use policy::{
    application::{
        Authorize, BindRole, BindRoleCommand, CreateRole, CreateRoleCommand, ListPermissions,
        RevokeRoleBinding, RevokeRoleBindingCommand, SetRolePermissions, SetRolePermissionsCommand,
    },
    domain::{ResourceScope, RoleDefinition},
    ports::{OrganizationScopePort, SubjectStatusPort},
};
use policy_postgres::PostgresPolicyStore;
use sqlx::PgPool;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database configured via DATABASE_URL; real infrastructure CI runs it"]
async fn real_postgres_iam_scopes_contracts_before_reads_and_writes(
) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    runtime_migration::MIGRATOR.run(&pool).await?;
    let fixture = insert_fixture(&pool).await?;
    let identity = Arc::new(identity_postgres::PostgresIdentityStore::new(pool.clone()));
    let org = Arc::new(organization_postgres::PostgresOrganizationStore::new(
        pool.clone(),
    ));
    let policy = Arc::new(PostgresPolicyStore::new(pool));
    let org_query = org.query_port();
    let subject: Arc<dyn SubjectStatusPort> = Arc::new(IdentitySubjectStatusBridge::new(Arc::new(
        TenantAccessChecker::new(identity.query_port()),
    )));
    let organization: Arc<dyn OrganizationScopePort> =
        Arc::new(OrganizationScopeBridge::new(Arc::clone(&org_query)));
    let authority = Arc::new(Authorize::new(
        policy.query_port(),
        Arc::clone(&subject),
        Arc::clone(&organization),
    ));

    let permissions = ListPermissions::new(policy.query_port()).execute().await?;
    assert!(permissions.iter().any(|entry| {
        entry.key().as_str() == "contract.sign" && entry.is_active() && !entry.is_reserved()
    }));

    let tenant_id = fixture.request.tenant_id;
    let created = CreateRole::new(policy.command_port(), policy.query_port())
        .execute(CreateRoleCommand {
            tenant_id,
            role_id: None,
            stable_key: "contract-editor".to_owned(),
            display_name: "Contract editor".to_owned(),
            actor_user_id: fixture.admin_id,
            idempotency_key: None,
            reason: None,
        })
        .await?;
    let permission_writer = SetRolePermissions::new(policy.command_port(), policy.query_port());
    let role = set_editor_permissions(&permission_writer, &fixture, &created.role, None).await?;
    let bound = BindRole::new(
        policy.command_port(),
        policy.query_port(),
        subject,
        organization,
    )
    .execute(BindRoleCommand {
        tenant_id,
        binding_id: None,
        user_id: fixture.request.principal_id,
        role_id: role.role_id(),
        scope: ResourceScope::OrganizationUnit {
            org_unit_id: fixture.root,
            include_subtree: true,
        },
        effective_at: Utc::now(),
        expires_at: None,
        actor_user_id: fixture.admin_id,
        idempotency_key: None,
        reason: None,
    })
    .await?;

    let service = ContractPolicy::new(authority, org_query);
    let request = fixture.request;
    let target = Target {
        tenant_id: request.tenant_id,
        organization_unit_id: fixture.child,
        contract_id: Uuid::now_v7(),
    };

    check_editor_scope(&service, &fixture, target).await?;

    set_editor_permissions(&permission_writer, &fixture, &role, Some("contract.sign")).await?;
    service
        .check(
            &request,
            Operation::Confirm(ActionKind::Sign),
            ReplayAccess::Contract(target),
        )
        .await?;
    RevokeRoleBinding::new(policy.command_port())
        .execute(RevokeRoleBindingCommand {
            tenant_id,
            binding_id: bound.binding.binding_id(),
            expected_version: bound.binding.version().value(),
            actor_user_id: fixture.admin_id,
            idempotency_key: None,
            reason: None,
        })
        .await?;
    assert_eq!(
        service
            .check(&request, Operation::Read, ReplayAccess::Contract(target))
            .await,
        Err(Error::NotFound)
    );
    assert!(service
        .list_scope(&request)
        .await?
        .organization_units
        .is_empty());
    Ok(())
}

async fn check_editor_scope(
    service: &ContractPolicy,
    fixture: &Fixture,
    target: Target,
) -> Result<(), Error> {
    let request = &fixture.request;
    service
        .check(
            request,
            Operation::Create,
            ReplayAccess::Create {
                organization_unit_id: fixture.child,
            },
        )
        .await?;
    service
        .check(request, Operation::Read, ReplayAccess::Contract(target))
        .await?;
    service
        .check(request, Operation::Update, ReplayAccess::Contract(target))
        .await?;
    assert_eq!(
        service
            .check(
                request,
                Operation::Confirm(ActionKind::Sign),
                ReplayAccess::Contract(target)
            )
            .await,
        Err(Error::Forbidden),
    );
    let foreign = Target {
        tenant_id: Uuid::now_v7(),
        ..target
    };
    assert_eq!(
        service
            .check(request, Operation::Read, ReplayAccess::Contract(foreign))
            .await,
        Err(Error::NotFound),
    );
    let scope = service.list_scope(request).await?;
    assert!(!scope.tenant_wide);
    assert!(scope.organization_units.contains(&fixture.root));
    assert!(scope.organization_units.contains(&fixture.child));
    assert!(!scope.organization_units.contains(&fixture.sibling));
    assert_eq!(
        service
            .check(
                request,
                Operation::Read,
                ReplayAccess::Contract(Target {
                    organization_unit_id: fixture.sibling,
                    ..target
                })
            )
            .await,
        Err(Error::NotFound),
    );

    Ok(())
}

async fn set_editor_permissions(
    use_case: &SetRolePermissions,
    fixture: &Fixture,
    role: &RoleDefinition,
    additional_permission: Option<&str>,
) -> Result<RoleDefinition, policy::application::PolicyApplicationError> {
    let permission_keys = [
        "contract.read",
        "contract.create",
        "contract.update",
        "document.read",
    ]
    .into_iter()
    .chain(additional_permission)
    .map(str::to_owned)
    .collect();
    let updated = use_case
        .execute(SetRolePermissionsCommand {
            tenant_id: fixture.request.tenant_id,
            role_id: role.role_id(),
            expected_version: role.version().value(),
            permission_keys,
            actor_user_id: fixture.admin_id,
            idempotency_key: None,
            reason: None,
        })
        .await?;
    Ok(updated.role)
}

struct Fixture {
    request: RequestIdentity,
    admin_id: Uuid,
    root: Uuid,
    child: Uuid,
    sibling: Uuid,
}

async fn insert_fixture(pool: &PgPool) -> Result<Fixture, Box<dyn std::error::Error>> {
    let request = RequestIdentity::new(
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Utc::now() + Duration::minutes(5),
    )?;
    let root = Uuid::now_v7();
    let child = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    let admin_id = Uuid::now_v7();
    let mut transaction = pool.begin().await?;
    for user_id in [request.principal_id, admin_id] {
        sqlx::query(
            "INSERT INTO platform_users (user_id,status,created_at,updated_at)
            VALUES ($1,'active',NOW(),NOW())",
        )
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO tenant_memberships (membership_id,tenant_id,user_id,status,joined_at,source)
            VALUES ($1,$2,$3,'active',NOW(),'admin')",
        )
        .bind(Uuid::now_v7())
        .bind(request.tenant_id)
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
    }
    for (id, parent, kind) in [
        (root, None, "company"),
        (child, Some(root), "department"),
        (sibling, None, "company"),
    ] {
        sqlx::query(
            "INSERT INTO organization_units
            (unit_id,tenant_id,parent_id,unit_type,name,status,created_at,updated_at)
            VALUES ($1,$2,$3,$4,$5,'active',NOW(),NOW())",
        )
        .bind(id)
        .bind(request.tenant_id)
        .bind(parent)
        .bind(kind)
        .bind(id.to_string())
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(Fixture {
        request,
        admin_id,
        root,
        child,
        sibling,
    })
}
