import { spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { mkdtemp, mkdir } from 'node:fs/promises'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'

const repo = fileURLToPath(new URL('../', import.meta.url))
const consoleDir = join(repo, 'apps', 'business-console')
const target = resolve(repo, process.env.CARGO_TARGET_DIR || 'target', 'debug')
const executable = (name) => join(target, process.platform === 'win32' ? `${name}.exe` : name)
const isolated = await mkdtemp(join(tmpdir(), 'business-platform-contract-console-'))
const storage = join(isolated, 'objects')
const database = `sqlite://${join(isolated, 'contract.db').replaceAll('\\', '/')}?mode=rwc`
const tenant = randomUUID()
const user = randomUUID()
const token = randomUUID()
const base = Object.fromEntries(Object.entries(process.env)
  .filter(([name]) => !/^(BUSINESS_API__|BUSINESS_WORKER__|MIGRATION__|VITE_BUSINESS_API_|CONTRACT_BROWSER_)/i.test(name)))
const runtime = { ...base, RUST_LOG: 'warn' }

async function reservePort() {
  const server = createServer()
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', resolve)
  })
  return server
}

function closePort(server) {
  return new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()))
}

function run(command, args, env, cwd = repo) {
  const child = spawn(command, args, { cwd, env, stdio: 'inherit', windowsHide: true })
  const completion = new Promise((resolve, reject) => {
    child.once('error', reject)
    child.once('exit', (code, signal) => resolve({ code, signal }))
  })
  return { child, completion }
}

async function requireSuccess(command, args, env, cwd) {
  const { code, signal } = await run(command, args, env, cwd).completion
  if (code !== 0) throw new Error(`${command} failed (${signal ?? code})`)
}

async function checkReady(api, worker, apiUrl) {
  for (let attempt = 0; attempt < 120; attempt++) {
    if ([api, worker].some(({ child }) => child.exitCode !== null || child.signalCode !== null)) {
      throw new Error('Contract test API or worker exited during startup')
    }
    const response = await fetch(`${apiUrl}/health/ready`, { signal: AbortSignal.timeout(750) }).catch(() => null)
    if (response?.ok && (await response.json()).status === 'ready') return
    await delay(250)
  }
  throw new Error('Contract test API did not become ready')
}

await mkdir(storage)
console.log(`Contract Chromium test uses isolated data at ${isolated}`)
await requireSuccess(executable('migration'), ['--backend', 'sqlite', 'up'], {
  ...runtime, MIGRATION__DATABASE__URL: database,
})
const first = await reservePort()
const apiPort = first.address().port
const uiPort = await (async () => {
  try {
    const second = await reservePort()
    const port = second.address().port
    await closePort(second)
    return port
  } finally {
    await closePort(first)
  }
})()
const apiUrl = `http://127.0.0.1:${apiPort}`
const api = run(executable('business-api'), [], {
  ...runtime,
  BUSINESS_API__ENV: 'development',
  BUSINESS_API__SERVER__HOST: '127.0.0.1',
  BUSINESS_API__SERVER__PORT: String(apiPort),
  BUSINESS_API__DATABASE__BACKEND: 'sqlite',
  BUSINESS_API__DATABASE__URL: database,
  BUSINESS_API__DATABASE__MAX_CONNECTIONS: '1',
  BUSINESS_API__DATABASE__MIN_CONNECTIONS: '1',
  BUSINESS_API__STORAGE__BACKEND: 'local',
  BUSINESS_API__STORAGE__LOCAL_PATH: storage,
  BUSINESS_API__AUTH__DEV_AUTH_ENABLED: 'true',
  BUSINESS_API__AUTH__DEV_SECRET: token,
  BUSINESS_API__AUTH__DEV_TENANT_ID: tenant,
  BUSINESS_API__AUTH__DEV_USER_ID: user,
  BUSINESS_API__AUTH__DEV_SUBJECT: 'contract-chromium',
})
const worker = run(executable('business-worker'), [], {
  ...runtime,
  BUSINESS_WORKER__ENV: 'development',
  BUSINESS_WORKER__DATABASE__BACKEND: 'sqlite',
  BUSINESS_WORKER__DATABASE__URL: database,
  BUSINESS_WORKER__STORAGE__BACKEND: 'local',
  BUSINESS_WORKER__STORAGE__BASE_DIR: storage,
  BUSINESS_WORKER__CONCURRENCY: '1',
  BUSINESS_WORKER__AI_MODE: 'inline',
})

try {
  await Promise.race([
    checkReady(api, worker, apiUrl),
    api.completion.then(() => { throw new Error('Business API exited during startup') }),
    worker.completion.then(() => { throw new Error('Business Worker exited during startup') }),
  ])
  await requireSuccess(process.execPath, [
    join(consoleDir, 'node_modules', '@playwright', 'test', 'cli.js'),
    'test', 'e2e/contract-live.spec.ts', '--workers=1',
  ], {
    ...base,
    CONTRACT_BROWSER_API: apiUrl,
    CONTRACT_BROWSER_USER: user,
    CONTRACT_BROWSER_PORT: String(uiPort),
    VITE_BUSINESS_API_BASE_URL: apiUrl,
    VITE_BUSINESS_API_TOKEN: token,
  }, consoleDir)
} finally {
  for (const { child } of [api, worker]) child.kill()
  await Promise.allSettled([api.completion, worker.completion])
}
