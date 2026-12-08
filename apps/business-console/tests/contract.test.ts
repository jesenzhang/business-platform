import { expect, test } from 'vitest'
import { latestManagedRun } from '../src/contract-ui'
import type { ProcessingJob } from '../src/contracts'

test('selects the highest managed run for the exact revision even when its timestamp is earlier', () => {
  const source = { document_id: 'document', revision_id: 'current', content_revision: 1 }
  const first: ProcessingJob = {
    ...source, job_id: 'first', created_at: '2026-12-08T00:01:00Z', updated_at: '2026-12-08T00:02:00Z',
    status: 'succeeded', current_step: 'await_review', attempt_count: 1, cancel_requested: false,
    candidate_available: true, review_available: true,
    contract_run: { run_no: 1, review_decision: 'accepted', apply_eligible: true },
  }
  const next: ProcessingJob = { ...first, job_id: 'next', created_at: '2026-12-08T00:00:00Z',
    contract_run: { run_no: 2, review_decision: 'edited', apply_eligible: false } }
  const generic = { ...first, job_id: 'generic', contract_run: undefined }
  const otherRevision = { ...next, job_id: 'other', revision_id: 'other',
    contract_run: { run_no: 9, review_decision: null, apply_eligible: false } }
  expect(latestManagedRun([first, generic, otherRevision, next], source)).toEqual(next)
})
