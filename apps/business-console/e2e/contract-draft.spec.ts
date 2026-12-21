import { expect, test } from '@playwright/test'

test('an open draft cannot borrow a new revision when another edit is observed', async ({ page }) => {
  const id = 'b1000000-0000-4000-8000-000000000001'
  const path = '**/api/v1/contracts/' + id
  const draft = {
    contract_id: id, organization_unit_id: 'b1000000-0000-4000-8000-000000000002',
    status: 'draft', aggregate_version: 1, version_no: 1, recorded_at: '2026-01-01T00:00:00Z',
    fields: { title: 'Original', amount: null, effective_on: '2028-02-29', expires_on: '2029-12-31' },
  }
  const latest = {
    ...draft, aggregate_version: 2, version_no: 2,
    fields: { ...draft.fields, title: 'Revised elsewhere', expires_on: '2030-12-31' },
  }
  let record = draft
  const writes: unknown[] = []
  await page.route(path, (route) => route.fulfill({ json: { success: true, data: record } }))
  await page.route(path + '/versions', (route) => route.fulfill({ json: { success: true, data: { items: [draft] } } }))
  await page.route(path + '/draft', (route) => {
    writes.push(route.request().postDataJSON())
    return route.fulfill({ status: 409, json: { code: 'CONTRACT_VERSION_CONFLICT', message: 'Changed' } })
  })
  await page.clock.install()
  await page.goto('/contracts/' + id)
  const edit = page.getByRole('button', { name: 'Edit draft' })
  const warning = page.getByRole('alert').filter({ hasText: 'This draft is out of date' })
  const save = page.getByRole('button', { name: 'Save draft' })
  const title = page.getByRole('textbox', { name: /^Title/ })
  const expiry = page.getByRole('textbox', { name: /^Expiry date/ })
  await edit.click()
  await title.fill('My changes')
  await expiry.fill('')

  // Simulate returning to a tab after the query stale time, while the editor is still open.
  record = latest
  await page.clock.fastForward(6_000)
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange', { bubbles: true })))
  await expect(page.getByRole('heading', { name: latest.fields.title })).toBeVisible()
  await expect(edit).toBeDisabled()
  await expect(title).toHaveValue('My changes')
  await expect(expiry).toHaveValue('')
  await title.press('Enter')
  await title.evaluate((input) => { if (input instanceof HTMLInputElement) input.form?.requestSubmit() })
  await expect(save).toBeDisabled()
  await expect(warning).toContainText('revision 1')
  await expect(warning).toContainText('revision 2')
  await page.getByRole('button', { name: 'Cancel' }).click()
  await edit.click()
  await expect(title).toHaveValue(latest.fields.title)
  await expect(expiry).toHaveValue(latest.fields.expires_on)
  await expect(save).toBeEnabled()
  expect(writes).toEqual([])

  // If no refresh was observed, the command still uses the opened revision; a 409 refreshes without retry.
  record = { ...latest, aggregate_version: 3, version_no: 3, fields: { ...latest.fields, title: 'Third snapshot' } }
  await title.fill('Reconciled draft')
  await save.click()
  await expect(warning).toContainText('revision 3')
  await expect(save).toBeDisabled()
  await expect(title).toHaveValue('Reconciled draft')
  expect(writes).toEqual([{ ...latest.fields, title: 'Reconciled draft', expected_version: 2 }])
})
