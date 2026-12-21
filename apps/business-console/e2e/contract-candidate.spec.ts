import { expect, test } from '@playwright/test'

test('a failed candidate read can be retried without starting another extraction or submitting a review', async ({ page }) => {
  const id = 'b1000000-0000-4000-8000-000000000001'
  const contract = {
    contract_id: id, organization_unit_id: 'b1000000-0000-4000-8000-000000000002',
    status: 'draft', aggregate_version: 1, version_no: 1, recorded_at: '2026-01-01T00:00:00Z',
    fields: { title: 'Inspection draft', amount: null, effective_on: null, expires_on: null },
    linked_source: { document_id: 'inspection', revision_id: 'original', content_revision: 1 },
  }
  const run = {
    job_id: 'inspection-job', status: 'waiting_for_review', candidate_available: true,
    contract_run: { run_no: 1, review_decision: null, apply_eligible: false },
  }
  const reads: string[] = []
  const writes: string[] = []
  await page.route('**/api/v1/**', (route) => {
    const request = route.request()
    const path = new URL(request.url()).pathname
    if (request.method() !== 'GET') {
      writes.push(request.method() + ' ' + path)
      return route.abort()
    }
    if (path.endsWith('/candidate')) {
      reads.push(path)
      if (reads.length === 1) return route.fulfill({ status: 503, json: { message: 'Candidate unavailable' } })
      return route.fulfill({ json: { data: {
        candidate_id: 'inspection-result', version: 2, content_revision: 1,
        payload: { title: 'Recovered agreement' },
        evidence: [{ field: 'title', source: { content_revision: 1, line_start: 3, line_end: 3 } }],
      } } })
    }
    if (path.endsWith('/latest-run')) return route.fulfill({ json: { data: run } })
    if (path.endsWith('/versions')) return route.fulfill({ json: { data: { items: [contract] } } })
    if (path.endsWith('/contracts/' + id)) return route.fulfill({ json: { data: contract } })
    return route.abort()
  })
  await page.goto('/contracts/' + id)
  await expect(page.getByText('Candidate unavailable')).toBeVisible()
  const accept = page.getByRole('button', { name: 'Accept candidate' })
  await expect(accept).toHaveCount(0)
  const retry = page.getByRole('button', { name: 'Reload candidate' })
  await retry.click({ timeout: 5000 })
  await expect(page.getByText('Recovered agreement')).toBeVisible()
  await expect(accept).toBeVisible()
  await expect(retry).toHaveCount(0)
  const target = '/api/v1/processing-jobs/inspection-job/candidate'
  expect(reads).toEqual([target, target])
  expect(writes).toEqual([])
})

test('preview requires a change, without discarding selected evidence when the selection is mixed', async ({ page }) => {
  const id = 'b1000000-0000-4000-8000-000000000005'
  const linked = { document_id: 'inspection', revision_id: 'original', content_revision: 1 }
  const contract = {
    contract_id: id, organization_unit_id: 'b1000000-0000-4000-8000-000000000002',
    status: 'draft', aggregate_version: 3, version_no: 2, recorded_at: '2026-01-01T00:00:00Z',
    fields: { title: 'Inspection', amount: { value: '1200.50', currency: 'USD' }, effective_on: '2026-04-01', expires_on: null },
    linked_source: linked, source: linked,
  }
  const writes: object[] = []
  await page.route('**/api/v1/**', (route) => {
    const request = route.request()
    const path = new URL(request.url()).pathname
    if (request.method() !== 'GET') {
      writes.push({ path, body: request.postDataJSON() })
      return route.fulfill({ status: 409, json: { message: 'Synthetic conflict' } })
    }
    if (path.endsWith('/candidate')) return route.fulfill({ json: { data: {
      candidate_id: 'inspection-result', version: 2, content_revision: 1,
      payload: { title: 'Inspection', fields: { amount: { currency: 'CNY', value: '1200.50' }, effective_on: '2026-04-01' } },
      evidence: ['title', 'amount', 'effective_on'].map((field) =>
        ({ field, source: { content_revision: 1, line_start: 3, line_end: 3 } })),
    } } })
    if (path.endsWith('/latest-run')) return route.fulfill({ json: { data: {
      job_id: 'inspection-job', status: 'succeeded', candidate_available: true,
      contract_run: { run_no: 1, review_decision: 'accepted', apply_eligible: true },
    } } })
    if (path.endsWith('/versions')) return route.fulfill({ json: { data: { items: [contract] } } })
    if (path.endsWith('/contracts/' + id)) return route.fulfill({ json: { data: contract } })
    return route.abort()
  })
  await page.goto('/contracts/' + id)
  const preview = page.getByRole('button', { name: 'Preview selected changes' })
  await page.getByRole('checkbox', { name: 'Apply title' }).check()
  await page.getByRole('checkbox', { name: 'Apply effective date' }).check()
  await expect(preview).toBeDisabled({ timeout: 2000 })
  await expect(page.getByText(/Selected values already match/)).toBeVisible()
  await expect(page.getByText(/save a new draft version/)).toHaveCount(0)
  expect(writes).toEqual([])
  const amount = page.getByRole('checkbox', { name: 'Apply amount' })
  await amount.check()
  await expect(preview).toBeEnabled()
  await expect(page.getByText(/Selected values already match/)).toHaveCount(0)
  await amount.uncheck()
  await expect(preview).toBeDisabled()
  await amount.check()
  await preview.click()
  await expect.poll(() => writes).toEqual([{
    path: '/api/v1/contracts/' + id + '/candidate-applications',
    body: { job_id: 'inspection-job', candidate_id: 'inspection-result', candidate_version: 2,
      selected_fields: ['amount', 'effective_on', 'title'], expected_version: 3 },
  }])
})
