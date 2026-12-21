import { expect, test } from '@playwright/test'

test('a lost confirmation is not proof of a signature, even after a failed read', async ({ page }) => {
  const id = 'b1000000-0000-4000-8000-000000000001'
  const source = { document_id: 'doc', revision_id: 'original', content_revision: 1 }
  const draft = {
    contract_id: id, status: 'draft', version_no: 2, aggregate_version: 3, source, linked_source: source,
    fields: { title: 'Check only', amount: null, effective_on: null, expires_on: null },
    recorded_at: '2026-01-01T00:00:00Z',
    candidate: {
      candidate_id: 'original-candidate', candidate_version: 1, review_id: 'first-review',
      evidence: [{ field: 'title', revision_id: 'original', line_start: 1, line_end: 1 }],
    },
  }
  const writes: string[] = []
  let recovery = false
  await page.route('**/api/v1/**', (route) => {
    const request = route.request()
    const path = new URL(request.url()).pathname
    if (request.method() !== 'GET') writes.push(path)
    if (path.endsWith('/signatures')) return route.fulfill({ json: { data: { preparation_id: 'pending' } } })
    if (path.endsWith('/signatures/pending')) return route.fulfill({ json: { data: {
      action: 'sign', contract_id: id, preparation_id: 'pending', version_no: 2, expected_version: 3,
      expires_at: '2029-01-01T01:00:00Z', impact: { kind: 'sign', revision_id: 'original' },
      preview_digest: 'test-digest', confirmation_nonce: 'test-nonce',
    } } })
    if (path.endsWith('/confirm')) return route.fulfill({ status: 200, body: '{' })
    if (path.endsWith('/versions')) return recovery
      ? route.fulfill({ status: 503, json: { message: 'History unavailable' } })
      : route.fulfill({ json: { data: { items: [draft] } } })
    if (path.endsWith('/contracts/' + id)) return route.fulfill({ json: { data: recovery
      ? { ...draft, source: undefined, linked_source: undefined, candidate: undefined }
      : draft } })
    if (path.endsWith('/latest-run')) return route.fulfill({ json: { data: null } })
    return route.abort()
  })
  await page.goto('/contracts/' + id)
  const history = page.getByRole('button', { name: /Version 2 · Check only/ })
  await history.click()
  await expect(page.getByText(/original-candidate/)).toBeVisible()
  await page.getByRole('button', { name: 'Prepare signature record' }).click()
  await page.getByRole('button', { name: 'Record signature' }).click()
  await expect(page.getByRole('dialog').getByRole('alert')).toContainText('Confirmation outcome unknown')
  await expect(page.getByRole('button', { name: 'Record signature' })).toHaveCount(0)
  recovery = true
  await page.getByRole('button', { name: 'Check official record' }).click()
  await expect(page.getByText('History unavailable')).toBeVisible()
  await expect(page.getByText(/original-candidate|Candidate applied|Signature recorded/)).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Prepare signature record' })).toHaveCount(0)
  await expect(page.getByText('Draft', { exact: true })).toBeVisible()
  const path = '/api/v1/contracts/' + id + '/signatures'
  expect(writes).toEqual([path, path + '/pending/confirm'])
})
