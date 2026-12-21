import { useRef } from 'react'
import type { ContractVersion, Field } from './contract-api'

// Status describes the aggregate even for earlier versions. Only the attached
// signature identifies a recorded signing, not the legal signatory.
export function signatureForVersion({ signature, status, version_no }: Pick<ContractVersion, 'signature' | 'status' | 'version_no'>) {
  return status === 'signed' && signature && signature.version_no === version_no ? signature : undefined
}

export const fieldLabels: Record<Field, string> = {
  title: 'Title',
  amount: 'Amount',
  effective_on: 'Effective date',
  expires_on: 'Expiry date',
}

// Official version evidence covers only the fields actually applied, not every extraction result.
export function applicationForVersion({ source, candidate }: Pick<ContractVersion, 'source' | 'candidate'>) {
  if (!source || !candidate?.candidate_id || !candidate.review_id || !candidate.evidence?.length) return
  if (candidate.evidence.some((row) => row.revision_id !== source.revision_id || !Object.hasOwn(fieldLabels, row.field))) return
  return { ...candidate, labels: candidate.evidence.map((row) => fieldLabels[row.field]).join(', ') }
}

export function formatField(value: unknown): string {
  if (typeof value === 'string') return value
  if (value && typeof value === 'object' && 'value' in value && 'currency' in value
    && typeof value.value === 'string' && typeof value.currency === 'string') {
    return `${value.currency} ${value.value}`
  }
  return '—'
}

export function useCommandKey() {
  const previous = useRef<{ input: string; file?: File; key: string }>(undefined)
  return (body: unknown, file?: File) => {
    const input = JSON.stringify(body)
    if (previous.current?.input === input && previous.current.file === file) return previous.current.key
    const key = crypto.randomUUID()
    previous.current = { input, file, key }
    return key
  }
}
