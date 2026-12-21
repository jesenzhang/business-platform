import { expect, it } from 'vitest'
import { signatureForVersion } from '../src/contract-ui'

it('ties a signature record to a single sealed snapshot, not aggregate status', () => {
  const signature = { version_no: 3, signed_at: '2026-01-01T10:00:00Z', signed_by: 'recorder' }
  expect(signatureForVersion({ status: 'signed', version_no: 3, signature })).toEqual(signature)
  expect(signatureForVersion({ status: 'signed', version_no: 2 })).toBeUndefined()
  expect(signatureForVersion({ status: 'signed', version_no: 1, signature })).toBeUndefined()
  expect(signatureForVersion({ status: 'draft', version_no: 3, signature })).toBeUndefined()
})
