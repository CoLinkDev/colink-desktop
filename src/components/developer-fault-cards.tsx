import { useState, type PropsWithChildren, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { invoke } from '@tauri-apps/api/core'
import { toast } from 'sonner'

import { useAppState } from '../hooks/use-app-state'
import { filterRemotePeerDevices, restErrorLabel, tunnelOperations } from '../lib/developer-labels'
import type { NodeFault, SendFault, ServerFault, ServerFaultError, StreamFault, TunnelRestFault } from '../lib/types'
import { cn } from '../lib/utils'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Select } from './ui/select'

const restErrors: TunnelRestFault['error'][] = [
  'code7001',
  'code7003',
  'code7005',
  'code7006',
  'code7007',
  'code7008',
  'code2020',
  'code2021',
  'code2022',
  'http503',
  'bare404',
  'invalidResponse',
]
const closeCodes = [1000, 1003, 1008, 1009, 4001, 4002, 4003, 4004, 4005, 4006, 4007, 4008, 4009]

export function DeveloperFaultCards() {
  const { t } = useTranslation()
  const { developer: { faults }, updateDeveloperFaults, device, devices } = useAppState()
  const peerDevices = filterRemotePeerDevices(devices, device?.deviceId)
  const [peer, setPeer] = useState('')

  async function save(next: typeof faults) {
    try {
      await updateDeveloperFaults(next)
    } catch {
      toast.error(t('common.requestFailed'))
    }
  }

  async function disconnect(transport: string) {
    try {
      const count = await invoke<number>('disconnect_developer_transport', { transport, deviceId: peer || null })
      toast.success(t('developerPage.disconnected', { count }))
    } catch {
      toast.error(t('common.requestFailed'))
    }
  }

  return (
    <>
      <div className="text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
        {t('developerPage.faultIntro')}
      </div>

      <div className="grid gap-3">
        <TransportCard
          headerAction={(
            <div className="flex flex-wrap items-center gap-2">
              <Select
                ariaLabel={t('developer.allPeers')}
                className="w-40"
                onValueChange={setPeer}
                options={[
                  { value: '', label: t('developer.allPeers') },
                  ...peerDevices.map((item) => ({ value: item.deviceId, label: item.name })),
                ]}
                value={peer}
              />
              <Button onClick={() => { void disconnect('lan') }} size="sm" variant="secondary">
                {t('developerPage.disconnect')}
              </Button>
            </div>
          )}
          title={t('developerPage.cat_lan')}
          transport="lan"
        >
          <SendEditor current={faults.lan.send} onSave={(send) => save({ ...faults, lan: { ...faults.lan, send } })} />
          <StreamEditor current={faults.lan.stream} onSave={(stream) => save({ ...faults, lan: { ...faults.lan, stream } })} />
          <BandwidthEditor
            current={faults.lan.bandwidthKbps}
            onSave={(bandwidthKbps) => save({ ...faults, lan: { ...faults.lan, bandwidthKbps } })}
          />
        </TransportCard>

        <TransportCard
          headerAction={(
            <Button onClick={() => { void disconnect('cloud') }} size="sm" variant="secondary">
              {t('developerPage.disconnect')}
            </Button>
          )}
          title={t('developerPage.cat_cloud')}
          transport="cloud"
        >
          <SendEditor current={faults.cloud.send} onSave={(send) => save({ ...faults, cloud: { send } })} />
        </TransportCard>

        <TransportCard title={t('developerPage.cat_tunnel')} transport="tunnel">
          <RestEditor current={faults.tunnel.rest} onSave={(rest) => save({ ...faults, tunnel: { ...faults.tunnel, rest } })} />
          <NodeEditor current={faults.tunnel.node} onSave={(node) => save({ ...faults, tunnel: { ...faults.tunnel, node } })} />
          <StreamEditor
            current={faults.tunnel.stream}
            onSave={(stream) => save({ ...faults, tunnel: { ...faults.tunnel, stream } })}
          />
          <BandwidthEditor
            current={faults.tunnel.bandwidthKbps}
            onSave={(bandwidthKbps) => save({ ...faults, tunnel: { ...faults.tunnel, bandwidthKbps } })}
          />
        </TransportCard>

        <TransportCard title={t('developerPage.cat_server')} transport="server">
          <ServerEditor current={faults.server} onSave={(server) => save({ ...faults, server })} />
        </TransportCard>
      </div>
    </>
  )
}

function TransportCard({
  transport,
  title,
  headerAction,
  children,
}: PropsWithChildren<{ transport: string; title: string; headerAction?: ReactNode }>) {
  const { t } = useTranslation()
  return (
    <div className="grid scroll-mt-5 gap-4 rounded-lg border bg-[hsl(var(--panel))] p-4" id={`fault-${transport}`}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="text-[13px] font-semibold text-[hsl(var(--text))]">{title}</div>
        {headerAction}
      </div>
      <p className="text-[12px] leading-relaxed text-[hsl(var(--muted))]">
        {t(`developerPage.${transport}Desc`)}
      </p>
      {children}
    </div>
  )
}

function FaultEditor({
  title,
  current,
  onEnable,
  onDisable,
  children,
}: PropsWithChildren<{
  title: string
  current: { remaining?: number; fired: number; repeat?: string } | null
  onEnable: () => Promise<void>
  onDisable: () => Promise<void>
}>) {
  const { t } = useTranslation()
  const [busy, setBusy] = useState(false)
  const exhausted = Boolean(current && (current.remaining === 0 || (current.repeat === 'once' && current.fired > 0)))
  const active = Boolean(current && !exhausted)

  async function run(action: () => Promise<void>) {
    setBusy(true)
    try {
      await action()
    } finally {
      setBusy(false)
    }
  }

  const statusText = !current
    ? t('developerPage.off')
    : exhausted
      ? t('developerPage.exhausted', { count: current.fired })
      : current.remaining === undefined
        ? t('developerPage.fired', { count: current.fired })
        : t('developerPage.armed', { count: current.remaining, fired: current.fired })

  return (
    <fieldset className="grid gap-3 border-t pt-4 disabled:opacity-60" disabled={busy}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="text-[13px] font-medium text-[hsl(var(--text))]">{title}</div>
        <span
          aria-live="polite"
          className={cn(
            'rounded-full border px-2.5 py-0.5 text-[11px] font-medium',
            active
              ? 'border-[hsl(var(--accent)/0.3)] bg-[hsl(var(--accent)/0.08)] text-[hsl(var(--text))]'
              : exhausted
                ? 'bg-[hsl(var(--panel-2))] text-[hsl(var(--muted))]'
                : 'text-[hsl(var(--muted))]',
          )}
        >
          {statusText}
        </span>
      </div>
      <div className="flex flex-wrap items-end gap-3">{children}</div>
      <div className="flex items-center gap-2">
        <Button onClick={() => { void run(onEnable) }} size="sm">
          {t(current ? 'developerPage.update' : 'developerPage.enable')}
        </Button>
        {current && (
          <Button onClick={() => { void run(onDisable) }} size="sm" variant="secondary">
            {t('developerPage.disable')}
          </Button>
        )}
      </div>
    </fieldset>
  )
}

function FieldLabel({ label, children }: PropsWithChildren<{ label: string }>) {
  return (
    <label className="grid gap-1.5 text-[11px] font-medium text-[hsl(var(--muted))]">
      <span>{label}</span>
      {children}
    </label>
  )
}

function NumberField({ label, value, onChange, min = 1 }: { label: string; value: number; min?: number; onChange: (value: number) => void }) {
  return (
    <FieldLabel label={label}>
      <Input
        className="w-28"
        min={min}
        onChange={(e) => onChange(Math.max(min, Number(e.target.value) || min))}
        type="number"
        value={value}
      />
    </FieldLabel>
  )
}

function SendEditor({ current, onSave }: { current: SendFault | null; onSave: (value: SendFault | null) => Promise<void> }) {
  const { t } = useTranslation()
  const [prefix, setPrefix] = useState(current?.prefix ?? '')
  const [count, setCount] = useState(current?.remaining || 1)
  return (
    <FaultEditor
      current={current}
      onDisable={() => onSave(null)}
      onEnable={() => onSave({ prefix, remaining: count, fired: 0 })}
      title={t('developerPage.send')}
    >
      <FieldLabel label={t('developerPage.prefix')}>
        <Input className="w-48" onChange={(e) => setPrefix(e.target.value)} placeholder="file.v4." value={prefix} />
      </FieldLabel>
      <NumberField label={t('developerPage.count')} onChange={setCount} value={count} />
    </FaultEditor>
  )
}

function StreamEditor({ current, onSave }: { current: StreamFault | null; onSave: (value: StreamFault | null) => Promise<void> }) {
  const { t } = useTranslation()
  const [trigger, setTrigger] = useState(current?.afterSeconds ? 'seconds' : 'mb')
  const [amount, setAmount] = useState(current?.afterSeconds ?? (current?.afterBytes ? current.afterBytes / 1048576 : 5))
  const [repeat, setRepeat] = useState<StreamFault['repeat']>(current?.repeat ?? 'once')
  return (
    <FaultEditor
      current={current}
      onDisable={() => onSave(null)}
      onEnable={() =>
        onSave({
          afterBytes: trigger === 'mb' ? Math.round(amount * 1048576) : null,
          afterSeconds: trigger === 'seconds' ? Math.round(amount) : null,
          repeat,
          fired: 0,
        })}
      title={t('developerPage.stream')}
    >
      <Select
        ariaLabel={t('developerPage.stream')}
        className="w-36"
        onValueChange={setTrigger}
        options={[
          { value: 'mb', label: t('developerPage.afterMb') },
          { value: 'seconds', label: t('developerPage.afterSeconds') },
        ]}
        value={trigger}
      />
      <NumberField label={t(`developerPage.${trigger === 'mb' ? 'afterMb' : 'afterSeconds'}`)} onChange={setAmount} value={amount} />
      <Select
        ariaLabel={t('developerPage.everyAttempt')}
        className="w-32"
        onValueChange={(value) => setRepeat(value as StreamFault['repeat'])}
        options={[
          { value: 'once', label: t('developerPage.once') },
          { value: 'everyAttempt', label: t('developerPage.everyAttempt') },
        ]}
        value={repeat}
      />
    </FaultEditor>
  )
}

function BandwidthEditor({ current, onSave }: { current: number; onSave: (value: number) => Promise<void> }) {
  const { t } = useTranslation()
  const [value, setValue] = useState(current || 1024)
  return (
    <FaultEditor
      current={current ? { fired: 0 } : null}
      onDisable={() => onSave(0)}
      onEnable={() => onSave(value)}
      title={t('developerPage.bandwidth')}
    >
      <Select
        ariaLabel={t('developerPage.bandwidth')}
        className="w-36"
        onValueChange={(next) => {
          if (next !== 'custom') setValue(Number(next))
        }}
        options={[
          { value: '0', label: t('developerPage.off') },
          { value: '128', label: '128 KB/s' },
          { value: '1024', label: '1 MB/s' },
          { value: '10240', label: '10 MB/s' },
          { value: 'custom', label: t('developerPage.custom') },
        ]}
        value={[0, 128, 1024, 10240].includes(value) ? String(value) : 'custom'}
      />
      <NumberField label={t('developerPage.bandwidth')} min={0} onChange={setValue} value={value} />
    </FaultEditor>
  )
}

function RestEditor({ current, onSave }: { current: TunnelRestFault | null; onSave: (value: TunnelRestFault | null) => Promise<void> }) {
  const { t } = useTranslation()
  const [operation, setOperation] = useState<TunnelRestFault['operation']>(current?.operation ?? 'any')
  const [error, setError] = useState<TunnelRestFault['error']>(current?.error ?? 'code7007')
  const [count, setCount] = useState(current?.remaining || 1)
  return (
    <FaultEditor
      current={current}
      onDisable={() => onSave(null)}
      onEnable={() => onSave({ operation, error, remaining: count, fired: 0 })}
      title={t('developerPage.rest')}
    >
      <Select
        ariaLabel={t('developerPage.rest')}
        className="w-40"
        onValueChange={(value) => setOperation(value as TunnelRestFault['operation'])}
        options={(['availability', 'allocate', 'ticket', 'cancel', 'any'] as const).map((op) => ({
          value: op,
          label: op === 'any' ? t('developerPage.any') : tunnelOperations[op],
        }))}
        value={operation}
      />
      <Select
        ariaLabel={t('common.error')}
        className="w-64 max-w-full"
        onValueChange={(value) => setError(value as TunnelRestFault['error'])}
        options={restErrors.map((err) => ({ value: err, label: restErrorLabel(err, t) }))}
        value={error}
      />
      <NumberField label={t('developerPage.count')} onChange={setCount} value={count} />
    </FaultEditor>
  )
}

function NodeEditor({ current, onSave }: { current: NodeFault | null; onSave: (value: NodeFault | null) => Promise<void> }) {
  const { t } = useTranslation()
  const [mode, setMode] = useState(current?.closeCode ? 'paired' : 'connect')
  const [code, setCode] = useState(current?.closeCode ?? 4002)
  const [count, setCount] = useState(current?.remaining || 1)
  return (
    <FaultEditor
      current={current}
      onDisable={() => onSave(null)}
      onEnable={() => onSave({ closeCode: mode === 'paired' ? code : null, remaining: count, fired: 0 })}
      title={t('developerPage.node')}
    >
      <Select
        ariaLabel={t('developerPage.node')}
        className="w-40"
        onValueChange={setMode}
        options={[
          { value: 'connect', label: t('developerPage.connectFail') },
          { value: 'paired', label: t('developerPage.pairedClose') },
        ]}
        value={mode}
      />
      {mode === 'paired' && (
        <Select
          ariaLabel={t('developerPage.code')}
          className="w-28"
          onValueChange={(value) => setCode(Number(value))}
          options={closeCodes.map((c) => ({ value: String(c), label: String(c) }))}
          value={String(code)}
        />
      )}
      <NumberField label={t('developerPage.count')} onChange={setCount} value={count} />
    </FaultEditor>
  )
}

function ServerEditor({ current, onSave }: { current: ServerFault | null; onSave: (value: ServerFault | null) => Promise<void> }) {
  const { t } = useTranslation()
  const [path, setPath] = useState(current?.pathPrefix ?? '')
  const [error, setError] = useState<string>(
    typeof current?.error === 'string' ? current.error : typeof current?.error === 'object' ? 'code' : 'http503',
  )
  const [code, setCode] = useState(typeof current?.error === 'object' ? current.error.code : 1030)
  const [count, setCount] = useState(current?.remaining || 1)
  const presets = ['', '/api/v1/auth', '/api/v1/devices', '/api/v1/notes', '/api/v1/updates']
  return (
    <FaultEditor
      current={current}
      onDisable={() => onSave(null)}
      onEnable={() =>
        onSave({
          pathPrefix: path,
          error: error === 'code' ? { code } : (error as ServerFaultError),
          remaining: count,
          fired: 0,
        })}
      title={t('developerPage.rest')}
    >
      <Select
        ariaLabel={t('developerPage.path')}
        className="w-40"
        onValueChange={(next) => {
          if (next !== 'custom') setPath(next)
        }}
        options={[
          { value: '', label: t('developerPage.any') },
          ...presets.slice(1).map((p) => ({ value: p, label: p })),
          { value: 'custom', label: t('developerPage.custom') },
        ]}
        value={presets.includes(path) ? path : 'custom'}
      />
      <FieldLabel label={t('developerPage.path')}>
        <Input className="w-48" onChange={(e) => setPath(e.target.value)} value={path} />
      </FieldLabel>
      <Select
        ariaLabel={t('common.error')}
        className="w-40"
        onValueChange={setError}
        options={['http401', 'http503', 'timeout', 'invalidResponse', 'code'].map((v) => ({
          value: v,
          label: v.startsWith('http') ? v.replace('http', 'HTTP ') : t(`developerPage.${v}`),
        }))}
        value={error}
      />
      {error === 'code' && <NumberField label={t('developerPage.code')} onChange={setCode} value={code} />}
      <NumberField label={t('developerPage.count')} onChange={setCount} value={count} />
    </FaultEditor>
  )
}
