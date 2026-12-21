import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Banner } from '@astryxdesign/core/Banner'
import { Button } from '@astryxdesign/core/Button'
import { Card } from '@astryxdesign/core/Card'
import { CheckboxInput } from '@astryxdesign/core/CheckboxInput'
import { CodeBlock } from '@astryxdesign/core/CodeBlock'
import { Dialog, DialogHeader } from '@astryxdesign/core/Dialog'
import { FileInput } from '@astryxdesign/core/FileInput'
import { Heading } from '@astryxdesign/core/Heading'
import { HStack } from '@astryxdesign/core/HStack'
import { Text } from '@astryxdesign/core/Text'
import { VStack } from '@astryxdesign/core/VStack'
import { ApiError, getCandidate } from './api'
import { ErrorState, Loading, StatusPill } from './components'
import {
  confirmAction, extractContractFields, getLatestContractRun, linkContractSource, prepareApply, prepareSign, previewAction,
  readContractSource, reviewContractCandidate, uploadContractSource,
  type Action, type ActionPreview, type ContractDetail, type Field, type Source,
} from './contract-api'
import { applicationForVersion, fieldLabels, formatField, useCommandKey } from './contract-ui'
import type { Candidate, ProcessingJob, ReviewDecision } from './contracts'

export function SourcePreview({ contractId, source }: { contractId: string; source: Source }) {
  const [open, setOpen] = useState(false)
  return <VStack gap={2}>
    <Button label={open ? 'Hide source text' : `Preview source revision ${source.content_revision}`} variant="secondary"
      onClick={() => setOpen(!open)} />
    {open && <SourceText contractId={contractId} source={source} />}
  </VStack>
}

function SourceText({ contractId, source }: { contractId: string; source: Source }) {
  const text = useQuery({
    queryKey: ['contract', contractId, 'source-text', source.document_id, source.revision_id],
    queryFn: ({ signal }) => readContractSource(contractId, source, signal),
    gcTime: 0,
    retry: false,
  })
  if (text.isPending) return <Loading />
  if (text.isError) return <ErrorState error={text.error} />
  return <CodeBlock code={text.data} language="text" title={`Document revision ${source.content_revision}`}
    hasLineNumbers maxHeight={320} width="100%" />
}

export function ContractSource({ record }: { record: ContractDetail }) {
  const source = record.linked_source
  return <Card padding={5}>
    <VStack gap={4}>
      <Heading level={2}>Contract document</Heading>
      {source ? <VStack gap={3}>
        <Text>Linked revision {source.content_revision} · <span className="break-all">{source.document_id}</span></Text>
        <SourcePreview key={source.revision_id} contractId={record.contract_id} source={source} />
      </VStack> : <Text type="supporting">No accessible document is linked.</Text>}
      {record.status === 'draft' && <UploadSource key={`upload:${source?.revision_id ?? 'unlinked'}`} record={record} />}
      {record.status === 'draft' && source
        && <Extraction key={source.revision_id} record={record} source={source} />}
    </VStack>
  </Card>
}

function UploadSource({ record }: { record: ContractDetail }) {
  const id = record.contract_id
  const cache = useQueryClient()
  const uploadKey = useCommandKey()
  const linkKey = useCommandKey()
  const [file, setFile] = useState<File | null>(null)
  const upload = useMutation({ mutationFn: (selected: File) =>
    uploadContractSource(id, selected, uploadKey(id, selected)) })
  const link = useMutation({
    mutationFn: (source: Source) => {
      const version = record.aggregate_version
      return linkContractSource(id, source, version, linkKey({ source, version }))
    },
    onSuccess: () => { void cache.invalidateQueries({ queryKey: ['contract', id] }) },
    onError: (error) => {
      if (error instanceof ApiError && error.status === 409) void cache.invalidateQueries({ queryKey: ['contract', id, 'detail'] })
    },
  })
  const busy = upload.isPending || link.isPending
  return <VStack gap={2}>
    <FileInput label="Source file" value={file} isDisabled={busy}
      accept=".txt,.md,.markdown,.json,text/plain,text/markdown,application/json"
      maxSize={10 * 1024 * 1024} description="TXT, Markdown, or JSON up to 10 MiB."
      onChange={(selection) => {
        upload.reset()
        link.reset()
        setFile(selection instanceof File ? selection : null)
      }} />
    {upload.data && <Text>Uploaded revision {upload.data.content_revision}. Link it to use it as the contract source.</Text>}
    <HStack gap={2} wrap="wrap">
      <Button label="Upload document" variant="secondary" isDisabled={!file || busy || Boolean(upload.data)}
        isLoading={upload.isPending} onClick={() => { if (file) upload.mutate(file) }} />
      {upload.data && !link.isSuccess && <Button label="Link uploaded revision" variant="primary"
        isDisabled={busy} isLoading={link.isPending} onClick={() => { if (upload.data) link.mutate(upload.data) }} />}
    </HStack>
    {upload.error && <ErrorState error={upload.error} />}
    {link.error && <ErrorState error={link.error} />}
  </VStack>
}

const activeStates = ['queued', 'running', 'waiting_for_ai']

function Extraction({ record, source }: { record: ContractDetail; source: Source }) {
  const cache = useQueryClient()
  const key = useCommandKey()
  const [attempt, setAttempt] = useState(0)
  const jobsKey = ['contract', record.contract_id, 'source-jobs', source.document_id, source.revision_id]
  const jobs = useQuery({
    queryKey: jobsKey,
    queryFn: ({ signal }) => getLatestContractRun(record.contract_id, source, signal),
    retry: false,
    refetchInterval: (query) => {
      const latest = query.state.data
      return latest && activeStates.includes(latest.status) ? 1200 : 10000
    },
  })
  const start = useMutation({
    mutationFn: () => extractContractFields(source, key({ source, attempt })),
    onSuccess: async () => {
      await cache.invalidateQueries({ queryKey: jobsKey })
      setAttempt((previous) => previous + 1)
    },
  })
  const latest = jobs.isSuccess ? jobs.data : undefined
  const refreshJobs = () => cache.invalidateQueries({ queryKey: jobsKey })
  const canRetry = latest && (['failed', 'rejected', 'cancelled'].includes(latest.status)
    || (latest.status === 'succeeded' && Boolean(latest.contract_run?.review_decision) && !latest.contract_run?.apply_eligible))
  return <VStack gap={3}>
    <Heading level={3}>Extraction and review</Heading>
    {jobs.isPending && <Loading />}
    {jobs.error && <ErrorState error={jobs.error} />}
    {!latest && jobs.isSuccess && <Button label="Extract contract fields" variant="secondary" isLoading={start.isPending}
      isDisabled={start.isPending} onClick={() => start.mutate()} />}
    {start.error && <ErrorState error={start.error} />}
    {latest && <VStack gap={2} key={latest.job_id}>
      <StatusPill value={latest.status} />
      {latest.failure_code && <Text type="supporting">{latest.failure_code}</Text>}
      {latest.contract_run?.review_decision && <Text>Candidate {latest.contract_run.review_decision}</Text>}
      {canRetry && <Button label="Run extraction again" variant="secondary" isLoading={start.isPending}
        isDisabled={start.isPending} onClick={() => start.mutate()} />}
      {latest.candidate_available && <CandidatePanel record={record} job={latest} source={source} refreshJobs={refreshJobs} />}
    </VStack>}
  </VStack>
}

function object(value: unknown): Record<string, unknown> | undefined {
  return value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : undefined
}

function evidenceFor(candidate: Candidate, field: Field, source: Source) {
  const evidence = candidate.evidence.find((reference) =>
    reference.field === field && object(reference.source)?.content_revision === source.content_revision)
  const location = object(evidence?.source)
  if (typeof location?.line_start !== 'number' || typeof location.line_end !== 'number') return undefined
  return `Lines ${location.line_start}–${location.line_end}`
}

function CandidatePanel({ record, job, source, refreshJobs }: {
  record: ContractDetail; job: ProcessingJob; source: Source; refreshJobs: () => Promise<unknown>
}) {
  const query = useQuery({
    queryKey: ['contract', record.contract_id, 'candidate', job.job_id],
    queryFn: () => getCandidate(job.job_id),
    retry: false,
  })
  if (query.isPending) return <Loading />
  if (query.isError) return <VStack gap={2}>
    <Banner status="error" title="Couldn’t load the candidate." description={query.error.message} />
    <Text type="supporting">Reloading reads the existing candidate without running extraction again.</Text>
    <Button label="Reload candidate" variant="secondary" isLoading={query.isFetching}
      isDisabled={query.isFetching} onClick={() => { void query.refetch() }} />
  </VStack>
  if (query.data.content_revision !== source.content_revision) return <Text>The candidate belongs to a different document revision.</Text>
  return <CandidateReview key={`${query.data.candidate_id}:${query.data.version}`} contract={record}
    candidate={query.data} job={job} source={source} refreshJobs={refreshJobs} />
}

function CandidateReview({ contract, candidate, job, source, refreshJobs }: {
  contract: ContractDetail; candidate: Candidate; job: ProcessingJob; source: Source; refreshJobs: () => Promise<unknown>
}) {
  const key = useCommandKey()
  const [selected, setSelected] = useState<Field[]>([])
  const [applied, setApplied] = useState(false)
  const review = useMutation({
    mutationFn: (decision: ReviewDecision) =>
      reviewContractCandidate(job.job_id, candidate.version, decision, key(decision)),
    onSuccess: refreshJobs,
    onError: (error) => { if (error instanceof ApiError && error.status === 409) void refreshJobs() },
  })
  const fields = object(candidate.payload.fields)
  const available = (Object.keys(fieldLabels) as Field[]).flatMap((field) => {
    const lines = evidenceFor(candidate, field, source)
    const raw = field === 'title' ? candidate.payload.title : fields?.[field]
    const current = contract.fields[field]
    // Both APIs return canonical dates and decimal strings. Compare values, never formatted placeholders.
    const matches = field === 'amount'
      ? !!contract.fields.amount && object(raw)?.currency === contract.fields.amount.currency
        && object(raw)?.value === contract.fields.amount.value
      : raw === current
    return lines && raw != null ? [{ field, lines, value: formatField(raw), matches }] : []
  })
  const unchanged = selected.length > 0 && selected.every((field) =>
    available.some((entry) => entry.field === field && entry.matches))
  const application = applicationForVersion(contract)
  const appliedToCurrentVersion = application?.candidate_id === candidate.candidate_id
    && application.candidate_version === candidate.version && contract.source?.revision_id === source.revision_id
  const canPrepare = !applied && !appliedToCurrentVersion && job.contract_run?.review_decision === 'accepted' && job.contract_run.apply_eligible
  const canReview = job.status === 'waiting_for_review' && !review.data && job.contract_run?.review_decision === null
  return <VStack gap={3}>
    <Text type="supporting">Candidate version {candidate.version} · document revision {source.content_revision}</Text>
    {!available.length && <Text>No verified fields were extracted.</Text>}
    {available.map(({ field, lines, value }) => <VStack key={field} gap={1}>
      {canPrepare ? <CheckboxInput label={`Apply ${fieldLabels[field].toLowerCase()}`}
        value={selected.includes(field)} onChange={(checked) => {
          setSelected((previous) => checked ? [...previous, field] : previous.filter((entry) => entry !== field))
        }} /> : <Text>{fieldLabels[field]}</Text>}
      <Text><span className="break-words">{value}</span> · {lines}</Text>
    </VStack>)}
    {canReview && <HStack gap={2} wrap="wrap">
      <Button label="Reject candidate" variant="secondary" isDisabled={review.isPending} onClick={() => review.mutate('rejected')} />
      <Button label="Accept candidate" variant="primary" isDisabled={review.isPending} onClick={() => review.mutate('accepted')} />
    </HStack>}
    {review.error && <ErrorState error={review.error} />}
    {appliedToCurrentVersion && <Banner status="success" title="Candidate applied" description={`Version ${contract.version_no}: ${application.labels}`} />}
    {canPrepare && unchanged && <Text type="supporting" role="status">
      Selected values already match the official fields. No application is needed.
      {contract.source?.revision_id !== source.revision_id &&
        ' To record the linked source, review it first, then use Edit draft to save a new draft version.'}
    </Text>}
    {canPrepare && <ApprovalAction action="apply" record={contract} disabled={!selected.length || unchanged}
      prepare={(commandKey) => prepareApply(contract.contract_id, {
        job_id: job.job_id, candidate_id: candidate.candidate_id, candidate_version: candidate.version,
        selected_fields: [...selected].sort(),
      }, contract.aggregate_version, commandKey)}
      intent={{ selected: [...selected].sort(), version: contract.aggregate_version }}
      onConfirmed={() => setApplied(true)} />}
  </VStack>
}

export function SignatureAction({ record }: { record: ContractDetail }) {
  return <ApprovalAction action="sign" record={record} intent={record.aggregate_version}
    prepare={(key) => prepareSign(record.contract_id, record.version_no, record.aggregate_version, key)} />
}

function hasStaleApprovalInput(error: Error) {
  return error instanceof ApiError && ['CANDIDATE_STALE', 'CONTRACT_VERSION_CONFLICT', 'CONTENT_REVISION_MISMATCH',
    'AUTHORITY_STATE_CHANGED', 'SIGNED_VERSION_IMMUTABLE', 'APPLY_ALREADY_COMMITTED'].includes(error.code)
}

function ApprovalAction({ action, record, intent, prepare, disabled, onConfirmed }: {
  action: Action
  record: ContractDetail
  intent: unknown
  prepare: (key: string) => ReturnType<typeof prepareSign>
  disabled?: boolean
  onConfirmed?: () => void
}) {
  const cache = useQueryClient()
  const [id, setId] = useState<string>()
  const [attempt, setAttempt] = useState(0)
  const key = useCommandKey()
  const refreshOnStale = (error: Error) => {
    if (hasStaleApprovalInput(error)) void cache.invalidateQueries({ queryKey: ['contract', record.contract_id] })
  }
  const mutation = useMutation({
    mutationFn: () => prepare(key({ intent, attempt })),
    onSuccess: (result) => setId(result.preparation_id),
    onError: refreshOnStale,
  })
  const close = () => {
    setId(undefined)
    setAttempt((previous) => previous + 1)
    mutation.reset()
  }
  return <VStack gap={2}>
    <Button label={action === 'apply' ? 'Preview selected changes' : 'Prepare signature record'} variant="secondary"
      isDisabled={disabled || mutation.isPending || Boolean(id)} isLoading={mutation.isPending} onClick={() => mutation.mutate()} />
    {mutation.error && <ErrorState error={mutation.error} />}
    {id && <ApprovalDialog key={id} action={action} contractId={record.contract_id} preparationId={id}
      onClose={close} onConfirmed={onConfirmed} onError={refreshOnStale} />}
  </VStack>
}

function ApprovalDialog({ action, contractId, preparationId, onClose, onConfirmed, onError }: {
  action: Action; contractId: string; preparationId: string; onClose: () => void; onConfirmed?: () => void;
  onError: (error: Error) => void
}) {
  const cache = useQueryClient()
  const [confirmationKey] = useState(() => crypto.randomUUID())
  const preview = useQuery({
    queryKey: ['contract', contractId, 'approval-preview', action, preparationId],
    queryFn: async ({ signal }) => {
      try {
        return await previewAction(contractId, action, preparationId, signal)
      } catch (error) {
        if (error instanceof Error) onError(error)
        throw error
      }
    },
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })
  const confirm = useMutation({
    mutationFn: async ({ version_no, expected_version, preview_digest, confirmation_nonce }: ActionPreview) => {
      const receipt = await confirmAction(contractId, action, preparationId,
        { expected_version, preview_digest, confirmation_nonce }, confirmationKey)
      // A successful HTTP status can still arrive with a lost or incomplete response body.
      if (receipt?.contract_id !== contractId || receipt.aggregate_version !== expected_version + 1
        || receipt.version_no !== (action === 'apply' ? version_no + 1 : version_no)) {
        throw new Error('Unverified confirmation response')
      }
    },
    onError,
    onSuccess: () => {
      onConfirmed?.()
      onClose()
      void cache.invalidateQueries({ queryKey: ['contract', contractId] })
      void cache.invalidateQueries({ queryKey: ['contracts'] })
    },
  })
  const data = preview.data
  const unknown = confirm.isError && (!(confirm.error instanceof ApiError) || confirm.error.status >= 500
    || confirm.error.status === 408)
  function closeDialog() {
    onClose()
    if (unknown) {
      // These GETs show the authorized state, not a receipt for this particular command.
      void cache.invalidateQueries({ queryKey: ['contract', contractId, 'detail'] })
      void cache.invalidateQueries({ queryKey: ['contract', contractId, 'versions'] })
    }
  }
  const title = action === 'apply' ? 'Confirm field changes' : 'Confirm signature record'
  return <Dialog isOpen purpose="form" width="34rem"
    onOpenChange={(open) => { if (!open && !confirm.isPending) closeDialog() }}>
    <DialogHeader title={title} />
    <VStack gap={4}>
      {preview.isPending && <Loading />}
      {preview.error && <ErrorState error={preview.error} />}
      {data && <>
        <Text>Contract version {data.version_no} · expires {new Date(data.expires_at).toLocaleTimeString()}</Text>
        {data.impact.kind === 'apply' ? <ul className="list-disc space-y-2 pl-5">
          {data.impact.changes.map((change) => <li key={change.field} className="break-words">
            {fieldLabels[change.field]} · {formatField(change.from)} → {formatField(change.to)}
            <Text as="span" type="supporting"> · Lines {change.evidence.line_start}–{change.evidence.line_end}</Text>
          </li>)}
        </ul> : <Text>Record a completed signing for this version. The signed version and its source will become read-only.</Text>}
      </>}
      {unknown ? <>
        <Banner role="alert" status="warning" title="Confirmation outcome unknown"
          description="Check the official fields and version history before trying again. Checking does not resubmit your request." />
        <Button label="Check official record" variant="primary" onClick={closeDialog} />
      </> : <>
        {confirm.error && <ErrorState error={confirm.error} />}
        <HStack gap={2} wrap="wrap">
          <Button label="Cancel" variant="secondary" isDisabled={confirm.isPending} onClick={onClose} />
          <Button label={action === 'apply' ? 'Confirm and apply' : 'Record signature'} variant="primary"
            isDisabled={!data || preview.isError || confirm.isPending} isLoading={confirm.isPending} onClick={() => { if (data) confirm.mutate(data) }} />
        </HStack>
      </>}
    </VStack>
  </Dialog>
}
