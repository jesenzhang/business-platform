import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { createHash, randomUUID } from 'node:crypto'
import { createReadStream } from 'node:fs'
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises'
import { createServer } from 'node:net'
import { cpus, platform, release, tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'

const repo = fileURLToPath(new URL('../', import.meta.url))
const database = process.env.CONTRACT_PERF_DATABASE_URL
assert.ok(database, 'Set CONTRACT_PERF_DATABASE_URL to a dedicated migrated PostgreSQL test database')
const databaseConnection = new URL(database)
assert.ok(['postgres:', 'postgresql:'].includes(databaseConnection.protocol), 'Performance requires PostgreSQL')
const profile = process.env.CONTRACT_PERF_PROFILE ?? 'release'
assert.ok(['debug', 'release'].includes(profile), 'Choose the debug or release Cargo profile')
const target = resolve(repo, process.env.CARGO_TARGET_DIR || 'target', profile)
const work = await mkdtemp(join(tmpdir(), 'business-platform-contract-performance-'))
const storage = join(work, 'objects')
const report = join(work, 'evidence.json')
await mkdir(storage)
console.log(`Contract performance evidence: ${report}`)

const concurrency = 50
const warmups = 50
const samples = 200
const perTenant = 1000
const apiConnections = 24
const workerConcurrency = 8
const environment = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
  !/^(BUSINESS_API__|BUSINESS_WORKER__|CONTRACT_PERF_DATABASE_URL)/i.test(key)))
const children = new Set()
const executable = (name) => join(target, process.platform === 'win32' ? `${name}.exe` : name)
const evidence = {
  runner: { platform: platform(), release: release(), cpu: cpus()[0]?.model, logicalCpus: cpus().length, node: process.version },
  build: { profile, candidate: process.env.CONTRACT_PERF_SHA ?? 'unbound-local-run' },
  database: { backend: 'postgres', version: process.env.CONTRACT_PERF_PG_VERSION ?? 'unrecorded', apiConnections, workerConcurrency },
  dataset: { tenants: 2, contractsPerTenant: perTenant, concurrency, warmups, samples },
  operations: {}, recovery: {},
}

function launch(name, config) {
  const processHandle = spawn(executable(name), [], {
    cwd: repo,
    env: { ...environment, RUST_LOG: 'warn', ...config },
    stdio: ['ignore', 'ignore', 'inherit'],
    windowsHide: true,
  })
  let startupError
  processHandle.on('error', (error) => { startupError = error })
  const stopped = new Promise((resolve) => processHandle.once('close', resolve))
  const child = { processHandle, stopped, failed: () => startupError || processHandle.exitCode !== null || processHandle.signalCode !== null }
  children.add(child)
  void stopped.then(() => children.delete(child))
  return child
}

async function binaryHash(name) {
  const digest = createHash('sha256')
  for await (const chunk of createReadStream(executable(name))) digest.update(chunk)
  return digest.digest('hex')
}

async function stop(child) {
  child.processHandle.kill('SIGKILL')
  await child.stopped
}

async function unusedPort() {
  const server = createServer()
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', resolve)
  })
  const port = server.address().port
  await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()))
  return port
}

async function until(label, timeout, check) {
  const deadline = performance.now() + timeout
  while (performance.now() < deadline) {
    const result = await check()
    if (result) return result
    await delay(200)
  }
  throw new Error(`${label} exceeded ${timeout} ms`)
}

async function launchTenant() {
  const tenant = { port: await unusedPort(), id: randomUUID(), user: randomUUID(), token: randomUUID() }
  tenant.url = `http://127.0.0.1:${tenant.port}`
  await startTenant(tenant)
  const role = await request(tenant, 'POST', '/admin/roles', {
    stable_key: 'contract-performance', display_name: 'Contract performance',
    permission_keys: ['contract.read', 'contract.create', 'contract.update', 'contract.review', 'document.read', 'document.review'],
  })
  await request(tenant, 'POST', '/admin/role-bindings', { user_id: tenant.user, role_id: role.role_id, scope: { scope: 'tenant' } })
  tenant.organization = (await request(tenant, 'POST', '/admin/organization-units', {
    unit_type: 'company', name: 'Contract performance company',
  })).unit_id
  return tenant
}

async function startTenant(tenant) {
  tenant.child = launch('business-api', {
    BUSINESS_API__ENV: 'development',
    BUSINESS_API__SERVER__HOST: '127.0.0.1',
    BUSINESS_API__SERVER__PORT: String(tenant.port),
    BUSINESS_API__DATABASE__BACKEND: 'postgres',
    BUSINESS_API__DATABASE__URL: database,
    BUSINESS_API__DATABASE__MAX_CONNECTIONS: String(apiConnections),
    BUSINESS_API__DATABASE__MIN_CONNECTIONS: '1',
    BUSINESS_API__STORAGE__BACKEND: 'local',
    BUSINESS_API__STORAGE__LOCAL_PATH: storage,
    BUSINESS_API__AUTH__DEV_AUTH_ENABLED: 'true',
    BUSINESS_API__AUTH__DEV_SECRET: tenant.token,
    BUSINESS_API__AUTH__DEV_TENANT_ID: tenant.id,
    BUSINESS_API__AUTH__DEV_USER_ID: tenant.user,
    BUSINESS_API__AUTH__DEV_SUBJECT: `contract-performance-${tenant.user}`,
  })
  await until('Business API readiness', 60_000, async () => {
    if (tenant.child.failed()) throw new Error('Contract performance API exited during startup')
    const response = await fetch(`${tenant.url}/health/ready`, { signal: AbortSignal.timeout(1000) }).catch(() => null)
    return response?.ok && (await response.json()).status === 'ready'
  })
}

async function request(tenant, method, path, body, key = randomUUID()) {
  const headers = { Authorization: `Bearer ${tenant.token}`, 'X-Request-ID': randomUUID() }
  if (body !== undefined) headers['Idempotency-Key'] = key
  if (body !== undefined && !(body instanceof FormData)) headers['Content-Type'] = 'application/json'
  const response = await fetch(`${tenant.url}/api/v1${path}`, {
    method, headers, signal: AbortSignal.timeout(35_000),
    body: body instanceof FormData ? body : JSON.stringify(body),
  })
  const parsed = await response.json()
  if (!response.ok || parsed.success !== true) {
    throw new Error(`${method} ${path.replace(/[0-9a-f]{8}-[0-9a-f-]{27,}/gi, '{id}')}: ${response.status} ${parsed.code ?? 'error'}`)
  }
  return parsed.data
}

async function parallel(items, limit, operation) {
  let index = 0
  const outcomes = new Array(items.length)
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (index < items.length) {
      const slot = index++
      try {
        outcomes[slot] = { result: await operation(items[slot], slot) }
      } catch (error) {
        outcomes[slot] = { error: error.message }
      }
    }
  }))
  return outcomes
}

async function fixtures() {
  const descriptions = [
    ['txt-valid.txt', 'text/plain', '63dff8e54935690dbafc3c800b1b61a67eed9d8f9b363ca88120c9f92159e870', 'Facility Inspection Agreement', 'CNY', '1200.50', '2027-01-05', '2027-06-30'],
    ['markdown-valid.md', 'text/markdown', '5f65911e0ae3378a9aceeac59fd7b2cb79d1b9aa85edbc6397262199b9c29f8e', 'Equipment Lease Agreement', 'USD', '2400.00', '2027-03-01', '2028-02-29'],
    ['json-valid.json', 'application/json', '6f569e71f8c01b16f93fb44b002d1bb851520c4960acce4163941927abd5690f', 'Maintenance Services Agreement', 'EUR', '700.25', '2027-05-01', '2027-05-31'],
  ]
  return Promise.all(descriptions.map(async ([name, type, sha, title, currency, value, effective_on, expires_on]) => {
    const bytes = Buffer.from((await readFile(join(repo, 'docs/plans/current/contract-v1-fixtures', name), 'utf8')).replaceAll('\r\n', '\n'))
    assert.equal(createHash('sha256').update(bytes).digest('hex'), sha)
    return { name, type, bytes, fields: { title, amount: { currency, value }, effective_on, expires_on } }
  }))
}

function successes(outcomes, label) {
  const errors = outcomes.flatMap(({ error }) => error ? [error] : [])
  if (errors.length) throw new Error(`${label}: ${errors.length}/${outcomes.length} failed, first failure: ${errors[0]}`)
  return outcomes.map(({ result }) => result)
}

async function prepareSource(contract) {
  const { tenant, id, fixture } = contract
  const path = `/contracts/${id}`
  const form = new FormData()
  form.append('file', new Blob([fixture.bytes], { type: fixture.type }), fixture.name)
  const source = await request(tenant, 'POST', `${path}/documents/upload`, form)
  const linked = await request(tenant, 'POST', `${path}/document-link`, { ...source, expected_version: 1 })
  const job = await request(tenant, 'POST', `/documents/${source.document_id}/processing-jobs`, { content_revision: source.content_revision })
  return { ...contract, path, jobPath: `/processing-jobs/${job.job_id}`, jobId: job.job_id, version: linked.aggregate_version }
}

function launchWorker(overrides = {}) {
  return launch('business-worker', {
    BUSINESS_WORKER__ENV: 'development',
    BUSINESS_WORKER__DATABASE__BACKEND: 'postgres',
    BUSINESS_WORKER__DATABASE__URL: database,
    BUSINESS_WORKER__STORAGE__BACKEND: 'local',
    BUSINESS_WORKER__STORAGE__BASE_DIR: storage,
    BUSINESS_WORKER__CONCURRENCY: String(workerConcurrency),
    BUSINESS_WORKER__AI_MODE: 'inline',
    BUSINESS_WORKER__POLL_INTERVAL_MILLIS: '50',
    ...overrides,
  })
}

async function waitForCandidate(contract, worker, timeout = 180_000) {
  const { tenant, jobPath } = contract
  return until('Durable extraction', timeout, async () => {
    if (worker.failed()) throw new Error('Business worker exited')
    const job = await request(tenant, 'GET', jobPath)
    if (['failed', 'cancelled', 'rejected'].includes(job.status)) throw new Error(`Extraction terminal status ${job.status}`)
    if (job.status !== 'waiting_for_review') return null
    return request(tenant, 'GET', `${jobPath}/candidate`)
  })
}

async function reviewedCandidate(contract, worker) {
  const candidate = await waitForCandidate(contract, worker)
  await request(contract.tenant, 'POST', `${contract.jobPath}/review`, { candidate_version: candidate.version, decision: 'accepted' })
  return { ...contract, candidate }
}

async function prepareApply(contract) {
  const { tenant, jobId, candidate, version } = contract
  const collection = `${contract.path}/candidate-applications`
  const prepared = await request(tenant, 'POST', collection, {
    job_id: jobId, candidate_id: candidate.candidate_id, candidate_version: candidate.version,
    selected_fields: ['title'], expected_version: version,
  })
  const path = `${collection}/${prepared.preparation_id}`
  const { expected_version, confirmation_nonce, preview_digest } = await request(tenant, 'GET', path)
  return { tenant, path: `${path}/confirm`, body: { expected_version, confirmation_nonce, preview_digest }, key: randomUUID() }
}

async function measure(name, items, operation, threshold) {
  async function run(sampleItems) {
    return parallel(sampleItems, concurrency, async (item) => {
      const start = performance.now()
      try {
        await operation(item)
        return { milliseconds: performance.now() - start }
      } catch (error) {
        return { milliseconds: performance.now() - start, error: error.message }
      }
    })
  }
  const warmup = (await run(items.slice(0, warmups))).map(({ result }) => result)
  const results = (await run(items.slice(warmups, warmups + samples))).map(({ result }) => result)
  const sorted = results.map(({ milliseconds }) => milliseconds).sort((a, b) => a - b)
  const p95 = sorted[Math.ceil(0.95 * sorted.length) - 1]
  const failures = [...warmup, ...results].filter(({ error }) => error).length
  evidence.operations[name] = { p95, threshold, failures, pass: failures === 0 && p95 <= threshold, warmup, results }
  console.log(`${name}: p95 ${p95.toFixed(2)} ms, ${failures} failed, limit ${threshold} ms`)
}

async function verifyTenantList(tenant, contracts) {
  const remaining = new Map(contracts.map(({ id, fixture, index }) => [id, {
    title: fixture.fields.title,
    versionNo: index < samples + warmups ? 2 : 1,
  }]))
  let cursor
  do {
    const query = new URLSearchParams({ page_size: '100' })
    if (cursor) query.set('cursor', cursor)
    const page = await request(tenant, 'GET', `/contracts?${query}`)
    for (const item of page.items) {
      const expected = remaining.get(item.contract_id)
      assert.ok(expected, 'List contains an unexpected or repeated contract after restart')
      assert.equal(item.version_no, expected.versionNo)
      assert.equal(item.title, expected.title)
      remaining.delete(item.contract_id)
    }
    cursor = page.next_cursor
    if (cursor) assert.ok(page.items.length > 0, 'Cursor did not advance the recovered list')
  } while (cursor)
  assert.equal(remaining.size, 0, 'List omitted committed contracts after restart')
}

async function verifyRecoveredHistory({ tenant, id, fixture, index }) {
  const path = `/contracts/${id}`
  const applied = index < samples + warmups
  const expected = [
    { version_no: 1, fields: applied ? { ...fixture.fields, title: `Draft ${fixture.fields.title}` } : fixture.fields },
  ]
  if (applied) expected.unshift({ version_no: 2, fields: fixture.fields })
  const detail = await request(tenant, 'GET', path)
  assert.equal(detail.contract_id, id)
  assert.equal(detail.version_no, expected[0].version_no)
  assert.deepEqual(detail.fields, expected[0].fields)
  const history = await request(tenant, 'GET', `${path}/versions`)
  assert.ok(!history.next_cursor, 'Unexpected extra versions after restart')
  assert.deepEqual(history.items.map(({ version_no, fields }) => ({ version_no, fields })), expected)
}

async function recoverApi(tenants, contracts, reviewed, preparations) {
  const probes = await Promise.all(tenants.map(async (tenant) => {
    const index = reviewed.findIndex((contract) => contract.tenant === tenant)
    const committed = reviewed[index]
    const before = await request(tenant, 'GET', committed.path)
    assert.equal(before.fields.title, committed.fixture.fields.title)
    return { tenant, path: committed.path, before, replay: preparations[index] }
  }))
  const start = performance.now()
  await Promise.all(tenants.map((tenant) => stop(tenant.child)))
  await Promise.all(probes.map(async ({ tenant, path, before, replay }) => {
    await startTenant(tenant)
    assert.deepEqual(await request(tenant, 'GET', path), before)
    assert.equal((await request(tenant, 'POST', replay.path, replay.body, replay.key)).version_no, 2)
  }))
  const milliseconds = performance.now() - start
  evidence.recovery.api = { milliseconds, threshold: 60_000, restartedApis: tenants.length, idemReplay: true }
  await Promise.all(tenants.map((tenant) => verifyTenantList(tenant, contracts.filter((contract) => contract.tenant === tenant))))
  successes(await parallel(contracts, concurrency, verifyRecoveredHistory), 'Verify committed detail and history after restart')
  evidence.recovery.api.verifiedContracts = contracts.length
  evidence.recovery.api.verifiedVersions = contracts.length + reviewed.length
  evidence.recovery.api.readsWithWorkerStopped = true
  assert.ok(milliseconds <= 60_000, 'API recovery exceeded 60 seconds')
}

async function recoverWorker(contract) {
  const source = await prepareSource(contract)
  const lease = { BUSINESS_WORKER__LEASE_DURATION_SECS: '10', BUSINESS_WORKER__HEARTBEAT_INTERVAL_SECS: '1' }
  const first = launchWorker({ ...lease, BUSINESS_WORKER__WORKER_ID: randomUUID(), BUSINESS_WORKER__TEST_STEP_DELAY_MILLIS: '5000' })
  await until('Crash probe leased by original worker', 20_000, async () => {
    if (first.failed()) throw new Error('Original crash-probe worker exited before taking the lease')
    const job = await request(source.tenant, 'GET', source.jobPath)
    return job.status === 'running'
  })
  const start = performance.now()
  await stop(first)
  const replacement = launchWorker({ ...lease, BUSINESS_WORKER__WORKER_ID: randomUUID() })
  const candidate = await waitForCandidate(source, replacement, 45_000)
  assert.equal(candidate.job_id, source.jobId)
  assert.equal(candidate.payload.title, source.fixture.fields.title)
  evidence.recovery.extractionWorker = { milliseconds: performance.now() - start, killedDuringLease: true, sameJobRecovered: true }
  await stop(replacement)
}

try {
  evidence.build.apiSha256 = await binaryHash('business-api')
  evidence.build.workerSha256 = await binaryHash('business-worker')
  const tenants = [await launchTenant(), await launchTenant()]
  const catalog = await fixtures()
  const inputs = Array.from({ length: tenants.length * perTenant }, (_, index) => ({
    tenant: tenants[index % tenants.length],
    fixture: catalog[index % catalog.length],
    index,
  }))
  const contracts = successes(await parallel(inputs, 20, async (input) => {
    const { tenant, fixture, index } = input
    const { contract_id } = await request(tenant, 'POST', '/contracts', {
      ...fixture.fields,
      title: index < samples + warmups ? `Draft ${fixture.fields.title}` : fixture.fields.title,
      organization_unit_id: tenant.organization,
    })
    return { ...input, id: contract_id }
  }), 'Create dataset')
  console.log(`Created ${contracts.length} contracts`)
  const worker = launchWorker()
  const sources = successes(await parallel(contracts.slice(0, samples + warmups), 16, prepareSource), 'Create source and job')
  const reviewed = successes(await parallel(sources, 16, (contract) => reviewedCandidate(contract, worker)), 'Extract and review')
  const preparations = successes(await parallel(reviewed, 20, prepareApply), 'Prepare and preview')
  await stop(worker)
  await measure('Apply', preparations, async ({ tenant, path, body, key }) => {
    assert.equal((await request(tenant, 'POST', path, body, key)).version_no, 2)
  }, 500)
  await measure('List', contracts, ({ tenant }) => request(tenant, 'GET', '/contracts?page_size=25'), 300)
  await measure('Detail', contracts, ({ tenant, id }) => request(tenant, 'GET', `/contracts/${id}`), 200)

  await recoverApi(tenants, contracts, reviewed, preparations)
  await recoverWorker(contracts[samples + warmups])
  assert.ok(Object.values(evidence.operations).every(({ pass }) => pass), 'Contract performance threshold missed')
} catch (error) {
  evidence.failure = error.message
  throw error
} finally {
  await Promise.all([...children].map(stop))
  await writeFile(report, JSON.stringify(evidence, null, 2) + '\n')
}
