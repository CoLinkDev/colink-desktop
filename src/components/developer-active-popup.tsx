import { useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import { Activity, Bug, ChevronDown } from 'lucide-react'
import { useLocation, useNavigate } from 'react-router-dom'
import { useTranslation } from 'react-i18next'

import { useAppState } from '../hooks/use-app-state'
import { restErrorLabel, tunnelOperations } from '../lib/developer-labels'
import { dragPopup, isPopupDrag, popupPosition, POPUP_MARGIN, type PopupPoint } from '../lib/developer-popup-position'
import { TrafficMonitorModal } from './developer-traffic-view'
import { Button } from './ui/button'

const DEFAULT_BOTTOM_INSET = 88

function readPopupBottomMargin(): number {
  if (typeof document === 'undefined') return DEFAULT_BOTTOM_INSET
  const raw = document.documentElement.style.getPropertyValue('--toast-offset-bottom').trim()
  const parsed = Number.parseFloat(raw)
  if (!Number.isFinite(parsed) || parsed <= 0) return DEFAULT_BOTTOM_INSET
  return Math.max(DEFAULT_BOTTOM_INSET, Math.round(parsed) + 16)
}

export function DeveloperActivePopup() {
  const navigate = useNavigate()
  const { pathname } = useLocation()
  const { t } = useTranslation()
  const { developer, devices, resetDeveloperOverrides, settings } = useAppState()
  const [expanded, setExpanded] = useState(false)
  const [trafficOpen, setTrafficOpen] = useState(false)
  const [fraction, setFraction] = useState<PopupPoint>({ x: 1, y: 1 })
  const popupRef = useRef<HTMLDivElement>(null)
  const gesture = useRef<{ pointerId: number; start: PopupPoint; last: PopupPoint; dragging: boolean } | null>(null)
  const suppressClick = useRef(false)

  // Clear modal state as soon as developer mode is disabled, including on re-enable.
  if (!settings.developerEnabled && trafficOpen) setTrafficOpen(false)
  if (!settings.developerEnabled && expanded) setExpanded(false)

  useLayoutEffect(() => {
    if (!settings.developerEnabled) {
      gesture.current = null
      suppressClick.current = false
      return
    }
    const popup = popupRef.current
    if (!popup) return
    const position = () => {
      const point = popupPosition(
        fraction,
        { width: window.innerWidth, height: window.innerHeight },
        popup.getBoundingClientRect(),
        POPUP_MARGIN,
        readPopupBottomMargin(),
      )
      popup.style.left = `${point.x}px`
      popup.style.top = `${point.y}px`
    }
    position()
    const observer = new ResizeObserver(position)
    observer.observe(popup)
    const styleObserver = new MutationObserver(position)
    styleObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
    window.addEventListener('resize', position)
    return () => {
      observer.disconnect()
      styleObserver.disconnect()
      window.removeEventListener('resize', position)
    }
  }, [expanded, fraction, settings.developerEnabled])

  function startDrag(event: ReactPointerEvent<HTMLElement>) {
    if (event.button !== 0 || !event.isPrimary || gesture.current) return
    suppressClick.current = false
    const point = { x: event.clientX, y: event.clientY }
    gesture.current = { pointerId: event.pointerId, start: point, last: point, dragging: false }
    // Capture on the button itself so an ordinary click still reaches that button.
    const target = (event.target as Element).closest('button') ?? event.currentTarget
    target.setPointerCapture(event.pointerId)
  }

  function moveDrag(event: ReactPointerEvent<HTMLDivElement>) {
    const current = gesture.current
    const popup = popupRef.current
    if (!current || current.pointerId !== event.pointerId || !popup) return
    const point = { x: event.clientX, y: event.clientY }
    if (!current.dragging && !isPopupDrag({ x: point.x - current.start.x, y: point.y - current.start.y })) return
    current.dragging = true
    suppressClick.current = true
    event.preventDefault()
    const delta = { x: point.x - current.last.x, y: point.y - current.last.y }
    current.last = point
    const viewport = { width: window.innerWidth, height: window.innerHeight }
    const size = popup.getBoundingClientRect()
    const bottomMargin = readPopupBottomMargin()
    setFraction((previous) => dragPopup(previous, delta, viewport, size, POPUP_MARGIN, bottomMargin))
  }

  function endDrag(event: ReactPointerEvent<HTMLDivElement>) {
    if (gesture.current?.pointerId !== event.pointerId) return
    if (event.type === 'pointerup') moveDrag(event)
    else suppressClick.current = true
    gesture.current = null
  }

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

  return (
    <>
      <div
        className="fixed z-40 w-max"
        onClickCapture={(event) => {
          if (suppressClick.current && event.detail !== 0) {
            event.preventDefault()
            event.stopPropagation()
            suppressClick.current = false
          }
        }}
        onLostPointerCapture={endDrag}
        onPointerDownCapture={(event) => {
          // A cancelled drag may have no click; never swallow the next interaction.
          if (!gesture.current && event.button === 0) suppressClick.current = false
        }}
        onPointerCancel={endDrag}
        onPointerMove={moveDrag}
        onPointerUp={endDrag}
        ref={popupRef}
      >
        {!expanded ? (
          <button
            aria-expanded={false}
            aria-label={t('developer.expand')}
            className="relative flex h-10 w-10 touch-none select-none items-center justify-center rounded-full border border-[hsl(var(--border))] bg-[hsl(var(--elev))] text-[hsl(var(--accent))] [box-shadow:var(--shadow-pop)] transition-colors hover:bg-[hsl(var(--hover))] cursor-grab active:cursor-grabbing"
            onClick={() => setExpanded(true)}
            onPointerDown={startDrag}
            title={t('developer.expand')}
            type="button"
          >
            <Bug aria-hidden="true" className="h-5 w-5" />
            {activeItems.length > 0 && <span aria-hidden="true" className="absolute right-0.5 top-0.5 h-2 w-2 rounded-full bg-[hsl(var(--accent))] ring-2 ring-[hsl(var(--panel))]" />}
          </button>
        ) : (
          <section
            aria-label={t('developer.title')}
            className="flex max-h-[calc(100vh-40px)] w-80 max-w-[calc(100vw-40px)] flex-col overflow-y-auto rounded-[12px] border border-[hsl(var(--border))] bg-[hsl(var(--elev))] [box-shadow:var(--shadow-pop)] sm:w-96"
          >
            <div className="flex shrink-0 touch-none select-none items-center gap-2 p-3 cursor-grab active:cursor-grabbing" onPointerDown={startDrag}>
              <Bug aria-hidden="true" className="h-5 w-5 shrink-0 text-[hsl(var(--accent))]" />
              <div className="min-w-0 flex-1 text-[13px] font-semibold text-[hsl(var(--text))]">
                {activeItems.length > 0 ? t('developerPage.active', { count: activeItems.length }) : t('developer.title')}
              </div>
              {settings.recordTraffic && (
                <span className="rounded-full bg-[hsl(var(--accent)/0.1)] px-2 py-0.5 text-[10px] font-medium text-[hsl(var(--accent))]">
                  {t('developer.recording')}
                </span>
              )}
              <button
                aria-expanded={true}
                aria-label={t('developer.collapse')}
                className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[hsl(var(--muted))] transition-colors hover:bg-[hsl(var(--panel-2))] hover:text-[hsl(var(--text))]"
                onClick={() => setExpanded(false)}
                title={t('developer.collapse')}
                type="button"
              >
                <ChevronDown aria-hidden="true" className="h-4 w-4" />
              </button>
            </div>
            {activeItems.length > 0 && (
              <div className="mx-3 grid max-h-56 min-h-0 shrink-0 gap-1 overflow-y-auto rounded-lg bg-[hsl(var(--panel-2))] p-1">
                {activeItems.map((item) => (
                  <button
                    className="rounded-md px-2 py-2 text-left text-[12px] text-[hsl(var(--text-secondary))] [overflow-wrap:anywhere] hover:bg-[hsl(var(--panel))]"
                    key={item.text}
                    onClick={() => { setExpanded(false); navigate(`/developer#${item.anchor}`) }}
                    type="button"
                  >
                    {item.text}
                  </button>
                ))}
              </div>
            )}
            <div className="flex shrink-0 flex-wrap justify-end gap-2 p-3">
              {!onTrafficPage && (
                <Button className="h-auto min-h-8 max-w-full whitespace-normal py-1.5" onClick={() => { setExpanded(false); setTrafficOpen(true) }} size="sm" variant="secondary">
                  <Activity aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                  {t('developer.trafficMonitor')}
                </Button>
              )}
              <Button className="h-auto min-h-8 max-w-full whitespace-normal py-1.5" onClick={() => { setExpanded(false); navigate('/developer') }} size="sm" variant="secondary">
                {t('developer.open')}
              </Button>
              {activeItems.length > 0 && (
                <Button className="h-auto min-h-8 max-w-full whitespace-normal py-1.5" onClick={() => { void resetDeveloperOverrides() }} size="sm" variant="danger">
                  {t('developer.resetAll')}
                </Button>
              )}
            </div>
          </section>
        )}
      </div>

      {trafficOpen && <TrafficMonitorModal onClose={() => setTrafficOpen(false)} />}
    </>
  )
}
