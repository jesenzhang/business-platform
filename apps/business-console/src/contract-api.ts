import { apiFetch, apiText } from './api'
import type { Page, ProcessingJob, ReviewDecision, ReviewResult } from './contracts'

export type ContractStatus = 'draft' | 'signed'
export type Amount = { value: string; currency: 'CNY' | 'EUR' | 'USD' }
export type ContractFields = {
  title: string
  amount: Amount | null
  effective_on: string | null
  expires_on: string | null
}
export type Field = keyof ContractFields
export type Source = { document_id: string; revision_id: string; content_revision: number }
type ContractRevision = { contract_id: string; aggregate_version: number; version_no: number }
export type ContractSummary = ContractRevision & {
  organization_unit_id: string
  status: ContractStatus
  title: string
  created_at: string
}
export type ContractVersion = ContractRevision & {
  organization_unit_id: string
  status: ContractStatus
  fields: ContractFields
  recorded_at: string
  source?: Source
  candidate?: {
    candidate_id: string; candidate_version: number; review_id: string
    evidence: Array<EvidenceLocation & { field: Field }>
  }
  signature?: { version_no: number; signed_at: string; signed_by: string }
}
export type ContractDetail = ContractVersion & { linked_source?: Source }
export type ContractFilter = { status?: ContractStatus; organization_unit_id?: string; cursor?: string }
export type Action = 'apply' | 'sign'
type EvidenceLocation = { revision_id: string; line_start: number; line_end: number }
type FieldChange = { field: Field; from: string | Amount | null; to: string | Amount | null; evidence: EvidenceLocation }
export type ActionPreview = {
  preparation_id: string
  action: Action
  contract_id: string
  version_no: number
  expected_version: number
  risk: 'high'
  expires_at: string
  preview_digest: string
  confirmation_nonce: string
  impact:
    | { kind: 'apply'; candidate_id: string; candidate_version: number; review_id: string; changes: FieldChange[] }
    | { kind: 'sign'; revision_id: string; from: 'draft'; to: 'signed' }
}
type Apply = { job_id: string; candidate_id: string; candidate_version: number; selected_fields: Field[] }
type Preparation = { preparation_id: string; expires_at: string }
type Confirmation = Pick<ActionPreview, 'expected_version' | 'preview_digest' | 'confirmation_nonce'>

const collection = '/api/v1/contracts'
const contract = (id: string) => `${collection}/${encodeURIComponent(id)}`
const actions = (id: string, action: Action) => `${contract(id)}/${action === 'apply' ? 'candidate-applications' : 'signatures'}`
const jsonWrite = <T>(path: string, body: object, key: string, method: 'POST' | 'PATCH' = 'POST') =>
  apiFetch<T>(path, {
    method,
    body: JSON.stringify(body),
    headers: { 'Content-Type': 'application/json', 'Idempotency-Key': key },
  })

export const listContracts = (filter: ContractFilter, signal: AbortSignal) =>
  apiFetch<Page<ContractSummary>>(`${collection}?${new URLSearchParams(filter)}`, { signal })
export const getContract = (id: string, signal: AbortSignal) => apiFetch<ContractDetail>(contract(id), { signal })
export const listContractVersions = (id: string, cursor: string | undefined, signal: AbortSignal) =>
  apiFetch<Page<ContractVersion>>(`${contract(id)}/versions${cursor ? `?cursor=${encodeURIComponent(cursor)}` : ''}`, { signal })
export const createContract = (body: ContractFields & { organization_unit_id: string }, key: string) =>
  jsonWrite<ContractRevision>(collection, body, key)
export const updateContract = (id: string, body: ContractFields & { expected_version: number }, key: string) =>
  jsonWrite<ContractRevision>(`${contract(id)}/draft`, body, key, 'PATCH')
export function uploadContractSource(id: string, file: File, key: string) {
  const form = new FormData()
  const extension = file.name.split('.').pop()?.toLowerCase()
  const mediaTypes: Record<string, string> = { txt: 'text/plain', md: 'text/markdown', markdown: 'text/markdown', json: 'application/json' }
  const type = extension ? mediaTypes[extension] : undefined
  form.append('file', type ? new Blob([file], { type }) : file, file.name)
  return apiFetch<Source>(`${contract(id)}/documents/upload`, {
    method: 'POST',
    body: form,
    headers: { 'Idempotency-Key': key },
  })
}
export const linkContractSource = (id: string, source: Source, expected_version: number, key: string) =>
  jsonWrite<ContractRevision>(`${contract(id)}/document-link`, { ...source, expected_version }, key)
export const readContractSource = (id: string, source: Source, signal: AbortSignal) =>
  apiText(`${contract(id)}/documents/${encodeURIComponent(source.document_id)}/revisions/${encodeURIComponent(source.revision_id)}/preview`, signal)
export const getLatestContractRun = (id: string, source: Source, signal: AbortSignal) =>
  apiFetch<ProcessingJob | null>(`${contract(id)}/documents/${encodeURIComponent(source.document_id)}/revisions/${encodeURIComponent(source.revision_id)}/latest-run`, {
    cache: 'no-store', signal,
  })
export const extractContractFields = (source: Source, key: string) =>
  jsonWrite<ProcessingJob>(`/api/v1/documents/${encodeURIComponent(source.document_id)}/processing-jobs`, {
    content_revision: source.content_revision,
  }, key)
export const reviewContractCandidate = (jobId: string, candidate_version: number, decision: ReviewDecision, key: string) =>
  jsonWrite<ReviewResult>(`/api/v1/processing-jobs/${encodeURIComponent(jobId)}/review`, { decision, candidate_version }, key)
export const prepareApply = (id: string, input: Apply, expected_version: number, key: string) =>
  jsonWrite<Preparation>(actions(id, 'apply'), { ...input, expected_version }, key)
export const prepareSign = (id: string, version_no: number, expected_version: number, key: string) =>
  jsonWrite<Preparation>(actions(id, 'sign'), { version_no, expected_version }, key)
export const previewAction = (id: string, action: Action, preparation: string, signal: AbortSignal) =>
  apiFetch<ActionPreview>(`${actions(id, action)}/${encodeURIComponent(preparation)}`, { cache: 'no-store', signal })
export const confirmAction = (id: string, action: Action, preparation: string, body: Confirmation, key: string) =>
  jsonWrite<ContractRevision>(`${actions(id, action)}/${encodeURIComponent(preparation)}/confirm`, body, key)
