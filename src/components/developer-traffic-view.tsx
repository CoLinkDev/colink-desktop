import type { PointerEvent as ReactPointerEvent, RefObject } from 'react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'
import { ArrowLeft, ChevronRight, Copy, X } from 'lucide-react'
import { toast } from 'sonner'

import { ConfirmDialog } from './confirm-dialog'
import { ownsCurrentGesture, useLayer } from '../lib/layer-stack'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'
import { Input } from './ui/input'
import { PropertyGroup, PropertyRow } from './ui/property-list'
import { Select } from './ui/select'
import { useAppState } from '../hooks/use-app-state'
import { clearTrafficEvents, exportTrafficEvents, listTrafficEvents } from '../lib/api'
import { filterRemotePeerDevices } from '../lib/developer-labels'
import type { TrafficCategory, TrafficEvent, TrafficFilter } from '../lib/types'
import { cn, formatBytes } from '../lib/utils'

const PAGE_SIZE = 200
const MAX_ROWS = 1000
const POLL_MS = 1000
const COL_WIDTHS_STORAGE_KEY = 'colink-traffic-col-widths'
const categories: TrafficCategory[] = ['lan', 'cloud', 'tunnel', 'server', 'data', 'other']
const features = ['message', 'file', 'fs', 'terminal', 'camera', 'music', 'sysinfo', 'system-control', 'notes', 'auth', 'devices', 'update', 'tunnel', 'other']

const trafficColumns = [
  { key: 'colTime', defaultWidth: 112, minWidth: 88, align: 'left' },
  { key: 'colDirection', defaultWidth: 60, minWidth: 48, align: 'left' },
  { key: 'colTransport', defaultWidth: 104, minWidth: 72, align: 'left' },
  { key: 'colDevice', defaultWidth: 136, minWidth: 84, align: 'left' },
  { key: 'colKind', defaultWidth: 280, minWidth: 120, align: 'left' },
  { key: 'colSize', defaultWidth: 88, minWidth: 64, align: 'right' },
  { key: 'colDuration', defaultWidth: 84, minWidth: 64, align: 'right' },
  { key: 'colStatus', defaultWidth: 96, minWidth: 72, align: 'left' },
] as const

type TrafficColumnKey = (typeof trafficColumns)[number]['key']

function readStoredColumnWidths(): Record<TrafficColumnKey, number> {
  const defaults = Object.fromEntries(trafficColumns.map((col) => [col.key, col.defaultWidth])) as Record<TrafficColumnKey, number>
  try {
    const raw = localStorage.getItem(COL_WIDTHS_STORAGE_KEY)
    if (!raw) return defaults
    const parsed = JSON.parse(raw) as Record<string, unknown>
    for (const col of trafficColumns) {
      const value = parsed[col.key]
      if (typeof value === 'number' && Number.isFinite(value)) {
        defaults[col.key] = Math.max(col.minWidth, Math.min(800, Math.round(value)))
      }
    }
  } catch {
    // Ignore storage read errors.
  }
  return defaults
}

interface TrafficMonitorViewProps {
  mode: 'page' | 'modal'
  onBack?: () => void
  onClose?: () => void
}

export function TrafficMonitorView({ mode, onBack, onClose }: TrafficMonitorViewProps) {
  const { t } = useTranslation()
  const { settings, device, devices, trafficStayOnPage, setTrafficStayOnPage } = useAppState()
  const peerDevices = useMemo(
    () => filterRemotePeerDevices(devices, device?.deviceId),
    [device?.deviceId, devices],
  )

  const [category, setCategory] = useState<TrafficCategory | ''>('')
  const [feature, setFeature] = useState('')
  const [direction, setDirection] = useState<'' | 'out' | 'in'>('')
  const [peer, setPeer] = useState('')
  const [errorsOnly, setErrorsOnly] = useState(false)
  const [searchInput, setSearchInput] = useState('')
  const [search, setSearch] = useState('')
  const [rows, setRows] = useState<TrafficEvent[]>([])
  const [counts, setCounts] = useState({ matching: 0, total: 0, dropped: 0 })
  const [hasOlder, setHasOlder] = useState(false)
  const [paused, setPaused] = useState(false)
  const [pending, setPending] = useState(0)
  const [selected, setSelected] = useState<TrafficEvent | null>(null)
  const [confirm, setConfirm] = useState<'clear' | 'export' | null>(null)
  const [colWidths, setColWidths] = useState<Record<TrafficColumnKey, number>>(readStoredColumnWidths)
  const [resizingColumn, setResizingColumn] = useState<{
    key: TrafficColumnKey
    minWidth: number
    startX: number
    startWidth: number
  } | null>(null)
  const newestId = useRef<number | null>(null)

  useEffect(() => {
    try {
      localStorage.setItem(COL_WIDTHS_STORAGE_KEY, JSON.stringify(colWidths))
    } catch {
      // Ignore storage write errors.
    }
  }, [colWidths])

  useEffect(() => {
    if (!resizingColumn) return
    const bodyStyle = document.body.style
    const previousCursor = bodyStyle.cursor
    const previousUserSelect = bodyStyle.userSelect
    bodyStyle.cursor = 'col-resize'
    bodyStyle.userSelect = 'none'

    const onPointerMove = (moveEvent: PointerEvent) => {
      const nextWidth = Math.max(
        resizingColumn.minWidth,
        Math.min(800, Math.round(resizingColumn.startWidth + (moveEvent.clientX - resizingColumn.startX))),
      )
      setColWidths((current) =>
        current[resizingColumn.key] === nextWidth ? current : { ...current, [resizingColumn.key]: nextWidth },
      )
    }
    const stopResize = () => setResizingColumn(null)

    window.addEventListener('pointermove', onPointerMove)
    window.addEventListener('pointerup', stopResize)
    window.addEventListener('pointercancel', stopResize)
    return () => {
      window.removeEventListener('pointermove', onPointerMove)
      window.removeEventListener('pointerup', stopResize)
      window.removeEventListener('pointercancel', stopResize)
      bodyStyle.cursor = previousCursor
      bodyStyle.userSelect = previousUserSelect
    }
  }, [resizingColumn])

  function startColumnResize(key: TrafficColumnKey, minWidth: number, event: ReactPointerEvent<HTMLDivElement>) {
    event.preventDefault()
    event.stopPropagation()
    setResizingColumn({
      key,
      minWidth,
      startX: event.clientX,
      startWidth: colWidths[key],
    })
  }

  function resetColumnWidth(key: TrafficColumnKey, defaultWidth: number) {
    setColWidths((current) => ({ ...current, [key]: defaultWidth }))
  }

  const totalTableWidth = useMemo(
    () => trafficColumns.reduce((sum, col) => sum + colWidths[col.key], 0),
    [colWidths],
  )

  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(searchInput.trim()), 300)
    return () => window.clearTimeout(timer)
  }, [searchInput])

  const filter = useMemo<TrafficFilter>(() => ({
    category: category || undefined,
    feature: feature || undefined,
    direction: direction || undefined,
    peerDeviceId: peer || undefined,
    errorsOnly,
    search,
  }), [category, direction, errorsOnly, feature, peer, search])

  const deviceNames = useMemo(() => new Map(devices.map((device) => [device.deviceId, device.name])), [devices])

  // Bumping the key refetches the first page (after clear, resume, or a filter change).
  const [reloadKey, setReloadKey] = useState(0)
  const reload = () => setReloadKey((key) => key + 1)

  useEffect(() => {
    let cancelled = false
    listTrafficEvents(filter, PAGE_SIZE)
      .then((result) => {
        if (cancelled) return
        setRows(result.events)
        setCounts({ matching: result.matching, total: result.total, dropped: result.dropped })
        setHasOlder(result.events.length === PAGE_SIZE)
        newestId.current = result.events[0]?.id ?? null
        setPending(0)
      })
      .catch(() => { if (!cancelled) toast.error(t('common.requestFailed')) })
    return () => { cancelled = true }
  }, [filter, reloadKey, t])

  // Incremental polling: only rows newer than the newest one shown.
  useEffect(() => {
    const timer = window.setInterval(() => {
      if (document.hidden) return
      void listTrafficEvents({ ...filter, afterId: newestId.current ?? 0 }, PAGE_SIZE)
        .then((result) => {
          setCounts({ matching: result.matching, total: result.total, dropped: result.dropped })
          if (result.events.length === 0) return
          if (paused) {
            setPending(result.events.length)
            return
          }
          const newest = [...result.events].reverse()
          newestId.current = newest[0].id
          setRows((current) => {
            const merged = [...newest, ...current]
            // Rows dropped from the in-memory cap stay reachable through "load more".
            if (merged.length > MAX_ROWS) setHasOlder(true)
            return merged.slice(0, MAX_ROWS)
          })
        })
        .catch(() => undefined)
    }, POLL_MS)
    return () => window.clearInterval(timer)
  }, [filter, paused])

  async function loadOlder() {
    const oldest = rows[rows.length - 1]?.id
    if (oldest == null) return
    try {
      const result = await listTrafficEvents({ ...filter, beforeId: oldest }, PAGE_SIZE)
      setRows((current) => [...current, ...result.events])
      setHasOlder(result.events.length === PAGE_SIZE)
    } catch {
      toast.error(t('common.requestFailed'))
    }
  }

  async function runConfirmed() {
    const action = confirm
    setConfirm(null)
    try {
      if (action === 'clear') {
        await clearTrafficEvents()
        setSelected(null)
        reload()
      } else if (action === 'export') {
        const path = await exportTrafficEvents(filter)
        if (path) toast.success(t('developerPage.exported', { path }))
      }
    } catch {
      toast.error(t('common.requestFailed'))
    }
  }

  const deviceLabel = (event: TrafficEvent) => {
    if (!event.peerDeviceId) return '—'
    return deviceNames.get(event.peerDeviceId) ?? event.peerName ?? event.peerDeviceId.slice(0, 8)
  }

  return (
    <div className="flex h-full min-h-0 w-full flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2.5">
          {mode === 'page' && onBack && (
            <Button
              aria-label={t('developerPage.back')}
              className="h-8 w-8 p-0"
              onClick={onBack}
              size="sm"
              variant="secondary"
            >
              <ArrowLeft className="h-4 w-4" />
            </Button>
          )}
          <div>
            <h2 className="font-display text-[15px] font-semibold tracking-tight text-[hsl(var(--text))]">{t('developer.trafficMonitor')}</h2>
            <p className="text-[12px] text-[hsl(var(--muted))]">
              {t('developerPage.trafficMatching', { matching: counts.matching, total: counts.total })}
              {counts.dropped > 0 && <span className="text-[hsl(var(--warning))]"> · {t('developerPage.trafficDropped', { count: counts.dropped })}</span>}
              {!settings.recordTraffic && <span> · {t('developerPage.recordingOff')}</span>}
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {mode === 'page' && (
            <label
              className={cn(
                'flex h-8 cursor-pointer select-none items-center gap-2 rounded-lg border px-3 text-xs font-medium transition-colors',
                trafficStayOnPage
                  ? 'border-[hsl(var(--text))] bg-[hsl(var(--text)/0.06)] text-[hsl(var(--text))]'
                  : 'border-[hsl(var(--border))] text-[hsl(var(--muted))] hover:bg-[hsl(var(--panel-2))] hover:text-[hsl(var(--text))]',
              )}
              title={t('developerPage.stayOnPageHint')}
            >
              <input
                checked={trafficStayOnPage}
                className="accent-[hsl(var(--text))]"
                onChange={(event) => setTrafficStayOnPage(event.target.checked)}
                type="checkbox"
              />
              {t('developerPage.stayOnPage')}
            </label>
          )}
          <Button onClick={() => { setPaused((value) => !value); if (paused) reload() }} size="sm" variant="secondary">
            {paused ? t('developer.resume') : t('developer.pause')}
          </Button>
          <Button onClick={() => setConfirm('export')} size="sm" variant="secondary">{t('developerPage.exportFiltered')}</Button>
          <Button disabled={counts.total === 0} onClick={() => setConfirm('clear')} size="sm" variant="secondary">{t('developer.clear')}</Button>
          {mode === 'modal' && onClose && (
            <Button aria-label={t('common.close')} className="h-8 w-8 p-0" onClick={onClose} size="sm" variant="ghost">
              <X className="h-4 w-4" />
            </Button>
          )}
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2 rounded-xl border bg-[hsl(var(--panel))] p-3">
        <Select
          ariaLabel={t('developerPage.colTransport')}
          className="w-36"
          onValueChange={(value) => setCategory(value as TrafficCategory | '')}
          options={[
            { value: '', label: t('developerPage.allTransports') },
            ...categories.map((value) => ({ value, label: t(`developerPage.cat_${value}`) })),
          ]}
          value={category}
        />
        <Select
          ariaLabel={t('developerPage.colFeature')}
          className="w-36"
          onValueChange={setFeature}
          options={[
            { value: '', label: t('developerPage.allFeatures') },
            ...features.map((value) => ({ value, label: featureLabel(value, t) })),
          ]}
          value={feature}
        />
        <Select
          ariaLabel={t('developerPage.colDirection')}
          className="w-32"
          onValueChange={(value) => setDirection(value as '' | 'out' | 'in')}
          options={[
            { value: '', label: t('developer.allDirections') },
            { value: 'out', label: t('developerPage.dirOut') },
            { value: 'in', label: t('developerPage.dirIn') },
          ]}
          value={direction}
        />
        <Select
          ariaLabel={t('developerPage.colDevice')}
          className="w-36"
          onValueChange={setPeer}
          options={[
            { value: '', label: t('developer.allPeers') },
            ...peerDevices.map((item) => ({ value: item.deviceId, label: item.name })),
          ]}
          value={peer}
        />
        <label
          className={cn(
            'flex h-9 cursor-pointer select-none items-center gap-2 rounded-lg border px-3 text-[12px] font-medium transition-colors',
            errorsOnly
              ? 'border-[hsl(var(--text))] bg-[hsl(var(--text)/0.06)] text-[hsl(var(--text))]'
              : 'border-[hsl(var(--border))] text-[hsl(var(--muted))] hover:bg-[hsl(var(--panel-2))] hover:text-[hsl(var(--text))]',
          )}
        >
          <input
            checked={errorsOnly}
            className="accent-[hsl(var(--text))]"
            onChange={(event) => setErrorsOnly(event.target.checked)}
            type="checkbox"
          />
          {t('developer.errorsOnly')}
        </label>
        <Input
          className="min-w-48 flex-1"
          onChange={(event) => setSearchInput(event.target.value)}
          placeholder={t('developerPage.searchPlaceholder')}
          value={searchInput}
        />
      </div>

      {paused && pending > 0 && (
        <button className="w-fit rounded-full border bg-[hsl(var(--panel))] px-3 py-1 text-xs font-medium transition-colors hover:bg-[hsl(var(--panel-2))]" onClick={() => { setPaused(false); reload() }} type="button">
          {t('developerPage.newRows', { count: pending })}
        </button>
      )}

      <div className="min-h-0 flex-1 overflow-auto rounded-xl border bg-[hsl(var(--panel))]">
        <table className="w-full table-fixed border-collapse text-[12px]" style={{ minWidth: totalTableWidth }}>
          <colgroup>
            {trafficColumns.map((col) => (
              <col key={col.key} style={{ width: colWidths[col.key] }} />
            ))}
            <col />
          </colgroup>
          <thead className="sticky top-0 z-10 bg-[hsl(var(--panel-2))] text-left text-[11px] text-[hsl(var(--muted))]">
            <tr>
              {trafficColumns.map((col) => (
                <th
                  className={cn(
                    'relative select-none whitespace-nowrap px-3 py-2 font-medium',
                    col.align === 'right' && 'text-right',
                  )}
                  key={col.key}
                >
                  <span className="block truncate pr-2">{t(`developerPage.${col.key}`)}</span>
                  <div
                    aria-label={t('developerPage.resizeColumn')}
                    className="group absolute inset-y-0 right-0 flex w-2 cursor-col-resize items-center justify-center"
                    onClick={(event) => event.stopPropagation()}
                    onDoubleClick={() => resetColumnWidth(col.key, col.defaultWidth)}
                    onPointerDown={(event) => startColumnResize(col.key, col.minWidth, event)}
                    role="separator"
                    title={t('developerPage.resizeColumn')}
                  >
                    <span className="h-3.5 border-l border-[hsl(var(--border))] transition-colors group-hover:border-l-2 group-hover:border-[hsl(var(--accent))]" />
                  </div>
                </th>
              ))}
              <th aria-hidden="true" className="p-0" />
            </tr>
          </thead>
          <tbody>
            {rows.map((event) => (
              <tr
                className={`cursor-pointer border-t hover:bg-[hsl(var(--panel-2))] ${selected?.id === event.id ? 'bg-[hsl(var(--panel-2))]' : ''}`}
                data-traffic-row="true"
                key={event.id}
                onClick={() => setSelected(event)}
              >
                <td className="truncate whitespace-nowrap px-3 py-1.5 font-mono" title={new Date(event.createdAt).toLocaleString()}>{formatTime(event.createdAt)}</td>
                <td className="truncate whitespace-nowrap px-3 py-1.5 font-medium" title={t(event.direction === 'out' ? 'developerPage.dirOut' : 'developerPage.dirIn')}>
                  {t(event.direction === 'out' ? 'developerPage.dirOutShort' : 'developerPage.dirInShort')}
                </td>
                <td className="truncate whitespace-nowrap px-3 py-1.5">{t(`developerPage.cat_${event.category}`, { defaultValue: event.category })}</td>
                <td className="truncate px-3 py-1.5" title={deviceLabel(event)}>{deviceLabel(event)}</td>
                <td className="truncate px-3 py-1.5 font-mono" title={event.kind}>{event.kind}</td>
                <td className="truncate whitespace-nowrap px-3 py-1.5 text-right">{event.sizeBytes ? formatBytes(event.sizeBytes) : '—'}</td>
                <td className="truncate whitespace-nowrap px-3 py-1.5 text-right">{formatDuration(event.durationMs)}</td>
                <td className="truncate px-3 py-1.5"><StatusBadge event={event} /></td>
                <td aria-hidden="true" className="p-0" />
              </tr>
            ))}
          </tbody>
        </table>
        {rows.length === 0 && (
          <div className="p-8 text-center text-xs text-[hsl(var(--muted))]">
            {settings.recordTraffic ? t('developerPage.noRows') : t('developerPage.recordingOffEmpty')}
          </div>
        )}
        {hasOlder && rows.length > 0 && (
          <div className="flex justify-center p-3">
            <Button onClick={() => { void loadOlder() }} size="sm" variant="secondary">{t('developerPage.loadMore')}</Button>
          </div>
        )}
      </div>

      <TrafficDetailDrawer event={selected} getDeviceName={deviceLabel} onClose={() => setSelected(null)} />
      <ConfirmDialog
        confirmLabel={t('developer.clear')}
        description={t('developerPage.clearConfirm', { count: counts.total })}
        destructive
        onCancel={() => setConfirm(null)}
        onConfirm={() => { void runConfirmed() }}
        open={confirm === 'clear'}
        title={t('developer.clear')}
      />
      <ConfirmDialog
        confirmLabel={t('developerPage.exportFiltered')}
        description={`${t('developerPage.exportCount', { count: counts.matching })}\n${t('developer.exportWarning')}`}
        onCancel={() => setConfirm(null)}
        onConfirm={() => { void runConfirmed() }}
        open={confirm === 'export'}
        title={t('developerPage.exportFiltered')}
      />
    </div>
  )
}

export function TrafficMonitorModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  // Escape / backdrop only reach this dialog when it is the top layer (not while the detail
  // drawer or a confirm dialog is open above it); open dropdowns swallow Escape themselves.
  return (
    <Dialog
      className="flex h-[85vh] w-[1152px] max-w-[calc(100vw-48px)] flex-col overflow-hidden p-5"
      onClose={onClose}
      open={open}
    >
      <TrafficMonitorView mode="modal" onClose={onClose} />
    </Dialog>
  )
}

function StatusBadge({ event }: { event: TrafficEvent }) {
  const { t } = useTranslation()
  const tone = event.status === 'aborted'
    ? 'border-[hsl(var(--warning))] text-[hsl(var(--warning))]'
    : event.isError
      ? 'border-[hsl(var(--danger))] text-[hsl(var(--danger))]'
      : 'border-[hsl(var(--success))] text-[hsl(var(--success))]'
  return (
    <span
      className={`inline-block whitespace-nowrap rounded-full border px-2 py-0.5 text-[11px] ${tone}`}
      title={event.isError ? errorReason(event, t) : undefined}
    >
      {statusLabel(event.status, t)}
    </span>
  )
}

const DRAWER_EXIT_MS = 190

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

/**
 * Non-modal detail drawer. Keeps the last event rendered while it fades out. Closes on Escape or
 * a press outside the drawer, except on table rows (those switch the selection instead).
 */
function TrafficDetailDrawer({
  event,
  getDeviceName,
  onClose,
}: {
  event: TrafficEvent | null
  getDeviceName: (event: TrafficEvent) => string
  onClose: () => void
}) {
  const [rendered, setRendered] = useState<TrafficEvent | null>(event)
  const [exiting, setExiting] = useState(false)
  const [prevEvent, setPrevEvent] = useState<TrafficEvent | null>(event)
  const layerRef = useLayer(Boolean(event))
  const asideRef = useRef<HTMLElement>(null)

  if (event !== prevEvent) {
    setPrevEvent(event)
    if (event) {
      setRendered(event)
      setExiting(false)
    } else if (rendered) {
      if (prefersReducedMotion()) {
        setRendered(null)
      } else {
        setExiting(true)
      }
    }
  }

  useEffect(() => {
    if (!exiting) return
    const timer = window.setTimeout(() => {
      setRendered(null)
      setExiting(false)
    }, DRAWER_EXIT_MS)
    return () => window.clearTimeout(timer)
  }, [exiting])

  useEffect(() => {
    if (!event) return
    const onKeyDown = (keyEvent: KeyboardEvent) => {
      if (keyEvent.key === 'Escape' && !keyEvent.defaultPrevented && ownsCurrentGesture(layerRef.current)) onClose()
    }
    const onPointerDown = (pointerEvent: PointerEvent) => {
      if (!ownsCurrentGesture(layerRef.current)) return
      const target = pointerEvent.target as Element | null
      if (!target || asideRef.current?.contains(target) || target.closest('[data-traffic-row="true"]')) return
      onClose()
    }
    window.addEventListener('keydown', onKeyDown)
    document.addEventListener('pointerdown', onPointerDown)
    return () => {
      window.removeEventListener('keydown', onKeyDown)
      document.removeEventListener('pointerdown', onPointerDown)
    }
  }, [event, layerRef, onClose])

  if (!rendered) return null
  return (
    <TrafficDetail
      asideRef={asideRef}
      deviceName={getDeviceName(rendered)}
      event={rendered}
      exiting={exiting}
      onClose={onClose}
    />
  )
}

function TrafficDetail({
  asideRef,
  event,
  deviceName,
  exiting,
  onClose,
}: {
  asideRef: RefObject<HTMLElement | null>
  event: TrafficEvent
  deviceName: string
  exiting: boolean
  onClose: () => void
}) {
  const { t } = useTranslation()
  const copy = (text: string) => {
    void navigator.clipboard.writeText(text).then(() => toast.success(t('developerPage.copied')), () => toast.error(t('common.requestFailed')))
  }
  const fields: [string, string, boolean?, boolean?][] = [
    [t('developerPage.colTime'), new Date(event.createdAt).toLocaleString()],
    [t('developerPage.colDirection'), t(event.direction === 'out' ? 'developerPage.dirOut' : 'developerPage.dirIn')],
    [t('developerPage.colTransport'), t(`developerPage.cat_${event.category}`, { defaultValue: event.category })],
    [t('developerPage.colFeature'), featureLabel(event.feature, t)],
    [t('developerPage.colDevice'), event.peerDeviceId ? `${deviceName} (${event.peerDeviceId})` : '—'],
    [t('developerPage.fieldRoute'), event.route ? routeLabel(event.route, t) : '—'],
    [t('developerPage.colKind'), event.kind, true],
    [t('developerPage.colStatus'), event.isError ? `${statusLabel(event.status, t)} · ${errorReason(event, t)}` : statusLabel(event.status, t), false, event.isError],
    [t('developerPage.colSize'), `${formatBytes(event.sizeBytes)} (${event.sizeBytes} B)`],
    [t('developerPage.colDuration'), formatDuration(event.durationMs)],
    [t('developerPage.fieldAttempt'), event.attempt == null ? '—' : String(event.attempt)],
  ]
  const parsedDetail = useMemo(() => parseTrafficDetail(event.detail), [event.detail])
  const parsedBody = useMemo(() => parseTrafficBody(event.body), [event.body])
  return createPortal(
    <aside
      className={cn(
        'fixed inset-y-0 right-0 z-[60] flex w-[480px] max-w-full flex-col border-l bg-[hsl(var(--panel))] shadow-xl',
        exiting ? 'pointer-events-none animate-fade-out' : 'animate-fade-in',
      )}
      ref={asideRef}
    >
      <div className="flex items-center justify-between border-b px-5 py-3">
        <div className="text-sm font-semibold">{t('developerPage.details')}</div>
        <div className="flex gap-1">
          <Button onClick={() => copy(JSON.stringify(event, null, 2))} size="sm" variant="secondary">{t('developerPage.copyRow')}</Button>
          <Button aria-label={t('common.close')} onClick={onClose} size="sm" variant="ghost"><X className="h-4 w-4" /></Button>
        </div>
      </div>
      <div className="flex-1 overflow-auto px-5 py-4 text-[12px]">
        <PropertyGroup>
          {fields.map(([label, value, mono, danger]) => (
            <PropertyRow
              key={label}
              label={label}
              mono={mono}
              value={danger ? <span className="text-[hsl(var(--danger))]">{value}</span> : value}
            />
          ))}
        </PropertyGroup>
        {(event.sessionId || event.correlationId) && (
          <PropertyGroup className="mt-4">
            {event.sessionId && (
              <PropertyRow copyable label={t('developerPage.fieldSession')} mono value={event.sessionId} />
            )}
            {event.correlationId && (
              <PropertyRow copyable label={t('developerPage.fieldCorrelation')} mono value={event.correlationId} />
            )}
          </PropertyGroup>
        )}
        {parsedDetail.requestHeaders && (
          <HeaderBlock headers={parsedDetail.requestHeaders} label={t('developerPage.fieldRequestHeaders')} onCopy={copy} />
        )}
        {parsedBody.requestBody != null && (
          <JsonBlock label={t('developerPage.fieldRequestBody')} onCopy={copy} text={parsedBody.requestBody} />
        )}
        {parsedDetail.responseHeaders && (
          <HeaderBlock headers={parsedDetail.responseHeaders} label={t('developerPage.fieldResponseHeaders')} onCopy={copy} />
        )}
        {parsedBody.responseBody != null && (
          <JsonBlock label={t('developerPage.fieldResponseBody')} onCopy={copy} text={parsedBody.responseBody} />
        )}
        {parsedDetail.extraText && (
          <JsonBlock label={t('developerPage.fieldDetail')} onCopy={copy} text={parsedDetail.extraText} />
        )}
        {parsedBody.fallbackBody != null && (
          <JsonBlock label={t('developerPage.fieldBody')} onCopy={copy} text={parsedBody.fallbackBody} />
        )}
      </div>
    </aside>,
    document.body,
  )
}

function HeaderBlock({ headers, label, onCopy }: { headers: Record<string, string>; label: string; onCopy: (text: string) => void }) {
  const { t } = useTranslation()
  const entries = Object.entries(headers)
  const rawText = entries.map(([k, v]) => `${k}: ${v}`).join('\n')
  return (
    <details className="group mt-4 overflow-hidden rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--panel-2)/0.5)]" open>
      <summary className="flex cursor-pointer list-none items-center justify-between gap-2 px-3 py-1.5 text-[12px] font-medium text-[hsl(var(--muted))] select-none [&::-webkit-details-marker]:hidden">
        <span className="flex min-w-0 items-center gap-1.5">
          <ChevronRight className="h-3.5 w-3.5 shrink-0 transition-transform duration-150 group-open:rotate-90" strokeWidth={1.75} />
          <span className="truncate">{label} ({entries.length})</span>
        </span>
        <button
          aria-label={t('common.copy')}
          className="grid h-7 w-7 shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-colors hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]"
          onClick={(e) => { e.preventDefault(); onCopy(rawText) }}
          title={t('common.copy')}
          type="button"
        >
          <Copy className="h-3.5 w-3.5" strokeWidth={1.65} />
        </button>
      </summary>
      <dl className="max-h-64 overflow-auto border-t border-[hsl(var(--border))] font-mono text-[11.5px] leading-[18px]">
        {entries.length === 0 ? (
          <div className="px-3 py-1.5 text-[hsl(var(--muted))]">—</div>
        ) : entries.map(([name, value]) => (
          <div
            className="relative grid grid-cols-[minmax(110px,38%)_1fr] gap-x-3 px-3 py-1.5 before:absolute before:inset-x-3 before:top-0 before:border-t before:border-[hsl(var(--border))] before:content-[''] first:before:hidden"
            key={name}
          >
            <dt className="break-all text-[hsl(var(--muted))]">{name}</dt>
            <dd className="break-all text-[hsl(var(--text))]">{value}</dd>
          </div>
        ))}
      </dl>
    </details>
  )
}

function JsonBlock({ label, text, onCopy }: { label: string; text: string; onCopy: (text: string) => void }) {
  const { t } = useTranslation()
  let pretty = text
  try { pretty = JSON.stringify(JSON.parse(text), null, 2) } catch { /* not JSON: show as is */ }
  return (
    <details className="group mt-4 overflow-hidden rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--panel-2)/0.5)]" open>
      <summary className="flex cursor-pointer list-none items-center justify-between gap-2 px-3 py-1.5 text-[12px] font-medium text-[hsl(var(--muted))] select-none [&::-webkit-details-marker]:hidden">
        <span className="flex min-w-0 items-center gap-1.5">
          <ChevronRight className="h-3.5 w-3.5 shrink-0 transition-transform duration-150 group-open:rotate-90" strokeWidth={1.75} />
          <span className="truncate">{label}</span>
        </span>
        <button
          aria-label={t('common.copy')}
          className="grid h-7 w-7 shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-colors hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]"
          onClick={(e) => { e.preventDefault(); onCopy(pretty) }}
          title={t('common.copy')}
          type="button"
        >
          <Copy className="h-3.5 w-3.5" strokeWidth={1.65} />
        </button>
      </summary>
      <pre className="max-h-80 overflow-auto whitespace-pre-wrap break-all border-t border-[hsl(var(--border))] p-3 font-mono text-[11.5px] leading-[18px]">{pretty}</pre>
    </details>
  )
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function toHeaderRecord(value: unknown): Record<string, string> | null {
  if (!isPlainObject(value)) return null
  const out: Record<string, string> = {}
  for (const [k, v] of Object.entries(value)) {
    out[k] = typeof v === 'string' ? v : JSON.stringify(v)
  }
  return out
}

function parseTrafficDetail(raw: string): {
  requestHeaders: Record<string, string> | null
  responseHeaders: Record<string, string> | null
  extraText: string | null
} {
  try {
    const parsed = JSON.parse(raw) as unknown
    if (!isPlainObject(parsed)) {
      return { requestHeaders: null, responseHeaders: null, extraText: raw }
    }
    const requestHeaders = toHeaderRecord(parsed.requestHeaders)
    const responseHeaders = toHeaderRecord(parsed.responseHeaders)
    const rest: Record<string, unknown> = {}
    for (const [k, v] of Object.entries(parsed)) {
      if (k !== 'requestHeaders' && k !== 'responseHeaders') rest[k] = v
    }
    const hasExtra = Object.keys(rest).length > 0
    const hasHeaders = requestHeaders != null || responseHeaders != null
    return {
      requestHeaders,
      responseHeaders,
      extraText: hasExtra ? JSON.stringify(rest, null, 2) : (hasHeaders ? null : raw),
    }
  } catch {
    return { requestHeaders: null, responseHeaders: null, extraText: raw }
  }
}

function formatBodyValue(value: unknown): string {
  return typeof value === 'string' ? value : JSON.stringify(value, null, 2)
}

function parseTrafficBody(raw: string | null): {
  requestBody: string | null
  responseBody: string | null
  fallbackBody: string | null
} {
  if (!raw) return { requestBody: null, responseBody: null, fallbackBody: null }
  try {
    const parsed = JSON.parse(raw) as unknown
    if (isPlainObject(parsed)) {
      const keys = Object.keys(parsed)
      const isHttpEnvelope = keys.length > 0 && keys.every((k) => k === 'requestBody' || k === 'responseBody')
      if (isHttpEnvelope) {
        return {
          requestBody: 'requestBody' in parsed && parsed.requestBody !== undefined ? formatBodyValue(parsed.requestBody) : null,
          responseBody: 'responseBody' in parsed && parsed.responseBody !== undefined ? formatBodyValue(parsed.responseBody) : null,
          fallbackBody: null,
        }
      }
    }
  } catch { /* fall through */ }
  return { requestBody: null, responseBody: null, fallbackBody: raw }
}

/** Short failure reason from the redacted detail, when it carries one. */
function errorReason(event: TrafficEvent, t: TFunction) {
  try {
    const detail = JSON.parse(event.detail) as Record<string, unknown>
    const reason = detail.error ?? detail.reason ?? detail.message ?? detail.code
    if (reason != null) return String(reason)
  } catch { /* fall through */ }
  return statusLabel(event.status, t)
}

function featureLabel(feature: string, t: TFunction) {
  const key = feature === 'system-control' ? 'systemControl' : feature
  return t(`developerPage.feat_${key}`, { defaultValue: feature })
}

function routeLabel(route: string, t: TFunction) {
  return t(`developerPage.route_${route}`, { defaultValue: route })
}

function statusLabel(status: string, t: TFunction) {
  return t(`developerPage.status_${status}`, { defaultValue: status })
}

function formatTime(ms: number) {
  const date = new Date(ms)
  const pad = (value: number, size = 2) => String(value).padStart(size, '0')
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}.${pad(date.getMilliseconds(), 3)}`
}

function formatDuration(ms: number) {
  if (!ms) return '—'
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`
}
