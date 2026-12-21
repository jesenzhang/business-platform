import { createHash, randomUUID } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import AxeBuilder from '@axe-core/playwright'
import { expect, test } from '@playwright/test'

const api = process.env.CONTRACT_BROWSER_API
const user = process.env.CONTRACT_BROWSER_USER
const token = process.env.VITE_BUSINESS_API_TOKEN
const source = fileURLToPath(new URL('../../../docs/plans/current/contract-v1-fixtures/txt-valid.txt', import.meta.url))

test('records a signed contract from authorized source evidence through the real API', async ({ page, request }, info) => {
  test.skip(!api || !token || !user, 'Run scripts/test-contract-console.mjs for the real SQLite, API and Worker gate')
  test.setTimeout(90_000)
  page.setDefaultTimeout(12_000)

  async function post(path: string, data: object) {
    const response = await request.post(`${api}/api/v1${path}`, {
      headers: { Authorization: `Bearer ${token}`, 'Idempotency-Key': randomUUID() },
      data,
    })
    expect(response.ok(), `${path} returned ${response.status()}: ${await response.text()}`).toBeTruthy()
    return (await response.json()).data
  }

  const unit = await post('/admin/organization-units', { unit_type: 'company', name: 'Contract test company' })
  const role = await post('/admin/roles', {
    stable_key: 'contract-browser-test', display_name: 'Contract browser suite',
    permission_keys: ['contract.read', 'contract.create', 'contract.update', 'contract.review',
      'contract.sign', 'document.read', 'document.review'],
  })
  const binding = await post('/admin/role-bindings', { user_id: user, role_id: role.role_id, scope: { scope: 'tenant' } })

  async function capture(name: string, fullPage = true) {
    const path = info.outputPath(`${name}.png`)
    await page.screenshot({ path, fullPage, animations: 'disabled' })
    await info.attach(name, { path, contentType: 'image/png' })
  }

  await page.goto('/contracts')
  await page.getByRole('button', { name: 'New contract' }).click()
  await page.getByRole('textbox', { name: /^Organization unit ID/ }).fill(unit.unit_id)
  await page.getByRole('textbox', { name: /^Title/ }).fill('Inspection draft')
  const effective = page.getByRole('textbox', { name: /^Effective date/ })
  const expiry = page.getByRole('textbox', { name: /^Expiry date/ })
  await effective.fill('2028-02-29')
  await expiry.fill('2030-12-31')
  await page.getByRole('button', { name: 'Create draft' }).click()
  await expect(page.getByRole('heading', { name: 'Inspection draft' })).toBeVisible()
  await page.getByRole('button', { name: 'Edit draft' }).click()
  await expect(effective).toHaveValue('2028-02-29')
  await expect(expiry).toHaveValue('2030-12-31')
  await expiry.fill('')
  await page.getByRole('textbox', { name: /^Title/ }).fill('Draft awaiting evidence')
  await page.getByRole('button', { name: 'Save draft' }).click()
  await expect(page.getByRole('heading', { name: 'Draft awaiting evidence' })).toBeVisible()

  await page.reload()
  await expect(page.getByText('Version 2 · record revision 2')).toBeVisible()
  await expect(page.getByText('2028-02-29', { exact: true }).filter({ visible: true })).toBeVisible()
  await expect(page.getByText('2030-12-31', { exact: true }).filter({ visible: true })).toHaveCount(0)
  await page.getByRole('button', { name: 'Edit draft' }).click()
  await expect(effective).toHaveValue('2028-02-29')
  await expect(expiry).toHaveValue('')
  await expiry.fill('2031-01-01')

  const fixtureBytes = Buffer.from((await readFile(source, 'utf8')).replaceAll('\r\n', '\n'))
  expect(createHash('sha256').update(fixtureBytes).digest('hex'))
    .toBe('63dff8e54935690dbafc3c800b1b61a67eed9d8f9b363ca88120c9f92159e870')
  await page.locator('input[type="file"]').setInputFiles({
    name: 'txt-valid.txt', mimeType: 'text/plain', buffer: fixtureBytes,
  })
  await page.getByRole('button', { name: 'Upload document' }).click()
  await page.getByRole('button', { name: 'Link uploaded revision' }).click()
  // Linking increments only the aggregate revision. The previously opened form must stay pinned.
  await expect(page.getByText('Version 2 · record revision 3')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Save draft' })).toBeDisabled()
  await expect(expiry).toHaveValue('2031-01-01')
  await page.evaluate(() => window.scrollTo(0, 0))
  await capture('stale-draft')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page.getByRole('button', { name: 'Edit draft' }).click()
  await expect(expiry).toHaveValue('')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page.getByRole('button', { name: 'Preview source revision 1' }).click()
  await expect(page.getByText('Title: Facility Inspection Agreement', { exact: true })).toBeVisible()
  const [started] = await Promise.all([
    page.waitForResponse((response) => response.request().method() === 'POST' && response.url().endsWith('/processing-jobs')),
    page.getByRole('button', { name: 'Extract contract fields' }).click(),
  ])
  expect(started.ok()).toBeTruthy()
  const firstJob = (await started.json()).data.job_id
  await expect(page.getByRole('button', { name: 'Accept candidate' })).toBeVisible({ timeout: 25_000 })
  const firstCandidateResponse = await request.get(`${api}/api/v1/processing-jobs/${firstJob}/candidate`, {
    headers: { Authorization: `Bearer ${token}` },
  })
  expect(firstCandidateResponse.ok()).toBeTruthy()
  const firstCandidate = (await firstCandidateResponse.json()).data
  await post(`/processing-jobs/${firstJob}/review`, {
    decision: 'edited', candidate_version: firstCandidate.version, patch: { title: 'Reviewer edit' },
  })
  const [latestResponse] = await Promise.all([
    page.waitForResponse((response) => response.url().endsWith('/latest-run')),
    page.reload(),
  ])
  expect(latestResponse.ok()).toBeTruthy()
  expect((await latestResponse.json()).data).toMatchObject({
    job_id: firstJob,
    contract_run: { run_no: 1, review_decision: 'edited', apply_eligible: false },
  })
  const rerun = page.getByRole('button', { name: 'Run extraction again' })
  await expect(page.getByText('Candidate edited', { exact: true })).toBeVisible()
  await expect(rerun).toBeVisible()
  await expect(page.getByRole('button', { name: 'Preview selected changes' })).toHaveCount(0)
  await rerun.click()
  await expect(page.getByRole('button', { name: 'Accept candidate' })).toBeVisible({ timeout: 25_000 })
  await capture('candidate-evidence')
  await page.getByRole('button', { name: 'Accept candidate' }).click()
  await expect(page.getByText('Candidate accepted', { exact: true })).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Draft awaiting evidence' })).toBeVisible()

  // Reload to prove the review and what can be applied come from persisted state.
  await page.reload()
  await page.getByRole('checkbox', { name: 'Apply title' }).check()
  await page.getByRole('checkbox', { name: 'Apply amount' }).check()
  await page.getByRole('button', { name: 'Preview selected changes' }).click()
  const dialog = page.getByRole('dialog', { name: 'Confirm field changes' })
  await expect(dialog.getByText(/Draft awaiting evidence → Facility Inspection Agreement/)).toBeVisible()
  await expect(dialog.getByText(/CNY 1200.50/)).toBeVisible()
  await capture('apply-preview', false)
  const { violations } = await new AxeBuilder({ page }).analyze()
  expect(violations.filter(({ impact }) => impact === 'critical' || impact === 'serious')).toEqual([])
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  await expect(page.getByRole('heading', { name: 'Draft awaiting evidence' })).toBeVisible()
  await page.getByRole('button', { name: 'Preview selected changes' }).click()
  await dialog.getByRole('button', { name: 'Confirm and apply' }).click()
  await expect(page.getByRole('heading', { name: 'Facility Inspection Agreement' })).toBeVisible()

  await page.getByRole('button', { name: 'Prepare signature record' }).click()
  const sign = page.getByRole('dialog', { name: 'Confirm signature record' })
  await expect(sign.getByText(/Contract version 3/)).toBeVisible()
  await sign.getByRole('button', { name: 'Record signature' }).click()
  await expect(page.getByText('Signed', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Edit draft' })).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Upload document' })).toHaveCount(0)
  await expect(page.getByRole('heading', { name: 'Extraction and review' })).toHaveCount(0)
  // Signing updates the aggregate status on every history row, but only the
  // sealed version has a signature record. Verify this after a cold read.
  await page.reload()
  const signedVersion = page.getByRole('button', { name: /Signature recorded · Version 3 · Facility Inspection Agreement/ })
  await expect(signedVersion).toBeVisible()
  await expect(page.getByRole('button', { name: /Signature recorded/ })).toHaveCount(1)
  await expect(page.getByText(/Signature recorded for version 3 by /)).toBeVisible()
  await expect(page.getByText('Candidate applied to version 3 · Amount, Title', { exact: true })).toBeVisible()
  await signedVersion.focus()
  await page.keyboard.press('Enter')
  await expect(signedVersion).toHaveAttribute('aria-expanded', 'true')
  await expect(page.getByText(/Recorded by /)).toHaveCount(1)
  await page.evaluate(() => window.scrollTo(0, 0))
  await capture('signature-history')
  await page.keyboard.press('Enter')
  await expect(signedVersion).toHaveAttribute('aria-expanded', 'false')
  const initialVersion = page.getByRole('button', { name: /Version 1 · Inspection draft/ })
  await expect(initialVersion).toBeVisible()
  await expect(initialVersion).toHaveAttribute('aria-expanded', 'false')
  await initialVersion.focus()
  await page.keyboard.press('Enter')
  await expect(initialVersion).toHaveAttribute('aria-expanded', 'true')
  await expect(page.getByText('2030-12-31', { exact: true })).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await page.evaluate(() => window.scrollTo(0, 0))
  await capture('signed-contract-mobile')
  expect(await page.locator('body').evaluate((node) => node.scrollWidth)).toBeLessThanOrEqual(390)

  await page.getByRole('link', { name: 'All contracts' }).click()
  const results = page.getByRole('list', { name: 'Contract results' })
  await expect(results.getByRole('link', { name: 'Facility Inspection Agreement' })).toBeVisible()
  await expect(results.getByText(unit.unit_id)).toBeVisible()
  await capture('contract-list-mobile')

  await test.step('a matching extraction needs a draft source version, not an empty application', async () => {
    const matching = await post('/contracts', {
      organization_unit_id: unit.unit_id, title: 'Facility Inspection Agreement', amount: { currency: 'CNY', value: '1200.50' },
      effective_on: '2027-01-05', expires_on: '2027-06-30',
    })
    await page.goto('/contracts/' + matching.contract_id)
    await page.locator('input[type="file"]').setInputFiles({
      name: 'matching.txt', mimeType: 'text/plain', buffer: fixtureBytes,
    })
    await page.getByRole('button', { name: 'Upload document' }).click()
    await page.getByRole('button', { name: 'Link uploaded revision' }).click()
    await page.getByRole('button', { name: 'Extract contract fields' }).click()
    await page.getByRole('button', { name: 'Accept candidate' }).click({ timeout: 25_000 })
    const writes: string[] = []
    page.on('request', (req) => {
      if (['POST', 'PATCH', 'DELETE', 'PUT'].includes(req.method())) writes.push(req.method() + ' ' + new URL(req.url()).pathname)
    })
    for (const name of ['Apply title', 'Apply amount', 'Apply effective date', 'Apply expiry date']) {
      await page.getByRole('checkbox', { name }).check()
    }
    await expect(page.getByRole('button', { name: 'Preview selected changes' })).toBeDisabled()
    await expect(page.getByText(/save a new draft version/)).toBeVisible()
    await expect(page.getByRole('button', { name: 'Prepare signature record' })).toHaveCount(0)
    expect(await page.locator('body').evaluate((node) => node.scrollWidth)).toBeLessThanOrEqual(390)
    await page.evaluate(() => window.scrollTo(0, 0))
    await capture('matching-source-mobile')
    await page.getByRole('button', { name: 'Edit draft' }).click()
    await page.getByRole('button', { name: 'Save draft' }).click()
    await expect(page.getByText('Version 2 · record revision 3')).toBeVisible()
    await page.reload()
    await expect(page.getByRole('button', { name: 'Prepare signature record' })).toBeVisible()
    await expect(page.getByText('Candidate applied', { exact: true })).toHaveCount(0)
    await page.getByRole('checkbox', { name: 'Apply title' }).check()
    await expect(page.getByText(/Selected values already match/)).toBeVisible()
    await expect(page.getByText(/save a new draft version/)).toHaveCount(0)
    expect(writes).toEqual(['PATCH /api/v1/contracts/' + matching.contract_id + '/draft'])
  })

  await test.step('read back applied and signed versions after losing each confirmation reply', async () => {
    await page.setViewportSize({ width: 1280, height: 900 })
    const created = await post('/contracts', { organization_unit_id: unit.unit_id, title: 'Recovery draft' })
    const path = '/contracts/' + created.contract_id
    await page.goto(path)
    await page.locator('input[type="file"]').setInputFiles({
      name: 'recovery.txt', mimeType: 'text/plain', buffer: fixtureBytes,
    })
    await page.getByRole('button', { name: 'Upload document' }).click()
    await page.getByRole('button', { name: 'Link uploaded revision' }).click()
    await page.getByRole('button', { name: 'Extract contract fields' }).click()
    await page.getByRole('button', { name: 'Accept candidate' }).click({ timeout: 25_000 })
    await page.getByRole('checkbox', { name: 'Apply title' }).check()
    await page.getByRole('button', { name: 'Preview selected changes' }).click()
    const writes: string[] = []
    const committed: number[] = []
    await page.route('**/api/v1/**', async (route) => {
      const req = route.request()
      const url = new URL(req.url()).pathname
      if (!['GET', 'OPTIONS'].includes(req.method())) writes.push(req.method() + ' ' + url)
      if (req.method() !== 'POST' || !url.endsWith('/confirm')) return route.continue()
      const response = await route.fetch({ maxRetries: 0 })
      committed.push(response.status())
      await route.abort('connectionreset')
    })
    const warning = page.getByRole('dialog').getByRole('alert')
    await dialog.getByRole('button', { name: 'Confirm and apply' }).click()
    await expect(warning).toContainText('Confirmation outcome unknown')
    await capture('confirmation-unknown', false)
    expect(committed).toEqual([200])
    const application = page.getByText('Candidate applied to version 2 · Title', { exact: true })
    await page.getByRole('button', { name: 'Check official record' }).click()
    await expect(application).toBeVisible()
    await page.reload()
    await expect(application).toBeVisible()
    await expect(page.getByText('Version 2 · record revision 3')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Preview selected changes' })).toHaveCount(0)
    expect(writes).toEqual([expect.stringMatching(/\/candidate-applications\/[^/]+\/confirm$/)])
    await capture('application-readback')

    // A manual edit must not inherit v2's evidence. Signing records a fact only for v3.
    await page.getByRole('button', { name: 'Edit draft' }).click()
    await page.getByRole('textbox', { name: /^Title/ }).fill('Recovered after review')
    await page.getByRole('button', { name: 'Save draft' }).click()
    await expect(page.getByText('Version 3 · record revision 4')).toBeVisible()
    await expect(application).toHaveCount(0)
    await page.getByRole('button', { name: 'Prepare signature record' }).click()
    await sign.getByRole('button', { name: 'Record signature' }).click()
    await expect(warning).toContainText('Confirmation outcome unknown')
    expect(committed).toEqual([200, 200])
    await page.reload()
    const applied = page.getByRole('button', { name: /Version 2 .*Candidate applied: Title$/ })
    await expect(applied).toBeVisible()
    await expect(page.getByRole('button', { name: /Candidate applied/ })).toHaveCount(1)
    await expect(page.getByRole('button', { name: /Signature recorded · Version 3/ })).toBeVisible()
    await expect(page.getByRole('button', { name: /Signature recorded/ })).toHaveCount(1)
    await expect(page.getByText('Version 3 · record revision 5')).toBeVisible()
    await applied.click()
    const provenance = page.getByText(/^Candidate .* · revision .* · review /)
    await expect(provenance).toBeVisible()
    await capture('separate-saved-versions')

    const viewer = await post('/admin/roles', {
      stable_key: 'contract-browser-reader', display_name: 'Official fields only', permission_keys: ['contract.read'],
    })
    await post('/admin/role-bindings', { user_id: user, role_id: viewer.role_id, scope: { scope: 'tenant' } })
    await post('/admin/role-bindings/' + binding.binding_id + '/revoke', { expected_version: binding.version })
    await page.reload()
    await expect(page.getByText('Version 3 · record revision 5')).toBeVisible()
    await expect(page.getByRole('button', { name: /Signature recorded · Version 3/ })).toBeVisible()
    await page.getByRole('button', { name: /Version 2 · Facility Inspection Agreement/ }).click()
    await expect(page.getByText(/Candidate applied/)).toHaveCount(0)
    await expect(provenance).toHaveCount(0)
    await expect(page.getByRole('button', { name: /Preview source revision/ })).toHaveCount(0)
    await capture('official-only')
    expect(writes).toEqual([
      expect.stringMatching(/\/candidate-applications\/[^/]+\/confirm$/),
      'PATCH /api/v1' + path + '/draft', 'POST /api/v1' + path + '/signatures',
      expect.stringMatching(/\/signatures\/[^/]+\/confirm$/),
    ])
  })
})
