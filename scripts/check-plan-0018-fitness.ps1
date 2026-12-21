function Assert-Plan0018SqlxVersions([string]$lock, $metadata) {
    $names = @('sqlx', 'sqlx-core')
    $pin = $null
    foreach ($name in $names) {
        $resolved = [regex]::Matches($lock, '(?m)^name = "' + $name + '"\r?\nversion = "([^"]+)"')
        if ($resolved.Count -ne 1) {
            throw "PLAN-0018 dependency parity: Cargo.lock must contain exactly one $name version"
        }
        $version = $resolved[0].Groups[1].Value
        if ($null -ne $pin -and $version -cne $pin) {
            throw "PLAN-0018 dependency parity: sqlx and sqlx-core versions differ ($pin / $version)"
        }
        $pin = $version
        $declarations = @($metadata.packages.dependencies | Where-Object { $_.name -ceq $name })
        if (!$declarations.Count -or @($declarations | Where-Object { $_.req -cne "=$version" }).Count) {
            throw "PLAN-0018 dependency parity: workspace $name declarations must pin =$version"
        }
    }
}

function Get-Plan0018RustCode([string]$source, [switch]$maskStrings) {
    # Match strings first so SQL strings containing comment delimiters are preserved.
    $tokens = '(?s)r(?<hash>#*)".*?"\k<hash>|"(?:\\.|[^"\\])*"|(?<comment>//[^\r\n]*|/\*.*?\*/)'
    return [regex]::Replace($source, $tokens, {
        param($token)
        if ($maskStrings -or $token.Groups['comment'].Success) { return $token.Value -replace '[^\r\n]', ' ' }
        return $token.Value
    })
}

function Get-Plan0018Location([string]$source, [string]$path, [int]$offset) {
    return "${path}:$([regex]::Matches($source.Substring(0, $offset), '\n').Count + 1)"
}

function Assert-Plan0018SqlBoundary([string]$source, [string]$path) {
    $code = Get-Plan0018RustCode $source
    $sqlCall = '\b(?:sqlx\s*::\s*)?(?:query(?:_as|_scalar)?(?:_with)?|raw_sql)\s*(?:::\s*<[^;()]+?>\s*)?\('
    $lexicalCode = Get-Plan0018RustCode $source -MaskStrings
    $directFormat = [regex]::Match($lexicalCode, $sqlCall + '\s*&?\s*\(*\s*format\s*!')
    if ($directFormat.Success) {
        $location = Get-Plan0018Location $source $path $directFormat.Index
        throw "PLAN-0018 SQL boundary: inline format! reaches SQL without an audited boundary at $location"
    }

    foreach ($wrapper in [regex]::Matches($lexicalCode, '\bAssertSqlSafe\b')) {
        $end = $wrapper.Index + $wrapper.Length
        $location = Get-Plan0018Location $source $path $wrapper.Index
        if ($code.Substring($end) -cnotmatch '^\s*\(') {
            throw "PLAN-0018 SQL boundary: use AssertSqlSafe directly with a local rationale at $location"
        }
        $before = $source.Substring(0, $wrapper.Index)
        $codeBefore = $code.Substring(0, $wrapper.Index)
        $functions = [regex]::Matches($codeBefore, '(?m)^[ \t]*(?:pub[ \t]+)?(?:async[ \t]+)?fn[ \t]+\w+')
        $functionStart = if ($functions.Count) { $functions[$functions.Count - 1].Index } else { 0 }
        $localCode = $codeBefore.Substring($functionStart)
        $inputExpression = [regex]::Match($code.Substring($end), '^\s*\(\s*(\w+)(?:\.as_str\(\))?\s*\)')
        # Some adapters build a literal-format SQL binding immediately below the rationale.
        # Allow only that single construction, or a line break after the query assignment.
        $setup = ''
        $binding = 'let\s+(?:mut\s+)?'
        $initializer = '\b(?:\s*:[^=;]+?)?\s*=\s*'
        if ($inputExpression.Success) {
            $name = [regex]::Escape($inputExpression.Groups[1].Value)
            $setup = '(?:[ \t]*' + $binding + $name + $initializer + 'format!\s*\([^;]+\);\r?\n)?'
        }
        $rationale = '(?m)^[ \t]*// SQL-SAFE:[ \t]+(?<reason>\S[^\r\n]*\r?\n(?:[ \t]*//[^\r\n]*\r?\n)*)'
        $assignment = '(?:[ \t]*' + $binding + '\w+\b(?:[ \t]*:[^=;\r\n]+?)?[ \t]*=[ \t]*\r?\n)?'
        $annotation = [regex]::Match($before, $rationale + $setup + $assignment + '[^\r\n]*\z')
        if (!$annotation.Success -or
            $code.Substring($annotation.Index, $annotation.Value.IndexOf('SQL-SAFE:') + 9).Contains('SQL-SAFE:') -or
            $annotation.Groups['reason'].Value -notmatch '(?:constant|literal|hardcoded|placeholder|whitelist|常量|字面量|白名单|硬编码|占位符)') {
            throw "PLAN-0018 SQL boundary: missing adjacent SQL-SAFE rationale at $location"
        }

        # Inspect inline or simple local format! expressions. Complex audited constructors
        # (multiple constant fragments or bounded placeholder lists) also require source review.
        $formatStart = '(?:\(\s*)*(?:(?:std|alloc)\s*::\s*)?format\s*!\s*[({\[]'
        $formatLiteral = $formatStart + '\s*(?:(?s:r(?<hash>#*)"(?<text>.*?)"\k<hash>)|"(?<text>(?:\\.|[^"\\])*)")(?<args>[^;)\]}]*)'
        $expression = $code.Substring($end) -creplace '^\s*\(\s*', ''
        if ($inputExpression.Success) {
            $let = '(?m)^[ \t]*' + $binding + $name + $initializer
            $localLexical = $lexicalCode.Substring($functionStart, $localCode.Length)
            $definitions = [regex]::Matches($localLexical, $let)
            if ($definitions.Count) {
                $definition = $definitions[$definitions.Count - 1]
                $expression = $localCode.Substring($definition.Index + $definition.Length).TrimStart()
            }
        }
        $literal = [regex]::Match($expression, '^' + $formatLiteral)
        if (!$literal.Success) {
            if ($expression -cmatch ('^' + $formatStart)) {
                throw "PLAN-0018 SQL boundary: unproven format input at $location; use a directly inspectable literal format string"
            }
            continue
        }
        $placeholders = @([regex]::Matches($literal.Groups['text'].Value, '(?<!\{)\{([^{}]*)\}(?!\})') |
            ForEach-Object { $_.Groups[1].Value })
        $unproven = @($placeholders | Where-Object {
            $_ -cnotmatch '^[A-Z][A-Z_0-9]*$' -or
                $code -cnotmatch ('(?m)^[ \t]*(?:pub[ \t]+)?const[ \t]+' + [regex]::Escape($_) + '\s*:\s*&(?:''static\s+)?str\b')
        })
        if (!$unproven.Count -and $literal.Groups['args'].Value.Trim() -in @('', ',')) { continue }

        # The listed constructors are the reviewed lower-case shapes in the PLAN-0018
        # inventory. Match the actual literal, the file, and the local input construction.
        $template = $literal.Groups['text'].Value
        $approved = switch -Regex ($path) {
            '^apps/migration/src/main\.rs$' {
                $template -ceq 'SELECT COALESCE(MAX(version), 0) FROM {ledger}' -and
                    $localCode -cmatch 'for \(label, ledger\) in \[(?:\s*\("\w+", "\w+"\),)+\s*\]'
            }
            '^apps/plan-0009-rehearsal/src/stage3\.rs$' {
                $template -ceq 'SELECT COUNT(*) FROM {table}' -and
                    [regex]::Matches($code, '\bcount_rows\b').Count -eq 3 -and
                    $code -cmatch 'count_rows\(&pool, "plan_0009_mapping_records"\)' -and
                    $code -cmatch 'for table in \[(?:\s*"\w+",)+\s*\] \{\s*formal_rows\.insert\(table\.to_string\(\), count_rows\(&pool, table\)\.await\?\);'
            }
            '^crates/document-sqlite/tests/concurrency\.rs$' {
                $template -ceq 'SELECT COUNT(*) FROM {table}' -and
                    $localCode -cmatch 'for table in \[(?:\s*"\w+",)+\s*\]'
            }
            '^crates/document-processing-sqlite/src/lib\.rs$' {
                $template -cmatch '^ALTER TABLE (?:audit_events|data_integrity_findings) ADD COLUMN \{name\} \{definition\}$' -and
                    $localCode -cmatch '(?s)let additions = \[(?:\s*\("\w+", "[^"]+"\),)+\s*\];\s*for \(name, definition\) in additions'
            }
            '^crates/policy-(?:postgres|sqlite)/src/lib\.rs$' {
                $template -ceq 'SELECT COUNT(*) FROM permission_definitions WHERE stable_key IN ({})' -and
                    $localCode -cmatch '(?s)if command\.permission_keys\.len\(\) > MAX_ROLE_PERMISSIONS \{.*?let placeholders: Vec<String> = \(1\.\.=sorted\.len\(\)\)\s*\.map\(\|index\| format!\("[?$]\{index\}"\)\)\s*\.collect\(\);' -and
                    $localCode -cmatch 'placeholders\.join\(","\)'
            }
            default { $false }
        }
        if (!$approved) {
            throw "PLAN-0018 SQL boundary: unproven format input at $location; bind values or use a static SQL fragment"
        }
    }
}

function Assert-Plan0018SqliteWrites([string]$source, [string]$path) {
    $code = Get-Plan0018RustCode $source
    $legacyMigrations = [System.Collections.Generic.HashSet[string]]::new()
    $lexicalCode = Get-Plan0018RustCode $source -MaskStrings
    $sqlCall = '\b(?:query(?:_as|_scalar)?(?:_with)?|raw_sql)\s*(?:::\s*<[^;()]+?>\s*)?\('
    $manualBegin = '^\s*(?<raw>r(?<hash>#*))?"\s*BEGIN(?:\s+(?:DEFERRED|EXCLUSIVE))?(?:\s+TRANSACTION)?\s*(?:;|"(?(raw)\k<hash>))'
    foreach ($call in [regex]::Matches($lexicalCode, $sqlCall)) {
        if ($code.Substring($call.Index + $call.Length) -match $manualBegin) {
            $location = Get-Plan0018Location $source $path $call.Index
            throw "PLAN-0018 SQLite write mode: explicit BEGIN IMMEDIATE required at $location"
        }
    }

    foreach ($transaction in [regex]::Matches($lexicalCode, '(?:\.|::)\s*begin(?:_with)?\s*\(')) {
        $before = $code.Substring(0, $transaction.Index)
        $declarations = [regex]::Matches($before, '(?m)^[ \t]*(?:pub[ \t]+)?(?:async[ \t]+)?fn[ \t]+(\w+)\b')
        $owner = if ($declarations.Count) { $declarations[$declarations.Count - 1] } else { $null }
        $call = $code.Substring($transaction.Index)

        if ($call -cmatch '^\.\s*begin_with\(\s*"BEGIN IMMEDIATE"\s*\)') { continue }
        if ($null -ne $owner -and $owner.Groups[1].Value -ceq 'begin_immediate' -and
            $before.EndsWith('SqliteTransactionManager', [StringComparison]::Ordinal) -and
            $call -cmatch '^::begin\(\s*&mut connection,\s*Some\(SqlStr::from_static\("BEGIN IMMEDIATE"\)\),\s*\)') { continue }

        # The only historical deferred transactions are the eight startup catalog upgrades.
        if ($path -ceq 'crates/document-processing-sqlite/src/lib.rs' -and
            $null -ne $owner -and $owner.Groups[1].Value -ceq 'run_migrations' -and
            $call -cmatch '^\.begin\(\)\.await\?;' -and
            $before.Substring($owner.Index) -cmatch '(?ms)^ {4}(?:\} else )?if applied < ([1-8]) \{\r?\n(?:(?!^ {4}\}).)*^ {8}let mut transaction = pool\z' -and
            $legacyMigrations.Add($Matches[1])) { continue }

        $location = Get-Plan0018Location $source $path $transaction.Index
        throw "PLAN-0018 SQLite write mode: explicit BEGIN IMMEDIATE required at $location"
    }
}
function Invoke-Plan0018Fitness([string]$repositoryRoot, $metadata) {
    Assert-Plan0018SqlxVersions (Get-Content -Raw -LiteralPath (Join-Path $repositoryRoot 'Cargo.lock')) $metadata
    Write-Output 'PLAN-0018 dependency parity: PASS'
    foreach ($directory in @('apps', 'crates')) {
        $sourceRoot = Join-Path $repositoryRoot $directory
        foreach ($file in Get-ChildItem -LiteralPath $sourceRoot -Recurse -File -Filter '*.rs') {
            $path = [IO.Path]::GetRelativePath($repositoryRoot, $file.FullName).Replace('\', '/')
            $source = Get-Content -Raw -LiteralPath $file.FullName
            Assert-Plan0018SqlBoundary $source $path
            if ($path.StartsWith('crates/document-processing-sqlite/src/', [StringComparison]::Ordinal)) {
                Assert-Plan0018SqliteWrites $source $path
            }
        }
    }
    Write-Output 'PLAN-0018 adjacent SQL-SAFE rationale and format boundary: PASS'
    Write-Output 'PLAN-0018 SQLite write mode: PASS'
}
