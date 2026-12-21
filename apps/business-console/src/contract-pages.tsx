import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate, useParams, useSearchParams } from 'react-router-dom'
import { Badge } from '@astryxdesign/core/Badge'
import { Banner } from '@astryxdesign/core/Banner'
import { Button } from '@astryxdesign/core/Button'
import { Card } from '@astryxdesign/core/Card'
import { Collapsible } from '@astryxdesign/core/Collapsible'
import { Grid } from '@astryxdesign/core/Grid'
import { Heading } from '@astryxdesign/core/Heading'
import { HStack } from '@astryxdesign/core/HStack'
import { Link } from '@astryxdesign/core/Link'
import { MetadataList, MetadataListItem } from '@astryxdesign/core/MetadataList'
import { Selector } from '@astryxdesign/core/Selector'
import { Table, proportional } from '@astryxdesign/core/Table'
import { Text } from '@astryxdesign/core/Text'
import { TextInput } from '@astryxdesign/core/TextInput'
import { VStack } from '@astryxdesign/core/VStack'
import { ApiError } from './api'
import { Empty, ErrorState, Loading, PageHeader } from './components'
import {
  createContract, getContract, listContracts, listContractVersions, updateContract,
  type Amount, type ContractFields, type ContractFilter, type ContractStatus, type ContractSummary, type ContractVersion, type Field,
} from './contract-api'
import { ContractSource, SourcePreview, SignatureAction } from './contract-workflow'
import { applicationForVersion, fieldLabels, formatField, signatureForVersion, useCommandKey } from './contract-ui'

const statuses = [
  { value: 'all', label: 'All statuses' },
  { value: 'draft', label: 'Draft' },
  { value: 'signed', label: 'Signed' },
] as const
const currencies = [{ value: 'USD', label: 'USD' }, { value: 'CNY', label: 'CNY' }, { value: 'EUR', label: 'EUR' }]
type ContractRow = ContractSummary & Record<string, unknown>

export function ContractsPage() {
  const [search, setSearch] = useSearchParams()
  const [showCreate, setShowCreate] = useState(false)
  const rawStatus = search.get('status')
  const status = rawStatus === 'draft' || rawStatus === 'signed' ? rawStatus : undefined
  const organization = search.get('organization_unit_id') ?? ''
  const [organizationInput, setOrganizationInput] = useState(organization)
  const cursor = search.get('cursor') ?? undefined
  const filter: ContractFilter = {
    ...(status && { status }),
    ...(organization && { organization_unit_id: organization }),
    ...(cursor && { cursor }),
  }
  const query = useQuery({ queryKey: ['contracts', filter], queryFn: ({ signal }) => listContracts(filter, signal) })

  function filterPage(nextStatus: ContractStatus | undefined, nextOrganization: string) {
    const params = new URLSearchParams()
    if (nextStatus) params.set('status', nextStatus)
    if (nextOrganization) params.set('organization_unit_id', nextOrganization)
    setSearch(params)
  }

  function pageTo(nextCursor?: string) {
    const params = new URLSearchParams(search)
    if (nextCursor) params.set('cursor', nextCursor)
    else params.delete('cursor')
    setSearch(params)
  }

  return <VStack gap={4}>
    <PageHeader title="Contracts" action={<Button label="New contract" variant="primary" onClick={() => setShowCreate(true)} />} />
    {showCreate && <ContractForm onClose={() => setShowCreate(false)} />}
    <Card padding={5}>
      <VStack gap={4}>
        <form onSubmit={(event) => { event.preventDefault(); filterPage(status, organizationInput.trim()) }}>
          <HStack gap={3} wrap="wrap">
            <Selector label="Status" aria-label="Contract status" options={[...statuses]} value={status ?? 'all'}
              onChange={(value) => filterPage(value === 'draft' || value === 'signed' ? value : undefined, organization)} />
            <TextInput label="Filter by organization unit ID" value={organizationInput} onChange={setOrganizationInput} />
            <Button label="Filter" type="submit" variant="secondary" />
          </HStack>
        </form>
        {query.isPending && <Loading />}
        {query.isError && <ErrorState error={query.error} />}
        {query.data && (query.data.items.length ? <>
          <div className="hidden min-w-0 md:block">
            <Table<ContractRow> aria-label="Contract results" data={query.data.items as ContractRow[]} idKey="contract_id" density="compact" columns={[
              { key: 'title', header: 'Title', width: proportional(2),
                renderCell: (item) => <Link href={`/contracts/${item.contract_id}`}>{item.title}</Link> },
              { key: 'status', header: 'Status', renderCell: (item) => <ContractStatusBadge status={item.status} /> },
              { key: 'version_no', header: 'Version' },
              { key: 'organization_unit_id', header: 'Organization unit', width: proportional(2),
                renderCell: (item) => <span className="break-all">{item.organization_unit_id}</span> },
            ]} />
          </div>
          <ul aria-label="Contract results" className="space-y-4 md:hidden">
            {query.data.items.map((item) => <li key={item.contract_id}>
              <VStack gap={1}>
                <Link href={`/contracts/${item.contract_id}`}>{item.title}</Link>
                <HStack gap={2} wrap="wrap"><ContractStatusBadge status={item.status} /><Text>Version {item.version_no}</Text></HStack>
                <Text type="supporting">Organization unit · <span className="break-all">{item.organization_unit_id}</span></Text>
              </VStack>
            </li>)}
          </ul>
        </> : <Empty>No contracts match these filters.</Empty>)}
        <HStack gap={2} wrap="wrap">
          {cursor && <Button label="First page" variant="secondary" onClick={() => pageTo()} />}
          {query.data?.next_cursor && <Button label="Next page" variant="secondary" onClick={() => pageTo(query.data?.next_cursor ?? undefined)} />}
        </HStack>
      </VStack>
    </Card>
  </VStack>
}

function ContractStatusBadge({ status }: { status: ContractStatus }) {
  return <Badge label={status === 'signed' ? 'Signed' : 'Draft'} />
}

function ContractForm({ current, latestRevision, onClose }: {
  current?: ContractVersion; latestRevision?: number; onClose: () => void
}) {
  const stale = current && latestRevision !== current.aggregate_version
  const navigate = useNavigate()
  const cache = useQueryClient()
  const commandKey = useCommandKey()
  const [organization, setOrganization] = useState('')
  const [title, setTitle] = useState(current?.fields.title ?? '')
  const [value, setValue] = useState(current?.fields.amount?.value ?? '')
  const [currency, setCurrency] = useState<Amount['currency']>(current?.fields.amount?.currency ?? 'USD')
  const [effective, setEffective] = useState(current?.fields.effective_on ?? '')
  const [expires, setExpires] = useState(current?.fields.expires_on ?? '')
  const mutation = useMutation({
    mutationFn: (fields: ContractFields) => {
      if (current) {
        const body = { ...fields, expected_version: current.aggregate_version }
        return updateContract(current.contract_id, body, commandKey(body))
      }
      const body = { ...fields, organization_unit_id: organization.trim() }
      return createContract(body, commandKey(body))
    },
    onError: (error) => {
      if (current && error instanceof ApiError && error.status === 409) {
        void cache.invalidateQueries({ queryKey: ['contract', current.contract_id] })
      }
    },
    onSuccess: (saved) => {
      void cache.invalidateQueries({ queryKey: ['contracts'] })
      void cache.invalidateQueries({ queryKey: ['contract', saved.contract_id] })
      onClose()
      if (!current) void navigate(`/contracts/${saved.contract_id}`)
    },
  })
  return <Card padding={5}>
    <form onSubmit={(event) => {
      event.preventDefault()
      if (stale || mutation.isPending || !title.trim() || (!current && !organization.trim())) return
      mutation.mutate({ title: title.trim(), amount: value.trim() ? { value: value.trim(), currency } : null,
        effective_on: effective || null, expires_on: expires || null })
    }}>
      <VStack gap={4}>
        <Heading level={2}>{current ? 'Edit draft' : 'New contract'}</Heading>
        {stale && <Banner status="warning" role="alert" title="This draft is out of date"
          description={`You started on revision ${current.aggregate_version}. The record is now at revision ${latestRevision}. Copy any changes you want to keep, then cancel and reopen the draft.`} />}
        <fieldset disabled={mutation.isPending} className="min-w-0">
          <Grid columns={{ minWidth: 220, max: 2 }} gap={3}>
            {!current && <TextInput label="Organization unit ID" isRequired value={organization} onChange={setOrganization} />}
            <TextInput label="Title" isRequired value={title} onChange={setTitle} />
            <TextInput label="Amount" inputMode="decimal" value={value} onChange={setValue} />
            <Selector label="Currency" aria-label="Currency" options={currencies} value={currency}
              onChange={(next) => { if (next === 'USD' || next === 'EUR' || next === 'CNY') setCurrency(next) }} />
            <TextInput label="Effective date (YYYY-MM-DD)" value={effective} onChange={setEffective} />
            <TextInput label="Expiry date (YYYY-MM-DD)" value={expires} onChange={setExpires} />
          </Grid>
        </fieldset>
        {!stale && mutation.error && <Banner status="error" role="alert" title="Could not save draft" description={mutation.error.message} />}
        <HStack gap={2} wrap="wrap">
          <Button label="Cancel" type="button" variant="secondary" isDisabled={mutation.isPending} onClick={onClose} />
          <Button label={current ? 'Save draft' : 'Create draft'} type="submit" variant="primary" isDisabled={!!stale} isLoading={mutation.isPending} />
        </HStack>
      </VStack>
    </form>
  </Card>
}

export function ContractDetailPage() {
  const { contractId = '' } = useParams()
  return <ContractRecord key={contractId} id={contractId} />
}

function ContractRecord({ id }: { id: string }) {
  const query = useQuery({ queryKey: ['contract', id, 'detail'], queryFn: ({ signal }) => getContract(id, signal) })
  const [edit, setEdit] = useState<ContractVersion>()
  if (query.isPending) return <Loading />
  if (query.isError) return <ErrorState error={query.error} />
  const record = query.data
  const signature = signatureForVersion(record)
  const application = applicationForVersion(record)
  return <VStack gap={4}>
    <Link href="/contracts">All contracts</Link>
    <PageHeader title={record.fields.title} description={`Version ${record.version_no} · record revision ${record.aggregate_version}`}
      action={<ContractStatusBadge status={record.status} />} />
    <Card padding={5}>
      <VStack gap={3}>
        <Heading level={2}>Official fields</Heading>
        <Fields version={record} />
        {application && <Text>Candidate applied to version {record.version_no} · {application.labels}</Text>}
        {signature && <Text>Signature recorded for version {record.version_no} by {signature.signed_by} on {new Date(signature.signed_at).toLocaleString()}</Text>}
        {record.status === 'draft' && <HStack gap={2} wrap="wrap">
          <Button label="Edit draft" variant="secondary" isDisabled={!!edit} onClick={() => setEdit((open) => open ?? record)} />
          {record.source && record.linked_source?.revision_id === record.source.revision_id && <SignatureAction record={record} />}
        </HStack>}
      </VStack>
    </Card>
    {edit && record.status === 'draft' && <ContractForm current={edit} latestRevision={record.aggregate_version} onClose={() => setEdit(undefined)} />}
    <ContractSource record={record} />
    <ContractHistory id={id} />
  </VStack>
}

function Fields({ version }: { version: ContractVersion }) {
  return <MetadataList>
    {(Object.keys(fieldLabels) as Field[]).map((field) => <MetadataListItem key={field} label={fieldLabels[field]}>
      <span className="break-words">{formatField(version.fields[field])}</span>
    </MetadataListItem>)}
  </MetadataList>
}

function ContractHistory({ id }: { id: string }) {
  const [cursor, setCursor] = useState<string>()
  const query = useQuery({ queryKey: ['contract', id, 'versions', cursor], queryFn: ({ signal }) => listContractVersions(id, cursor, signal) })
  return <Card padding={5}>
    <VStack gap={4}>
      <Heading level={2}>Version history</Heading>
      {query.isPending && <Loading />}
      {query.error && <ErrorState error={query.error} />}
      {query.isSuccess && query.data.items.map((version) => {
        const signature = signatureForVersion(version)
        const application = applicationForVersion(version)
        const label = `Version ${version.version_no} · ${version.fields.title} · ${new Date(version.recorded_at).toLocaleDateString()}`
          + (application ? ` · Candidate applied: ${application.labels}` : '')
        return <Collapsible key={version.version_no} defaultIsOpen={false}
          trigger={signature ? `Signature recorded · ${label}` : label}>
          <VStack gap={3}>
            {signature && <Text>Recorded by {signature.signed_by} on {new Date(signature.signed_at).toLocaleString()}</Text>}
            <Fields version={version} />
            {application && <Text className="break-all">
              Candidate {application.candidate_id} · revision {application.candidate_version} · review {application.review_id}
            </Text>}
            {version.source && <SourcePreview contractId={id} source={version.source} />}
          </VStack>
        </Collapsible>
      })}
      <HStack gap={2} wrap="wrap">
        {cursor && <Button label="Newest versions" variant="secondary" onClick={() => setCursor(undefined)} />}
        {query.isSuccess && query.data.next_cursor && <Button label="Older versions" variant="secondary" onClick={() => setCursor(query.data?.next_cursor ?? undefined)} />}
      </HStack>
    </VStack>
  </Card>
}
