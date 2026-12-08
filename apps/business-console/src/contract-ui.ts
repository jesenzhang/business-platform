import { useRef } from 'react'
import type { Field } from './contract-api'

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
