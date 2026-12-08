import { useRef } from 'react'
import type { Field, Source } from './contract-api'
import type { ProcessingJob } from './contracts'

export const fieldLabels: Record<Field, string> = {
  title: 'Title',
  amount: 'Amount',
  effective_on: 'Effective date',
  expires_on: 'Expiry date',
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

export function latestManagedRun(jobs: ProcessingJob[] | undefined, source: Source) {
  let latest: ProcessingJob | undefined
  for (const job of jobs ?? []) {
    if (!job.contract_run || job.revision_id !== source.revision_id || job.content_revision !== source.content_revision) continue
    if (job.contract_run.run_no > (latest?.contract_run?.run_no ?? 0)) latest = job
  }
  return latest
}
