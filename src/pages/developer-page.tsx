import { useEffect, useState, type ReactNode } from 'react'
import { Navigate, useLocation, useNavigate } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { Activity, ChevronRight, FolderOpen, Info, RotateCcw } from 'lucide-react'
import { toast } from 'sonner'

import { ConfirmDialog } from '../components/confirm-dialog'
import { DeveloperFaultCards } from '../components/developer-fault-cards'
import { Button } from '../components/ui/button'
import { Select } from '../components/ui/select'
import { Switch } from '../components/ui/switch'
import { useAppState } from '../hooks/use-app-state'
import { listTrafficEvents, openLogFolder } from '../lib/api'
import { filterRemotePeerDevices } from '../lib/developer-labels'
import type { FileRouteOverride, MessageRouteOverride, RouteOverrides } from '../lib/types'
import { cn } from '../lib/utils'

export function DeveloperPage() {
  const navigate = useNavigate()
  const { t } = useTranslation()
  const { hash } = useLocation()
  const {
    settings,
    saveSettings,
    developer,
    device,
    devices,
    updateDeveloperRoutes,
    resetDeveloperOverrides,
    setHeaderActions,
  } = useAppState()

  useEffect(() => {
    if (hash) document.getElementById(hash.slice(1))?.scrollIntoView({ behavior: 'smooth' })
  }, [hash])

  const [trafficCounts, setTrafficCounts] = useState({ total: 0, dropped: 0 })
  const [confirmDisable, setConfirmDisable] = useState(false)

  useEffect(() => {
    if (!settings.developerEnabled) return
    const refresh = () => {
      if (document.hidden) return
      void listTrafficEvents({ errorsOnly: false, search: '' }, 1)
        .then((result) => setTrafficCounts({ total: result.total, dropped: result.dropped }))
        .catch(() => undefined)
    }
    refresh()
    const timer = window.setInterval(refresh, 2000)
    return () => window.clearInterval(timer)
  }, [settings.developerEnabled])

  useEffect(() => {
    if (!settings.developerEnabled) {
      setHeaderActions(null)
      return
    }
    const activeCount = developer.activeItems.length
    setHeaderActions(
      <div className="flex items-center gap-2">
        <span
          className={cn(
            'rounded-full border px-2.5 py-1 text-[11px] font-medium',
            activeCount > 0
              ? 'border-[hsl(var(--accent)/0.3)] bg-[hsl(var(--accent)/0.08)] text-[hsl(var(--text))]'
              : 'text-[hsl(var(--muted))]',
          )}
        >
          {activeCount ? t('developerPage.active', { count: activeCount }) : t('developerPage.allDefault')}
        </span>
        <Button
          disabled={!activeCount}
          onClick={() => {
            void resetDeveloperOverrides().catch(() => toast.error(t('common.requestFailed')))
          }}
          size="sm"
          variant="secondary"
        >
          <RotateCcw className="h-3.5 w-3.5" />
          {t('developer.resetAll')}
        </Button>
      </div>,
    )
    return () => setHeaderActions(null)
  }, [developer.activeItems.length, resetDeveloperOverrides, setHeaderActions, settings.developerEnabled, t])

  if (!settings.developerEnabled) {
    return <Navigate replace to="/settings" />
  }

  async function disableDeveloperMode() {
    await saveSettings({ ...settings, developerEnabled: false })
    navigate('/settings', { replace: true })
  }

  async function handleOpenLogs() {
    try {
      await openLogFolder()
    } catch {
      toast.error(t('common.requestFailed'))
    }
  }

  async function updateRoutes(routes: RouteOverrides) {
    try {
      await updateDeveloperRoutes(routes)
    } catch {
      toast.error(t('common.requestFailed'))
    }
  }

  function updateDeviceRoute(
    plane: 'message' | 'file',
    deviceId: string,
    value: MessageRouteOverride | FileRouteOverride | 'inherit',
  ) {
    if (plane === 'message') {
      const messageDevices = { ...developer.routes.messageDevices }
      if (value === 'inherit') delete messageDevices[deviceId]
      else messageDevices[deviceId] = value as MessageRouteOverride
      void updateRoutes({ ...developer.routes, messageDevices })
    } else {
      const fileDevices = { ...developer.routes.fileDevices }
      if (value === 'inherit') delete fileDevices[deviceId]
      else fileDevices[deviceId] = value as FileRouteOverride
      void updateRoutes({ ...developer.routes, fileDevices })
    }
  }

  const peerDevices = filterRemotePeerDevices(devices, device?.deviceId)

  return (
    <div className="max-w-2xl space-y-6">
      <div className="flex items-center gap-2.5 rounded-xl border bg-[hsl(var(--panel))] px-4 py-3 text-[12px] leading-relaxed text-[hsl(var(--text-secondary))]">
        <Info className="h-4 w-4 shrink-0 text-[hsl(var(--muted))]" />
        <span>{t('developerPage.sessionHint')}</span>
      </div>

      <DeveloperSection title={t('developerPage.routing')}>
        <RoutePlane
          devices={peerDevices}
          globalValue={developer.routes.messageGlobal}
          label={t('developerPage.envelopes')}
          onDeviceChange={(deviceId, value) => updateDeviceRoute('message', deviceId, value as MessageRouteOverride | 'inherit')}
          onGlobalChange={(value) => { void updateRoutes({ ...developer.routes, messageGlobal: value as MessageRouteOverride }) }}
          options={['auto', 'lanOnly', 'relayOnly']}
          perDevice={developer.routes.messageDevices}
          plane="message"
        />
        <div className="border-t pt-5">
          <RoutePlane
            devices={peerDevices}
            globalValue={developer.routes.fileGlobal}
            label={t('developerPage.fileData')}
            onDeviceChange={(deviceId, value) => updateDeviceRoute('file', deviceId, value as FileRouteOverride | 'inherit')}
            onGlobalChange={(value) => { void updateRoutes({ ...developer.routes, fileGlobal: value as FileRouteOverride }) }}
            options={['auto', 'lanOnly', 'tunnelOnly']}
            perDevice={developer.routes.fileDevices}
            plane="file"
          />
        </div>
      </DeveloperSection>

      <DeveloperSection title={t('developer.faultInjection')}>
        <DeveloperFaultCards />
      </DeveloperSection>

      <DeveloperSection id="traffic" title={t('developer.trafficMonitor')}>
        <p className="text-[12px] leading-relaxed text-[hsl(var(--muted))]">
          {t('developerPage.trafficDesc')}
        </p>
        <SwitchRow
          checked={settings.recordTraffic}
          label={t('developer.recordTraffic')}
          onChange={(checked) => { void saveSettings({ ...settings, recordTraffic: checked }) }}
          tip={
            <>
              {t('developerPage.trafficRows', { count: trafficCounts.total })}
              {trafficCounts.dropped > 0 && (
                <span className="text-[hsl(var(--warning))]"> · {t('developerPage.trafficDropped', { count: trafficCounts.dropped })}</span>
              )}
              {' · '}
              {t('developerPage.trafficRetention')}
            </>
          }
        />
        <Button className="w-fit" onClick={() => navigate('/developer/traffic')} variant="secondary">
          <Activity className="h-4 w-4" />
          {t('developerPage.openTraffic')}
        </Button>
      </DeveloperSection>

      <DeveloperSection id="logs" title={t('developerPage.logsMode')}>
        <div className="flex items-center justify-between gap-4 py-1">
          <div className="min-w-0">
            <div className="text-[13px] font-medium">{t('developer.logs')}</div>
            <div className="mt-0.5 text-[11px] text-[hsl(var(--muted))]">{t('developerPage.logsHint')}</div>
          </div>
          <Button className="shrink-0" onClick={() => { void handleOpenLogs() }} variant="secondary">
            <FolderOpen className="h-4 w-4" />
            {t('developer.openLogFolder')}
          </Button>
        </div>
        <SwitchRow
          checked
          label={t('developer.mode')}
          onChange={() => setConfirmDisable(true)}
          tip={t('developerPage.modeHint')}
        />
      </DeveloperSection>

      {confirmDisable && (
        <ConfirmDialog
          confirmLabel={t('developerPage.turnOff')}
          description={t('developerPage.modeHint')}
          onCancel={() => setConfirmDisable(false)}
          onConfirm={() => { setConfirmDisable(false); void disableDeveloperMode() }}
          title={t('developerPage.modeDisableTitle')}
        />
      )}
    </div>
  )
}

function DeveloperSection({ id, title, children }: { id?: string; title: string; children: ReactNode }) {
  return (
    <section className="scroll-mt-5 rounded-xl border bg-[hsl(var(--panel))] p-5" id={id}>
      <div className="text-[11px] font-medium uppercase tracking-widest text-[hsl(var(--muted))]">{title}</div>
      <div className="mt-5 grid gap-5">{children}</div>
    </section>
  )
}

function RoutePlane({
  plane,
  devices,
  globalValue,
  label,
  onDeviceChange,
  onGlobalChange,
  options,
  perDevice,
}: {
  plane: 'message' | 'file'
  devices: { deviceId: string; name: string }[]
  globalValue: string
  label: string
  onDeviceChange: (deviceId: string, value: string) => void
  onGlobalChange: (value: string) => void
  options: string[]
  perDevice: Record<string, string>
}) {
  const { t } = useTranslation()
  const [overridesOpen, setOverridesOpen] = useState(false)
  const overrideCount = Object.keys(perDevice).length

  return (
    <div className="grid scroll-mt-5 gap-3" id={`routing-${plane}`}>
      <div>
        <div className="text-[13px] font-medium text-[hsl(var(--text))]">{label}</div>
        <p className="mt-1 text-[12px] leading-relaxed text-[hsl(var(--muted))]">
          {t(`developerPage.${plane === 'message' ? 'envelopeDesc' : 'fileDesc'}`)}
        </p>
      </div>

      <div className="grid gap-2">
        <span className="text-[12px] font-medium text-[hsl(var(--text-secondary))]">{t('developerPage.default')}</span>
        <div aria-label={t('developerPage.default')} className="grid max-w-md grid-cols-3 gap-2" role="group">
          {options.map((option) => (
            <button
              aria-pressed={globalValue === option}
              className={cn(
                'flex items-center justify-center rounded-lg border px-3 py-2 text-[12px] font-medium transition-all',
                globalValue === option
                  ? 'border-[hsl(var(--text))] bg-[hsl(var(--text)/0.06)] text-[hsl(var(--text))]'
                  : 'border-[hsl(var(--border))] text-[hsl(var(--muted))] hover:bg-[hsl(var(--panel-2))] hover:text-[hsl(var(--text))]',
              )}
              key={option}
              onClick={() => onGlobalChange(option)}
              type="button"
            >
              {t(`developer.route.${option}`)}
            </button>
          ))}
        </div>
        <p className="text-[11px] leading-relaxed text-[hsl(var(--muted))]">
          {t(`developerPage.${plane}${globalValue[0].toUpperCase()}${globalValue.slice(1)}`)}
        </p>
      </div>

      <div>
        <button
          aria-expanded={overridesOpen}
          className="inline-flex items-center gap-1.5 text-[12px] font-medium text-[hsl(var(--text-secondary))] transition-colors hover:text-[hsl(var(--text))]"
          onClick={() => setOverridesOpen((open) => !open)}
          type="button"
        >
          <ChevronRight className={cn('h-3.5 w-3.5 transition-transform', overridesOpen && 'rotate-90')} />
          <span>{t('developerPage.overrides', { count: overrideCount })}</span>
        </button>

        {overridesOpen && (
          <div className="mt-2.5 space-y-2.5 rounded-lg border bg-[hsl(var(--panel-2)/0.3)] p-3">
            {devices.map((device) => (
              <div className="flex flex-wrap items-center justify-between gap-3" key={device.deviceId}>
                <div className="min-w-0">
                  <div className="truncate text-[13px] font-medium text-[hsl(var(--text))]">{device.name}</div>
                  <div className="mt-0.5 text-[11px] text-[hsl(var(--muted))]">
                    {t('developerPage.effective', { value: t(`developer.route.${perDevice[device.deviceId] ?? globalValue}`) })}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <Select
                    ariaLabel={device.name}
                    className="w-36"
                    onValueChange={(value) => onDeviceChange(device.deviceId, value)}
                    options={[
                      { value: 'inherit', label: t('developer.route.inherit') },
                      ...options.map((option) => ({ value: option, label: t(`developer.route.${option}`) })),
                    ]}
                    value={perDevice[device.deviceId] ?? 'inherit'}
                  />
                  {perDevice[device.deviceId] !== undefined && (
                    <Button onClick={() => onDeviceChange(device.deviceId, 'inherit')} size="sm" variant="ghost">
                      {t('developer.clear')}
                    </Button>
                  )}
                </div>
              </div>
            ))}
            {devices.length === 0 && (
              <div className="py-2 text-center text-[12px] text-[hsl(var(--muted))]">{t('common.empty')}</div>
            )}
          </div>
        )}
      </div>
    </div>
  )
}

function SwitchRow({
  label,
  tip,
  checked,
  onChange,
}: {
  label: string
  tip?: ReactNode
  checked: boolean
  onChange: (v: boolean) => void
}) {
  return (
    <div className="flex items-center justify-between gap-4 py-1">
      <div className="min-w-0">
        <div className="text-[13px] font-medium">{label}</div>
        {tip && <div className="mt-0.5 text-[11px] leading-relaxed text-[hsl(var(--muted))]">{tip}</div>}
      </div>
      <Switch checked={checked} onChange={(event) => onChange(event.target.checked)} />
    </div>
  )
}
