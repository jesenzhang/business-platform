$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'check-plan-0018-fitness.ps1')

function Assert-Rejected([scriptblock]$action, [string]$message) {
    try { & $action } catch {
        if ($_.Exception.Message -like "*$message*") { return }
        throw
    }
    throw "Expected fitness failure: $message"
}

$lock = @'
[[package]]
name = "sqlx"
version = "0.9.1"

[[package]]
name = "sqlx-core"
version = "0.9.1"
'@
$metadata = @{ packages = @(@{ dependencies = @(
    @{ name = 'sqlx'; req = '=0.9.1' }
    @{ name = 'sqlx-core'; req = '=0.9.1' }
) }) }
Assert-Plan0018SqlxVersions $lock $metadata
Assert-Rejected {
    Assert-Plan0018SqlxVersions ($lock.Replace('name = "sqlx-core"', 'name = "sqlx"')) $metadata
} 'exactly one sqlx version'
$differentVersion = $lock -replace '(?s)(name = "sqlx-core"\s+version = ")[^"]+', '${1}0.9.2'
Assert-Rejected { Assert-Plan0018SqlxVersions $differentVersion $metadata } 'sqlx and sqlx-core versions'
$metadata.packages[0].dependencies[1].req = '^0.9.1'
Assert-Rejected { Assert-Plan0018SqlxVersions $lock $metadata } 'declarations must pin'

$sql = @'
const COLUMNS: &str = "id";
fn commit() {
    // SQL-SAFE: the column constant defines the projection and the resource ID is bound.
    let sql = format!(
        "SELECT {COLUMNS} FROM fixtures WHERE id = $1"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id);
}
'@
Assert-Plan0018SqlBoundary $sql 'fixtures.rs'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($sql.Replace('SQL-SAFE:', 'NOTE:')) 'fixtures.rs'
} 'missing adjacent SQL-SAFE rationale'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($sql.Replace('    sqlx::query', "`n    validate();`n    sqlx::query")) 'fixtures.rs'
} 'missing adjacent SQL-SAFE rationale'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($sql.Replace('{COLUMNS}', '{request_value}')) 'fixtures.rs'
} 'unproven format input'
$mutableSql = @'
const COLUMNS: &str = "id";
fn commit() {
    let mut sql = format!("SELECT {COLUMNS} FROM fixtures WHERE id = $1");
    // SQL-SAFE: the column constant defines the projection and the resource ID is bound.
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id);
}
'@
Assert-Plan0018SqlBoundary $mutableSql 'fixtures.rs'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($mutableSql.Replace('{COLUMNS}', '{request_value}')) 'fixtures.rs'
} 'unproven format input'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($sql.Replace('let sql', 'let mut sql').Replace('{COLUMNS}', '{request_value}')) 'fixtures.rs'
} 'unproven format input'
$typedSql = $mutableSql.Replace('let mut sql =', 'let mut sql: std::string::String =')
Assert-Plan0018SqlBoundary $typedSql 'fixtures.rs'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($typedSql.Replace('{COLUMNS}', '{request_value}')) 'fixtures.rs'
} 'unproven format input'
$typedSetup = $sql.Replace('let sql =', "let sql: `n        String =")
Assert-Plan0018SqlBoundary $typedSetup 'fixtures.rs'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($typedSetup.Replace('{COLUMNS}', '{request_value}')) 'fixtures.rs'
} 'unproven format input'
Assert-Rejected {
    Assert-Plan0018SqlBoundary ($typedSql.Replace('"SELECT {COLUMNS} FROM fixtures WHERE id = $1"', 'concat!("SELECT ", "{request_value}")')) 'fixtures.rs'
} 'unproven format input'
Assert-Rejected {
    Assert-Plan0018SqlBoundary 'sqlx::query_as::<_, Row>(&format!("SELECT {request_value}"));' 'fixtures.rs'
} 'inline format! reaches SQL'
$unproven = @'
// SQL-SAFE: false claim of local literal shape.
sqlx::query(sqlx::AssertSqlSafe(format!("SELECT {request_value}")));
'@
Assert-Rejected { Assert-Plan0018SqlBoundary $unproven 'fixtures.rs' } 'unproven format input'

$processing = 'crates/document-processing-sqlite/src/lib.rs'
$singleWriter = @'
async fn run_migrations() {
    if applied < 1 {
        let mut transaction = pool.begin().await?;
    }
}
async fn update() {
    let transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
}
'@
Assert-Plan0018SqliteWrites $singleWriter $processing
Assert-Rejected {
    Assert-Plan0018SqliteWrites ($singleWriter.Replace('pool.begin_with("BEGIN IMMEDIATE")', 'pool.begin()')) $processing
} 'explicit BEGIN IMMEDIATE required'
Assert-Rejected {
    Assert-Plan0018SqliteWrites ($singleWriter.Replace('pool.begin_with("BEGIN IMMEDIATE")', 'sqlx::query("BEGIN DEFERRED")')) $processing
} 'explicit BEGIN IMMEDIATE required'
Assert-Rejected {
    Assert-Plan0018SqliteWrites ($singleWriter.Replace('pool.begin_with("BEGIN IMMEDIATE")', 'sqlx::query(r"BEGIN DEFERRED")')) $processing
} 'explicit BEGIN IMMEDIATE required'
Assert-Rejected {
    Assert-Plan0018SqliteWrites ($singleWriter.Replace('pool.begin_with("BEGIN IMMEDIATE")', 'sqlx::raw_sql(r##"BEGIN DEFERRED TRANSACTION;"##)')) $processing
} 'explicit BEGIN IMMEDIATE required'
Assert-Plan0018SqliteWrites ($singleWriter.Replace('pool.begin_with("BEGIN IMMEDIATE")', 'sqlx::query(r#"BEGIN IMMEDIATE"#)')) $processing
Assert-Rejected {
    Assert-Plan0018SqliteWrites ($singleWriter.Replace('pool.begin_with("BEGIN IMMEDIATE")', "pool.`n       begin()")) $processing
} 'explicit BEGIN IMMEDIATE required'
Assert-Rejected {
    Assert-Plan0018SqliteWrites ($singleWriter.Replace('pool.begin().await?;', "pool.begin().await?;`n        let mut transaction = pool.begin().await?;")) $processing
} 'explicit BEGIN IMMEDIATE required'
Write-Output 'PLAN-0018 fitness fixtures: PASS'
