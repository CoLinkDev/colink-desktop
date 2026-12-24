import type { LucideIcon } from 'lucide-react'
import {
  AlertCircle,
  ArrowUpDown,
  Camera,
  Cast,
  CircleCheck,
  CircleX,
  Code2,
  FolderOpen,
  Info,
  Plus,
  RefreshCw,
  Settings2,
  SquarePen,
  Terminal,
  TriangleAlert,
  X,
} from 'lucide-react'
import type { CSSProperties, PropsWithChildren, ReactNode } from 'react'
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { NavLink, useBlocker, useLocation, useNavigate } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { Toaster, toast } from 'sonner'

import { readErrorMessage, useAppState } from '../hooks/use-app-state'
import { useCastBoardStatus } from '../hooks/use-castboard-status'
import { useLanPairingCandidates } from '../hooks/use-lan-pairing-candidates'
import { SIDEBAR_WIDTH_VAR, useSidebarWidth } from '../hooks/use-sidebar-width'
import {
  devicePlatformIcon,
  getCloudLabel,
  getDeviceStatusSummary,
  isDesktopPlatform,
} from '../lib/device-display'
import type { DeviceInfo } from '../lib/types'
import { cn, isWindows } from '../lib/utils'
import { AuthDialog } from './auth-dialog'
import { ControlConfirmDialog } from './control-confirm-dialog'
import { DestinationDeviceDialog } from './destination-device-dialog'
import { DeveloperHeaderMenu } from './developer-header-menu'
import { DeviceOverflowMenu } from './device-actions'
import { sortDevices } from './device-sidebar'
import { FileOfferDialog } from './file-offer-dialog'
import { SidebarResizeHandle } from './sidebar-resize-handle'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'
import { WindowControls } from './window-controls'

const DEVICE_ROUTE_PATHS = new Set(['/transfers', '/files', '/terminal', '/camera'])

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

interface DeviceTabItem {
  to: string
  label: string
  icon: LucideIcon
}

export function AppLayout({ children }: PropsWithChildren) {
  const navigate = useNavigate()
  const location = useLocation()
  const {
    bootstrapError,
    cloud,
    device,
    devices,
    session,
    theme,
    settingsDirty,
    settings,
    notesDraftDirty,
    notesDraftBusy,
    discardNotesDraft,
    terminalSessionActive,
    trafficStayOnPage,
    headerActions,
    refreshDevices,
  } = useAppState()
  const { t } = useTranslation()
  const castBoardStatus = useCastBoardStatus()
  const pairingCandidates = useLanPairingCandidates()

  const [isOnline, setIsOnline] = useState(() => (typeof navigator !== 'undefined' ? navigator.onLine : true))
  const [showAuthDialog, setShowAuthDialog] = useState(false)
  const [discardingNavigation, setDiscardingNavigation] = useState(false)
  const [refreshingDevices, setRefreshingDevices] = useState(false)

  const gridRef = useRef<HTMLDivElement>(null)
  const [sidebarWidth, setSidebarWidth] = useSidebarWidth()
  const sideRef = useRef<HTMLElement>(null)
  const sideContentRef = useRef<HTMLDivElement>(null)
  const devlistWrapRef = useRef<HTMLDivElement>(null)
  const devlistRef = useRef<HTMLDivElement>(null)
  const hlRef = useRef<HTMLSpanElement>(null)
  const hlPlacedRef = useRef(false)

  const tabsRef = useRef<HTMLDivElement>(null)
  const indRef = useRef<HTMLSpanElement>(null)
  const indPlacedRef = useRef(false)

  const lastTabByDeviceRef = useRef(new Map<string, string>())
  const trafficStayBlockedRef = useRef(false)

  useEffect(() => {
    const handleOnline = () => setIsOnline(true)
    const handleOffline = () => setIsOnline(false)
    window.addEventListener('online', handleOnline)
    window.addEventListener('offline', handleOffline)
    return () => {
      window.removeEventListener('online', handleOnline)
      window.removeEventListener('offline', handleOffline)
    }
  }, [])

  const lanHealthy = isOnline && !bootstrapError
  const isSettingsRoute = location.pathname === '/settings'
  const isDeviceRoute = DEVICE_ROUTE_PATHS.has(location.pathname)
  const isNotesRoute = location.pathname === '/notes'
  const isDeveloperRoute = location.pathname === '/developer' || location.pathname === '/developer/traffic'

  const peerDevices = useMemo(
    () =>
      sortDevices(
        devices.filter((item) => item.deviceId !== device?.deviceId),
        ['online-first', 'name-asc'],
      ),
    [device?.deviceId, devices],
  )

  const urlDeviceId = useMemo(
    () => new URLSearchParams(location.search).get('deviceId') ?? '',
    [location.search],
  )

  const activeDevice = useMemo<DeviceInfo | null>(
    () => (isDeviceRoute ? peerDevices.find((item) => item.deviceId === urlDeviceId) ?? null : null),
    [isDeviceRoute, peerDevices, urlDeviceId],
  )

  // Redirect invalid or missing deviceId to the first peer device.
  useEffect(() => {
    if (!isDeviceRoute || peerDevices.length === 0 || activeDevice) return
    const nextParams = new URLSearchParams(location.search)
    nextParams.set('deviceId', peerDevices[0].deviceId)
    navigate({ pathname: location.pathname, search: `?${nextParams.toString()}` }, { replace: true })
  }, [activeDevice, isDeviceRoute, location.pathname, location.search, navigate, peerDevices])

  // Redirect non-desktop devices away from /terminal to /transfers.
  useEffect(() => {
    if (location.pathname !== '/terminal' || !activeDevice || isDesktopPlatform(activeDevice.type)) return
    const nextParams = new URLSearchParams(location.search)
    nextParams.set('deviceId', activeDevice.deviceId)
    navigate({ pathname: '/transfers', search: `?${nextParams.toString()}` }, { replace: true })
  }, [activeDevice, location.pathname, location.search, navigate])

  // Remember the last active tab per device in memory.
  useEffect(() => {
    if (!isDeviceRoute || !activeDevice) return
    if (location.pathname === '/terminal' && !isDesktopPlatform(activeDevice.type)) return
    lastTabByDeviceRef.current.set(activeDevice.deviceId, location.pathname)
  }, [activeDevice, isDeviceRoute, location.pathname])

  const terminalRouteActive = terminalSessionActive && location.pathname === '/terminal'
  const notesRouteBlocked = (notesDraftDirty || notesDraftBusy) && isNotesRoute
  const trafficStayBlocked = trafficStayOnPage && location.pathname === '/developer/traffic'

  useEffect(() => {
    trafficStayBlockedRef.current = trafficStayBlocked
  }, [trafficStayBlocked])

  const blocker = useBlocker(({ nextLocation }) => {
    const pathnameChanged = nextLocation.pathname !== location.pathname
    const nextDeviceId = new URLSearchParams(nextLocation.search).get('deviceId') ?? ''
    const deviceChanged = isDeviceRoute && Boolean(activeDevice) && nextDeviceId !== urlDeviceId
    if (terminalRouteActive && (pathnameChanged || deviceChanged)) {
      return true
    }
    return pathnameChanged && (
      trafficStayBlocked || (settingsDirty && isSettingsRoute) || notesRouteBlocked
    )
  })

  async function handleBlockedProceed() {
    if (!notesRouteBlocked) {
      blocker.proceed?.()
      return
    }
    setDiscardingNavigation(true)
    try {
      if (await discardNotesDraft()) blocker.proceed?.()
    } finally {
      setDiscardingNavigation(false)
    }
  }

  useEffect(() => {
    if (blocker.state === 'blocked' && trafficStayBlocked) {
      blocker.reset()
      return
    }
    if (
      blocker.state === 'blocked' &&
      isNotesRoute &&
      !notesDraftDirty &&
      !notesDraftBusy
    ) {
      blocker.proceed()
    }
  }, [blocker, isNotesRoute, notesDraftBusy, notesDraftDirty, trafficStayBlocked])

  useEffect(() => {
    let unlisten: (() => void) | null = null

    void (async () => {
      try {
        unlisten = await listen<string>('shell-navigate', (event) => {
          if (trafficStayBlockedRef.current) return
          navigate(event.payload)
        })
      } catch {
        // Desktop runtime only.
      }
    })()

    return () => {
      unlisten?.()
    }
  }, [navigate])

  const handleRefreshDevices = useCallback(async () => {
    setRefreshingDevices(true)
    try {
      await refreshDevices()
    } catch (requestError) {
      toast.error(readErrorMessage(requestError))
    } finally {
      setRefreshingDevices(false)
    }
  }, [refreshDevices])

  const handleSelectDevice = useCallback(
    (target: DeviceInfo) => {
      const remembered = lastTabByDeviceRef.current.get(target.deviceId) ?? '/transfers'
      const targetPath = remembered === '/terminal' && !isDesktopPlatform(target.type) ? '/transfers' : remembered
      navigate(`${targetPath}?deviceId=${encodeURIComponent(target.deviceId)}`)
    },
    [navigate],
  )

  const deviceTabs = useMemo<DeviceTabItem[]>(() => {
    if (!activeDevice) return []
    const items: DeviceTabItem[] = [
      { to: '/transfers', label: t('tabs.transfers'), icon: ArrowUpDown },
      { to: '/files', label: t('tabs.files'), icon: FolderOpen },
    ]
    if (isDesktopPlatform(activeDevice.type)) {
      items.push({ to: '/terminal', label: t('tabs.terminal'), icon: Terminal })
    }
    items.push({ to: '/camera', label: t('tabs.camera'), icon: Camera })
    return items
  }, [activeDevice, t])

  // Sidebar sliding highlight placement (clipped inside device list scroll area).
  const placeHighlight = useCallback((animate: boolean) => {
    const hl = hlRef.current
    const side = sideRef.current
    const content = sideContentRef.current
    if (!hl || !side || !content) return
    const active = content.querySelector<HTMLElement>('[data-nav-active="true"]')
    if (!active) {
      hl.style.opacity = '0'
      return
    }
    const sideRect = side.getBoundingClientRect()
    const itemRect = active.getBoundingClientRect()
    let top = itemRect.top
    let bottom = itemRect.bottom
    const scroller = active.closest('[data-devlist="true"]')
    if (scroller) {
      const scRect = scroller.getBoundingClientRect()
      top = Math.max(top, scRect.top)
      bottom = Math.min(bottom, scRect.bottom)
    }
    const shouldAnimate = animate && hlPlacedRef.current && !prefersReducedMotion()
    if (!shouldAnimate) {
      hl.style.transition = 'none'
    }
    hl.style.transform = `translateY(${top - sideRect.top}px)`
    hl.style.height = `${Math.max(0, bottom - top)}px`
    hl.style.opacity = bottom > top ? '1' : '0'
    if (!shouldAnimate) {
      void hl.offsetWidth
      hl.style.transition = ''
    }
    hlPlacedRef.current = true
  }, [])

  const updateDevlistEdges = useCallback(() => {
    const wrap = devlistWrapRef.current
    const scroller = devlistRef.current
    if (!wrap || !scroller) return
    if (scroller.scrollTop > 0) {
      wrap.dataset.edgeTop = 'true'
    } else {
      delete wrap.dataset.edgeTop
    }
    if (scroller.scrollTop + scroller.clientHeight < scroller.scrollHeight - 1) {
      wrap.dataset.edgeBottom = 'true'
    } else {
      delete wrap.dataset.edgeBottom
    }
  }, [])

  useLayoutEffect(() => {
    placeHighlight(true)
    updateDevlistEdges()
  }, [activeDevice?.deviceId, isDeviceRoute, location.pathname, peerDevices.length, placeHighlight, session, settings.developerEnabled, updateDevlistEdges])

  useEffect(() => {
    const side = sideRef.current
    const scroller = devlistRef.current
    if (!side) return
    let scrollTimer: number | undefined
    const remeasure = () => {
      placeHighlight(false)
      updateDevlistEdges()
    }
    const handleScroll = () => {
      remeasure()
      if (!scroller) return
      scroller.dataset.scrolling = 'true'
      window.clearTimeout(scrollTimer)
      scrollTimer = window.setTimeout(() => {
        delete scroller.dataset.scrolling
      }, 800)
    }
    const handlePointerEnter = () => {
      if (scroller) scroller.dataset.hover = 'true'
    }
    const handlePointerLeave = () => {
      if (scroller) delete scroller.dataset.hover
    }
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(remeasure) : null
    observer?.observe(side)
    if (scroller) observer?.observe(scroller)
    scroller?.addEventListener('scroll', handleScroll, { passive: true })
    scroller?.addEventListener('pointerenter', handlePointerEnter)
    scroller?.addEventListener('pointerleave', handlePointerLeave)
    window.addEventListener('resize', remeasure)
    return () => {
      window.clearTimeout(scrollTimer)
      if (scroller) {
        delete scroller.dataset.scrolling
        delete scroller.dataset.hover
      }
      observer?.disconnect()
      scroller?.removeEventListener('scroll', handleScroll)
      scroller?.removeEventListener('pointerenter', handlePointerEnter)
      scroller?.removeEventListener('pointerleave', handlePointerLeave)
      window.removeEventListener('resize', remeasure)
    }
  }, [placeHighlight, updateDevlistEdges])

  // Device tab bar sliding indicator placement.
  const placeIndicator = useCallback((animate: boolean) => {
    const ind = indRef.current
    const bar = tabsRef.current
    if (!ind || !bar) {
      indPlacedRef.current = false
      return
    }
    const activeInner = bar.querySelector<HTMLElement>('[data-tab-active="true"] [data-tab-inner="true"]')
    if (!activeInner) {
      ind.style.opacity = '0'
      return
    }
    const barRect = bar.getBoundingClientRect()
    const innerRect = activeInner.getBoundingClientRect()
    const shouldAnimate = animate && indPlacedRef.current && !prefersReducedMotion()
    if (!shouldAnimate) {
      ind.style.transition = 'none'
    }
    ind.style.opacity = '1'
    ind.style.transform = `translateX(${innerRect.left - barRect.left}px)`
    ind.style.width = `${innerRect.width}px`
    if (!shouldAnimate) {
      void ind.offsetWidth
      ind.style.transition = ''
    }
    indPlacedRef.current = true
  }, [])

  useLayoutEffect(() => {
    if (!isDeviceRoute || !activeDevice) {
      indPlacedRef.current = false
      return
    }
    placeIndicator(true)
  }, [activeDevice, deviceTabs, isDeviceRoute, location.pathname, placeIndicator])

  useEffect(() => {
    if (!isDeviceRoute || !activeDevice) return
    const bar = tabsRef.current
    if (!bar) return
    const remeasure = () => placeIndicator(false)
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(remeasure) : null
    observer?.observe(bar)
    window.addEventListener('resize', remeasure)
    let disposed = false
    if (document.fonts?.ready) {
      void document.fonts.ready.then(() => {
        if (!disposed) remeasure()
      })
    }
    return () => {
      disposed = true
      observer?.disconnect()
      window.removeEventListener('resize', remeasure)
    }
  }, [activeDevice, isDeviceRoute, placeIndicator])

  const pageTitle = (() => {
    if (isDeviceRoute) return activeDevice?.name ?? t('nav.devices')
    if (isNotesRoute) return t('nav.notes')
    if (location.pathname === '/castboard') return t('nav.castboard')
    if (location.pathname === '/devices') return t('sidebar.addDevice')
    if (isDeveloperRoute) return t('developer.title')
    if (isSettingsRoute) return t('nav.settings')
    return 'CoLink Desktop'
  })()

  const activeDeviceStatus = activeDevice ? getDeviceStatusSummary(activeDevice, false, t) : null

  return (
    <>
      <div
        className="grid h-screen w-screen grid-cols-[var(--sidebar-width)_minmax(0,1fr)] overflow-hidden bg-[hsl(var(--sidebar))]"
        ref={gridRef}
        style={{ [SIDEBAR_WIDTH_VAR]: `${sidebarWidth}px` } as CSSProperties}
      >
        {/* Sidebar */}
        <aside className="relative flex min-h-0 flex-col select-none" ref={sideRef}>
          <span
            aria-hidden="true"
            className="pointer-events-none absolute left-[10px] right-[10px] top-0 h-0 rounded-[6px] bg-[hsl(var(--selected))] opacity-0 transition-[transform,height,opacity] duration-[360ms] ease-[var(--ease-out)]"
            ref={hlRef}
          />
          <div className="relative z-[1] flex min-h-0 flex-1 flex-col px-[10px] pb-[10px]" ref={sideContentRef}>
            {/* Brand */}
            <div className="flex h-[46px] shrink-0 items-center gap-[9px] pl-[10px]" data-tauri-drag-region>
              <BrandLogo />
              <span className="pointer-events-none font-display text-[15px] font-semibold tracking-[0.1px] text-[hsl(var(--text))]">
                CoLink Desktop
              </span>
            </div>

            {/* Primary items */}
            <nav className="flex flex-col gap-0.5">
              <SidebarNavItem icon={SquarePen} label={t('nav.notes')} to="/notes" />
              <SidebarNavItem
                icon={Cast}
                label={t('nav.castboard')}
                to="/castboard"
                trailing={castBoardStatus.state === 'open' ? (
                  <span className="ml-auto flex shrink-0 items-center gap-[5px] font-sans text-[11.5px] font-medium text-[hsl(var(--success))]">
                    <span className="h-[6px] w-[6px] rounded-full bg-[hsl(var(--success))] animate-pulse-soft" />
                    {t('castboard.running')}
                  </span>
                ) : undefined}
              />
            </nav>

            {/* Devices group header */}
            <div className="group/devhead mb-1 mt-4 flex items-center justify-between pl-[10px] pr-[2px]">
              <span className="text-[12px] text-[hsl(var(--muted))]">{t('nav.devices')}</span>
              <div className="flex items-center gap-0.5">
                <button
                  aria-label={t('common.refresh')}
                  className={cn(
                    'grid h-[22px] w-[22px] place-items-center rounded-[5px] text-[hsl(var(--muted))] opacity-0 transition-[opacity,background-color,color] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] focus-visible:opacity-100 group-hover/devhead:opacity-100 disabled:opacity-45',
                    refreshingDevices && 'opacity-100',
                  )}
                  disabled={refreshingDevices}
                  onClick={() => void handleRefreshDevices()}
                  title={t('common.refresh')}
                  type="button"
                >
                  <RefreshCw className={cn('h-3.5 w-3.5', refreshingDevices && 'animate-spin')} strokeWidth={1.7} />
                </button>
                <NavLink
                  aria-label={t('sidebar.addDevice')}
                  className={({ isActive }) =>
                    cn(
                      'inline-flex h-[22px] min-w-[22px] items-center justify-center gap-[3px] rounded-[5px] px-[4px] transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[hsl(var(--success))]',
                      isActive
                        ? 'bg-[hsl(var(--selected))] text-[hsl(var(--text))]'
                        : 'text-[hsl(var(--muted))] hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]',
                    )
                  }
                  title={t('sidebar.addDevice')}
                  to="/devices"
                >
                  <Plus className="h-3.5 w-3.5" strokeWidth={1.7} />
                  <PairingCountBadge count={pairingCandidates.length} />
                </NavLink>
              </div>
            </div>

            {/* Paired devices list (excludes local device) */}
            <div className="group/devlist relative flex min-h-0 flex-shrink flex-col" ref={devlistWrapRef}>
              <span
                aria-hidden="true"
                className="pointer-events-none absolute inset-x-0 top-0 z-[2] border-t border-[hsl(var(--border))] opacity-0 transition-opacity duration-150 group-data-[edge-top=true]/devlist:opacity-100"
              />
              <div
                className="colink-sidebar-scroll -mr-[10px] min-h-0 overflow-y-auto"
                data-devlist="true"
                ref={devlistRef}
              >
                {peerDevices.length === 0 ? (
                  <div className="px-[10px] py-2 text-[12px] text-[hsl(var(--muted))]">
                    {t('common.empty')}
                  </div>
                ) : (
                  peerDevices.map((item) => {
                    const Icon = devicePlatformIcon(item.type)
                    const status = getDeviceStatusSummary(item, false, t)
                    const selected = isDeviceRoute && activeDevice?.deviceId === item.deviceId
                    return (
                      <button
                        className={cn(
                          'flex h-[46px] w-full items-center gap-[10px] rounded-[6px] px-[10px] text-left transition-colors duration-150',
                          !selected && 'hover:bg-[hsl(var(--hover))]',
                        )}
                        data-nav-active={selected ? 'true' : undefined}
                        key={item.deviceId}
                        onClick={() => handleSelectDevice(item)}
                        type="button"
                      >
                        <Icon
                          className={cn(
                            'h-4 w-4 shrink-0 transition-colors duration-150',
                            selected ? 'text-[hsl(var(--text))]' : 'text-[hsl(var(--muted))]',
                          )}
                          strokeWidth={1.6}
                        />
                        <span className="flex min-w-0 flex-1 flex-col">
                          <span
                            className={cn(
                              'font-display truncate text-[13.5px] font-medium leading-[1.3] transition-colors duration-200',
                              !status.online ? 'text-[hsl(var(--muted))]' : 'text-[hsl(var(--text))]',
                            )}
                          >
                            {item.name}
                          </span>
                          <span
                            className={cn(
                              'truncate text-[12px] leading-[1.3]',
                              status.tone === 'warning' ? 'text-[hsl(var(--warning))]' : 'text-[hsl(var(--muted))]',
                            )}
                          >
                            {status.label}
                          </span>
                        </span>
                        <span
                          className={cn(
                            'h-[7px] w-[7px] shrink-0 rounded-full transition-colors duration-300',
                            status.tone === 'success'
                              ? 'bg-[hsl(var(--success))]'
                              : status.tone === 'warning'
                                ? 'bg-[hsl(var(--warning))]'
                                : 'bg-[hsl(var(--gray-dot))]',
                          )}
                        />
                      </button>
                    )
                  })
                )}
              </div>
              <span
                aria-hidden="true"
                className="pointer-events-none absolute inset-x-0 bottom-0 z-[2] border-t border-[hsl(var(--border))] opacity-0 transition-opacity duration-150 group-data-[edge-bottom=true]/devlist:opacity-100"
              />
            </div>

            {/* Bottom area */}
            <div className="mt-auto pt-2">
              {!session ? (
                <div className="mb-1.5 rounded-[8px] bg-[hsl(var(--hover))] px-3 pb-3 pt-2.5">
                  <div className="text-[13px] font-medium text-[hsl(var(--text))]">{t('cloud.notLoggedIn')}</div>
                  <p className="mb-2.5 mt-0.5 text-[12px] leading-[1.5] text-[hsl(var(--muted))]">
                    {t('sidebar.loginHint')}
                  </p>
                  <Button onClick={() => setShowAuthDialog(true)} size="sm" variant="primary">
                    {t('auth.login')}
                  </Button>
                </div>
              ) : (
                cloud.state !== 'connected' && (
                  <div className="mb-1 px-[10px] py-1 text-[12px] text-[hsl(var(--muted))]">
                    {getCloudLabel(cloud.state, cloud.attempt, t)}
                  </div>
                )
              )}

              {!lanHealthy && (
                <div className="mb-1 flex items-center gap-1.5 px-[10px] py-1 text-[12px] text-[hsl(var(--warning))]">
                  <AlertCircle className="h-3.5 w-3.5 shrink-0" strokeWidth={1.7} />
                  <span className="truncate">{t('sidebar.networkUnavailable')}</span>
                </div>
              )}

              <nav className="flex flex-col gap-0.5">
                {settings.developerEnabled && (
                  <SidebarNavItem icon={Code2} label={t('nav.developer')} to="/developer" />
                )}
                <SidebarNavItem icon={Settings2} label={t('nav.settings')} to="/settings" />
              </nav>
            </div>
          </div>
          <SidebarResizeHandle gridRef={gridRef} onChange={setSidebarWidth} width={sidebarWidth} />
        </aside>

        {/* Right column */}
        <div className="flex min-h-0 min-w-0 flex-col">
          {/* Title row */}
          {/* Doubles as the window title bar: empty areas drag the window (Windows hides the native one). */}
          <header
            className={cn('flex h-[46px] shrink-0 items-center gap-3 pl-6', isWindows ? 'pr-0' : 'pr-4')}
            data-tauri-drag-region
          >
            <div className="flex min-w-0 flex-1 items-center gap-[10px] select-none" data-tauri-drag-region>
              <h1 className="pointer-events-none font-display truncate text-[15px] font-semibold text-[hsl(var(--text))]">{pageTitle}</h1>
              {isDeviceRoute && activeDeviceStatus && (
                <span className="pointer-events-none flex shrink-0 items-center gap-1.5 whitespace-nowrap text-[12.5px] text-[hsl(var(--muted))]">
                  <span
                    className={cn(
                      'inline-block h-[7px] w-[7px] shrink-0 rounded-full',
                      activeDeviceStatus.tone === 'success'
                        ? 'bg-[hsl(var(--success))]'
                        : activeDeviceStatus.tone === 'warning'
                          ? 'bg-[hsl(var(--warning))]'
                          : 'bg-[hsl(var(--gray-dot))]',
                    )}
                  />
                  {activeDeviceStatus.longLabel}
                </span>
              )}
            </div>

            <div className="flex shrink-0 items-center gap-2">
              {headerActions}
              <DeveloperHeaderMenu />
            </div>
            <WindowControls />
          </header>

          {/* Main surface layer */}
          <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden rounded-tl-[8px] border-l border-t border-[hsl(var(--border))] bg-[hsl(var(--panel))]">
            {isDeviceRoute ? (
              peerDevices.length === 0 ? (
                <div className="flex flex-1 flex-col items-center justify-center px-6 pb-10 text-center">
                  <div className="font-display text-[14px] font-semibold text-[hsl(var(--text))]">{t('common.empty')}</div>
                  <p className="mt-1 text-[13px] text-[hsl(var(--muted))]">{t('devices.empty')}</p>
                  <Button className="mt-4" onClick={() => navigate('/devices')} variant="secondary">
                    <Plus className="h-4 w-4" />
                    {t('sidebar.addDevice')}
                  </Button>
                </div>
              ) : activeDevice ? (
                <>
                  <div
                    className="relative flex h-[44px] shrink-0 items-stretch border-b border-[hsl(var(--border))] pl-3 pr-[10px]"
                    ref={tabsRef}
                  >
                    <div className="flex items-stretch" role="tablist">
                      {deviceTabs.map((tab) => {
                        const isActive = location.pathname === tab.to
                        const Icon = tab.icon
                        return (
                          <button
                            aria-selected={isActive}
                            className={cn(
                              'flex items-center px-3 text-[13.5px] font-medium transition-colors duration-150',
                              isActive
                                ? 'text-[hsl(var(--text))]'
                                : 'text-[hsl(var(--text-secondary))] hover:text-[hsl(var(--text))]',
                            )}
                            data-tab-active={isActive ? 'true' : undefined}
                            key={tab.to}
                            onClick={() => navigate(`${tab.to}?deviceId=${encodeURIComponent(activeDevice.deviceId)}`)}
                            role="tab"
                            type="button"
                          >
                            <span className="flex h-full items-center gap-[7px]" data-tab-inner="true">
                              <Icon
                                className={cn(
                                  'h-4 w-4 shrink-0 transition-colors duration-150',
                                  isActive ? 'text-[hsl(var(--text))]' : 'text-[hsl(var(--muted))]',
                                )}
                                strokeWidth={1.6}
                              />
                              <span>{tab.label}</span>
                            </span>
                          </button>
                        )
                      })}
                    </div>
                    <span
                      aria-hidden="true"
                      className="pointer-events-none absolute -bottom-[1px] left-0 h-[2px] w-0 rounded-[2px] bg-[hsl(var(--text))] opacity-0 transition-[transform,width] duration-[340ms] ease-[var(--ease-out)]"
                      ref={indRef}
                    />
                    <div className="ml-auto flex items-center">
                      <DeviceOverflowMenu device={activeDevice} />
                    </div>
                  </div>
                  <div className="flex min-h-0 flex-1 flex-col overflow-hidden animate-page-enter" key={location.pathname}>
                    {children}
                  </div>
                </>
              ) : null
            ) : (
              <main
                className={cn(
                  'min-h-0 flex-1 animate-page-enter',
                  isNotesRoute ? 'overflow-hidden' : 'overflow-y-auto px-6 py-5',
                )}
                key={location.pathname}
              >
                {children}
              </main>
            )}
          </div>
        </div>
      </div>

      <Dialog
        className="w-[384px] px-5 pb-4 pt-5"
        dismissible={false}
        open={blocker.state === 'blocked' && !trafficStayBlocked}
      >
        <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">
          {t(notesRouteBlocked ? 'notes.discardChangesTitle' : terminalRouteActive ? 'terminal.leaveTitle' : 'settings.unsavedChangesTitle')}
        </h3>
        <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
          {t(notesRouteBlocked ? 'notes.discardChangesDescription' : terminalRouteActive ? 'terminal.leaveDescription' : 'settings.unsavedChangesDesc')}
        </p>

        <div className="mt-5 flex items-center justify-end gap-2">
          <Button
            disabled={discardingNavigation}
            onClick={() => blocker.reset?.()}
            variant="secondary"
          >
            {t('common.cancel')}
          </Button>
          <Button
            disabled={discardingNavigation || notesDraftBusy}
            onClick={() => { void handleBlockedProceed() }}
            variant="danger"
          >
            {t(notesRouteBlocked ? 'notes.discardChanges' : terminalRouteActive ? 'terminal.leave' : 'settings.leave')}
          </Button>
        </div>
      </Dialog>

      <AuthDialog open={showAuthDialog} onClose={() => setShowAuthDialog(false)} />
      <ControlConfirmDialog />
      <DestinationDeviceDialog />
      <FileOfferDialog />

      {/* Toast Notification Container */}
      <Toaster
        closeButton
        gap={10}
        icons={{
          success: <CircleCheck className="h-4 w-4 text-[hsl(var(--success))]" strokeWidth={1.6} />,
          error: <CircleX className="h-4 w-4 text-[hsl(var(--danger))]" strokeWidth={1.6} />,
          warning: <TriangleAlert className="h-4 w-4 text-[hsl(var(--warning))]" strokeWidth={1.6} />,
          info: <Info className="h-4 w-4 text-[hsl(var(--muted))]" strokeWidth={1.6} />,
          close: <X className="h-[11px] w-[11px]" strokeWidth={2} />,
        }}
        offset={{ bottom: 'var(--toast-offset-bottom, 16px)', right: 16 }}
        position="bottom-right"
        theme={theme === 'auto' ? 'system' : theme}
        toastOptions={{
          unstyled: true,
          classNames: {
            toast:
              'group flex w-[356px] items-start gap-[10px] rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--elev))] py-3 pl-[13px] pr-[14px] text-[13px] leading-[1.45] text-[hsl(var(--text))] [box-shadow:var(--shadow-toast)]',
            icon: 'mt-[1px] flex h-4 w-4 shrink-0 items-center justify-center',
            content: 'min-w-0 flex-1',
            title: 'block text-[13px] font-medium leading-[1.45] text-[hsl(var(--text))]',
            description: 'mt-[1px] block break-words text-[12.5px] leading-[1.45] text-[hsl(var(--text-secondary))]',
            actionButton:
              'inline-flex h-[28px] shrink-0 items-center justify-center self-center whitespace-nowrap rounded-[6px] border border-[hsl(var(--border-strong))] bg-[hsl(var(--panel))] px-[10px] text-[12.5px] font-medium text-[hsl(var(--text))] transition-colors duration-150 hover:bg-[hsl(var(--hover-2))]',
            cancelButton:
              'inline-flex h-[28px] shrink-0 items-center justify-center self-center whitespace-nowrap rounded-[6px] border border-[hsl(var(--border-strong))] bg-transparent px-[10px] text-[12.5px] font-medium text-[hsl(var(--text-secondary))] transition-colors duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]',
            closeButton:
              'absolute -left-[7px] -top-[7px] z-[1] grid h-5 w-5 place-items-center rounded-full border border-[hsl(var(--border))] bg-[hsl(var(--elev))] text-[hsl(var(--muted))] opacity-0 transition-[opacity,color] duration-150 hover:text-[hsl(var(--text))] focus-visible:opacity-100 group-hover:opacity-100',
          },
        }}
      />
    </>
  )
}

function BrandLogo() {
  return (
    <svg
      aria-hidden="true"
      className="pointer-events-none h-[19px] w-[19px] shrink-0 text-[hsl(var(--text))]"
      fill="none"
      viewBox="48 44 393 393"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path
        d="M420.523 214.076 A182 182 0 1 0 218.076 416.523 A32 32 0 0 0 220.1721 352.5574 A118 118 0 1 1 356.5574 216.1721 A32 32 0 0 0 420.523 214.076 Z"
        fill="currentColor"
      />
      <circle cx="346.07" cy="342.07" fill="#26BC75" r="85" />
    </svg>
  )
}

function PairingCountBadge({ count }: { count: number }) {
  const { t } = useTranslation()
  const visible = count > 0
  const [rendered, setRendered] = useState(visible)
  const [exiting, setExiting] = useState(false)
  const [prevVisible, setPrevVisible] = useState(visible)
  const [lastCount, setLastCount] = useState(count)

  if (count > 0 && count !== lastCount) {
    setLastCount(count)
  }

  if (visible !== prevVisible) {
    setPrevVisible(visible)
    if (visible) {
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
    }, 180)
    return () => window.clearTimeout(timer)
  }, [exiting])

  if (!rendered) return null
  const displayCount = visible ? count : lastCount
  const label = t('sidebar.pairingCandidates', { count: displayCount })

  return (
    <span
      aria-label={label}
      className={cn(
        'ml-auto inline-flex h-[14px] min-w-[14px] shrink-0 items-center justify-center rounded-full bg-[hsl(var(--accent))] px-[3px] text-[10px] font-medium leading-none text-[hsl(var(--accent-foreground))]',
        exiting ? 'animate-badge-out' : 'animate-badge-in',
      )}
      onAnimationEnd={(event) => {
        if (event.target === event.currentTarget && exiting) {
          setRendered(false)
          setExiting(false)
        }
      }}
      title={label}
    >
      {displayCount > 9 ? '9+' : displayCount}
    </span>
  )
}

interface SidebarNavItemProps {
  icon: LucideIcon
  label: string
  to: string
  className?: string
  trailing?: ReactNode
}

function SidebarNavItem({ icon: Icon, label, to, className, trailing }: SidebarNavItemProps) {
  return (
    <NavLink
      className={({ isActive }) =>
        cn(
          'flex h-[34px] w-full items-center gap-[10px] rounded-[6px] px-[10px] font-display text-[13.5px] font-medium transition-colors duration-150',
          isActive
            ? 'text-[hsl(var(--text))]'
            : 'text-[hsl(var(--text-secondary))] hover:bg-[hsl(var(--hover))]',
          !isActive && className,
        )
      }
      to={to}
    >
      {({ isActive }) => (
        <span
          className="flex h-full w-full items-center gap-[10px]"
          data-nav-active={isActive ? 'true' : undefined}
        >
          <Icon
            className={cn(
              'h-4 w-4 shrink-0 transition-colors duration-150',
              isActive ? 'text-[hsl(var(--text))]' : 'text-[hsl(var(--muted))]',
            )}
            strokeWidth={1.6}
          />
          {/* Google Sans sits ~1px high in its line box; nudge it onto the icon's optical center. */}
          <span className="min-w-0 translate-y-px truncate">{label}</span>
          {trailing}
        </span>
      )}
    </NavLink>
  )
}
