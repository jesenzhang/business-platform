import { expect, it } from 'vitest'
import { applicationForVersion } from '../src/contract-ui'

it('only attributes applied fields to a readable version with matching source evidence', () => {
  const source = { document_id: 'doc', revision_id: 'one', content_revision: 1 }
  const title = { field: 'title' as const, revision_id: 'one', line_start: 1, line_end: 1 }
  const candidate = { candidate_id: 'c', candidate_version: 1, review_id: 'r', evidence: [title] }
  expect(applicationForVersion({ source, candidate })?.labels).toEqual('Title')
  expect(applicationForVersion({ candidate })).toBeUndefined()
  expect(applicationForVersion({ source })).toBeUndefined()
  expect(applicationForVersion({ source, candidate: { ...candidate, evidence: [] } })).toBeUndefined()
  expect(applicationForVersion({ source, candidate: { ...candidate, evidence: [title,
    { ...title, field: 'amount', revision_id: 'two' }] } })).toBeUndefined()
})
