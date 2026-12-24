import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { Activity, Bug } from 'lucide-react'
import { useLocation, useNavigate } from 'react-router-dom'
import { useTranslation } from 'react-i18next'

import { useAppState } from '../hooks/use-app-state'
import { restErrorLabel, tunnelOperations } from '../lib/developer-labels'
import { cn } from '../lib/utils'
import { TrafficMonitorModal } from './developer-traffic-view'
import { Button } from './ui/button'

const EXIT_FALLBACK_MS = 130

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

export function DeveloperHeaderMenu() {
  const navigate = useNavigate()
  const { pathname } = useLocation()
  const { t } = useTranslation()
  const { developer, devices, resetDeveloperOverrides, settings } = useAppState()

  const [open, setOpen] = useState(false)
  const [rendered, setRendered] = useState(false)
  const [exiting, setExiting] = useState(false)
  const [prevOpen, setPrevOpen] = useState(false)
  const [trafficOpen, setTrafficOpen] = useState(false)
  const [panelPosition, setPanelPosition] = useState({ top: 0, right: 16 })

  const triggerRef = useRef<HTMLButtonElement>(null)
  const panelRef = useRef<HTMLElement>(null)

  // Clear modal/popover state as soon as developer mode is disabled, including on re-enable.
  if (!settings.developerEnabled && trafficOpen) setTrafficOpen(false)
  if (!settings.developerEnabled && open) setOpen(false)
  if (!settings.developerEnabled && rendered) {
    setRendered(false)
    setExiting(false)
  }

  if (open !== prevOpen) {
    setPrevOpen(open)
    if (open) {
      setRendered(true)
      setExiting(false)
    } else if (rendered) {
      if (prefersReducedMotion()) {
        setRendered(false)
        setExiting(false)
      } else {
        setExiting(true)
      }
    }
  }

  useEffect(() => {
    if (!exiting) return
    const timer = window.setTimeout(() => {
      setRendered(false)
      setExiting(false)
    }, EXIT_FALLBACK_MS)
    return () => window.clearTimeout(timer)
  }, [exiting])

  useLayoutEffect(() => {
    if (!open) return
    const updatePosition = () => {
      const rect = triggerRef.current?.getBoundingClientRect()
      if (!rect) return
      setPanelPosition({
        top: Math.round(rect.bottom + 6),
        right: Math.max(12, Math.round(window.innerWidth - rect.right)),
      })
    }
    updatePosition()
    window.addEventListener('resize', updatePosition)
    window.addEventListener('scroll', updatePosition, true)
    return () => {
      window.removeEventListener('resize', updatePosition)
      window.removeEventListener('scroll', updatePosition, true)
    }
  }, [open])

  useEffect(() => {
    if (!open || !rendered) return
    panelRef.current?.focus({ preventScroll: true })
  }, [open, rendered])

  useEffect(() => {
    if (!open) return
    const closeOnOutsidePointer = (event: PointerEvent) => {
      const target = event.target as Node
      if (!triggerRef.current?.contains(target) && !panelRef.current?.contains(target)) {
        setOpen(false)
      }
    }
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation()
        setOpen(false)
        triggerRef.current?.focus()
      }
    }
    document.addEventListener('pointerdown', closeOnOutsidePointer)
    document.addEventListener('keydown', closeOnEscape)
    return () => {
      document.removeEventListener('pointerdown', closeOnOutsidePointer)
      document.removeEventListener('keydown', closeOnEscape)
    }
  }, [open])

  const activeItems: { text: string; anchor: string }[] = []
  for (const [plane, global, overrides] of [
    ['message', developer.routes.messageGlobal, developer.routes.messageDevices],
    ['file', developer.routes.fileGlobal, developer.routes.fileDevices],
  ] as const) {
    for (const [target, mode] of [...(global === 'auto' ? [] : [['*', global]]), ...Object.entries(overrides)]) {
      const name = target === '*' ? t('developer.global') : devices.find((d) => d.deviceId === target)?.name || target.slice(0, 8)
      activeItems.push({ anchor: `routing-${plane}`, text: `${t('developerPage.routing')} · ${t(plane === 'file' ? 'developerPage.fileData' : 'developerPage.envelopes')} → ${name}: ${t(`developer.route.${mode}`)}` })
    }
  }
  for (const [transport, titleKey, config] of [
    ['lan', 'developerPage.cat_lan', developer.faults.lan],
    ['cloud', 'developerPage.cat_cloud', developer.faults.cloud],
    ['tunnel', 'developerPage.cat_tunnel', developer.faults.tunnel],
  ] as const) {
    const title = t(titleKey)
    const add = (text: string) => activeItems.push({ anchor: `fault-${transport}`, text: `${t('developer.faultInjection')} · ${title}: ${text}` })
    if ('send' in config && config.send && config.send.remaining > 0) add(`${t('developerPage.send')} (${config.send.prefix || '*'}), ${t('developer.remaining', { count: config.send.remaining })}`)
    if ('stream' in config && config.stream && (config.stream.repeat === 'everyAttempt' || !config.stream.fired)) add(`${t('developerPage.stream')} · ${config.stream.afterBytes ? `${config.stream.afterBytes / 1048576} MB` : `${config.stream.afterSeconds} s`} (${t(`developerPage.${config.stream.repeat}`)})`)
    if ('bandwidthKbps' in config && config.bandwidthKbps) add(`${config.bandwidthKbps} KB/s`)
    if ('rest' in config && config.rest && config.rest.remaining > 0) add(`${config.rest.operation === 'any' ? t('developerPage.any') : tunnelOperations[config.rest.operation]}: ${restErrorLabel(config.rest.error, t)}, ${t('developer.remaining', { count: config.rest.remaining })}`)
    if ('node' in config && config.node && config.node.remaining > 0) add(`${t(config.node.closeCode ? 'developerPage.pairedClose' : 'developerPage.connectFail')}${config.node.closeCode ? ` ${config.node.closeCode}` : ''}, ${t('developer.remaining', { count: config.node.remaining })}`)
  }
  const server = developer.faults.server
  if (server && server.remaining > 0) {
    const error = typeof server.error === 'object' ? String(server.error.code) : server.error.startsWith('http') ? server.error.replace('http', 'HTTP ') : t(`developerPage.${server.error}`)
    activeItems.push({ anchor: 'fault-server', text: `${t('developer.faultInjection')} · ${t('developerPage.cat_server')}: ${server.pathPrefix || '*'} → ${error}, ${t('developer.remaining', { count: server.remaining })}` })
  }

  if (!settings.developerEnabled) return null

  const onTrafficPage = pathname === '/developer/traffic'
  const onDeveloperPage = pathname === '/developer'

  return (
    <>
      <button
        aria-expanded={open}
        aria-haspopup="dialog"
        className={cn(
          'inline-flex h-[28px] shrink-0 items-center gap-1.5 rounded-full border border-[hsl(var(--border))] px-2.5 text-[12.5px] font-medium text-[hsl(var(--text))] transition-colors duration-150',
          open
            ? 'bg-[hsl(var(--selected))]'
            : 'bg-[hsl(var(--panel))] hover:bg-[hsl(var(--hover))]',
        )}
        onClick={() => setOpen((current) => !current)}
        ref={triggerRef}
        type="button"
      >
        {settings.recordTraffic && (
          <span
            aria-hidden="true"
            className="h-[6px] w-[6px] shrink-0 rounded-full bg-[hsl(var(--danger))] animate-pulse-soft"
          />
        )}
        <Bug aria-hidden="true" className="h-[15px] w-[15px] shrink-0 text-[hsl(var(--muted))]" strokeWidth={1.65} />
        <span>{t('developer.title')}</span>
        {activeItems.length > 0 && (
          <span className="inline-flex h-[17px] min-w-[17px] items-center justify-center rounded-full bg-[hsl(var(--accent)/0.12)] px-1 text-[11px] font-semibold leading-none tabular-nums text-[hsl(var(--accent))]">
            {activeItems.length}
          </span>
        )}
      </button>

      {rendered && createPortal(
        <section
          aria-label={t('developer.title')}
          className={cn(
            'fixed z-[75] flex w-[340px] max-w-[calc(100vw-24px)] flex-col overflow-hidden rounded-[12px] border border-[hsl(var(--border))] bg-[hsl(var(--elev))] outline-none [box-shadow:var(--shadow-pop)]',
            exiting ? 'pointer-events-none animate-devmenu-out' : 'animate-devmenu-in',
          )}
          data-state={exiting ? 'closed' : 'open'}
          onAnimationEnd={(event) => {
            if (event.target === event.currentTarget && exiting) {
              setRendered(false)
              setExiting(false)
            }
          }}
          ref={panelRef}
          role="dialog"
          style={{ top: panelPosition.top, right: panelPosition.right }}
          tabIndex={-1}
        >
          <div className="flex shrink-0 items-center gap-2 border-b border-[hsl(var(--border))] px-3.5 py-2.5">
            <Bug aria-hidden="true" className="h-4 w-4 shrink-0 text-[hsl(var(--muted))]" strokeWidth={1.65} />
            <div className="min-w-0 flex-1 truncate text-[13px] font-semibold text-[hsl(var(--text))]">
              {activeItems.length > 0 ? t('developerPage.active', { count: activeItems.length }) : t('developer.title')}
            </div>
            {settings.recordTraffic && (
              <span className="inline-flex shrink-0 items-center gap-1 rounded-full bg-[hsl(var(--danger)/0.12)] px-2 py-0.5 text-[11px] font-medium text-[hsl(var(--danger))]">
                <span aria-hidden="true" className="h-[5px] w-[5px] rounded-full bg-[hsl(var(--danger))] animate-pulse-soft" />
                {t('developer.recording')}
              </span>
            )}
          </div>

          <div className="colink-select-scroll max-h-[216px] min-h-0 overflow-y-auto p-1.5">
            {activeItems.length > 0 ? (
              activeItems.map((item) => (
                <button
                  className="block w-full rounded-[6px] px-2.5 py-2 text-left text-[13px] leading-[1.4] text-[hsl(var(--text-secondary))] transition-colors duration-100 [overflow-wrap:anywhere] hover:bg-[hsl(var(--elev-hover))] hover:text-[hsl(var(--text))]"
                  key={item.text}
                  onClick={() => {
                    setOpen(false)
                    navigate(`/developer#${item.anchor}`)
                  }}
                  type="button"
                >
                  {item.text}
                </button>
              ))
            ) : (
              <div className="px-2.5 py-3 text-[12.5px] text-[hsl(var(--muted))]">
                {t('developer.noActiveItems')}
              </div>
            )}
          </div>

          <div className="flex shrink-0 flex-wrap items-center gap-2 border-t border-[hsl(var(--border))] px-3 py-2.5">
            {activeItems.length > 0 && (
              <Button
                onClick={() => { void resetDeveloperOverrides() }}
                size="sm"
                variant="danger"
              >
                {t('developer.resetAll')}
              </Button>
            )}
            <div className="ml-auto flex flex-wrap items-center justify-end gap-2">
              {!onTrafficPage && (
                <Button
                  onClick={() => {
                    setOpen(false)
                    setTrafficOpen(true)
                  }}
                  size="sm"
                  variant="secondary"
                >
                  <Activity aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                  {t('developer.trafficMonitor')}
                </Button>
              )}
              {!onDeveloperPage && (
                <Button
                  onClick={() => {
                    setOpen(false)
                    navigate('/developer')
                  }}
                  size="sm"
                  variant="secondary"
                >
                  {t('developer.open')}
                </Button>
              )}
            </div>
          </div>
        </section>,
        document.body,
      )}

      {trafficOpen && <TrafficMonitorModal onClose={() => setTrafficOpen(false)} />}
    </>
  )
}
