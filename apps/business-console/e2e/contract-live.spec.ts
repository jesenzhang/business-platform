import { randomUUID } from 'node:crypto'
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
  await post('/admin/role-bindings', { user_id: user, role_id: role.role_id, scope: { scope: 'tenant' } })

  async function capture(name: string) {
    const path = info.outputPath(`${name}.png`)
    await page.screenshot({ path, fullPage: true })
    await info.attach(name, { path, contentType: 'image/png' })
  }

  await page.goto('/contracts')
  await page.getByRole('button', { name: 'New contract' }).click()
  await page.getByRole('textbox', { name: /^Organization unit ID/ }).fill(unit.unit_id)
  await page.getByRole('textbox', { name: /^Title/ }).fill('Inspection draft')
  await page.getByRole('button', { name: 'Create draft' }).click()
  await expect(page.getByRole('heading', { name: 'Inspection draft' })).toBeVisible()
  await page.getByRole('button', { name: 'Edit draft' }).click()
  await page.getByRole('textbox', { name: /^Title/ }).fill('Draft awaiting evidence')
  await page.getByRole('button', { name: 'Save draft' }).click()
  await expect(page.getByRole('heading', { name: 'Draft awaiting evidence' })).toBeVisible()

  await page.getByLabel('Source file (.txt, .md, .json)', { exact: true }).setInputFiles(source)
  await page.getByRole('button', { name: 'Upload document' }).click()
  await page.getByRole('button', { name: 'Link uploaded revision' }).click()
  await page.getByRole('button', { name: 'Preview source revision 1' }).click()
  await expect(page.getByText('Title: Facility Inspection Agreement', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Extract contract fields' }).click()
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
  await capture('apply-preview')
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
  await expect(page.getByText(/Version 1 · Inspection draft/)).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await capture('signed-contract-mobile')
  expect(await page.locator('body').evaluate((node) => node.scrollWidth)).toBeLessThanOrEqual(390)

  await page.getByRole('link', { name: 'All contracts' }).click()
  await expect(page.getByRole('link', { name: 'Facility Inspection Agreement' })).toBeVisible()
  await capture('contract-list-mobile')
})
