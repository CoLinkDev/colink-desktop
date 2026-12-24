import type { LucideIcon } from 'lucide-react'
import { ArrowUpDown, Camera, Cast, CircleCheck, CircleX, Code2, Computer, FolderOpen, Info, Laptop, LogIn, LogOut, Moon, Save, Settings2, SquarePen, Sun, Terminal, TriangleAlert, X } from 'lucide-react'
import type { TFunction } from 'i18next'
import type { PropsWithChildren } from 'react'
import { useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { NavLink, useNavigate, useLocation, useBlocker } from 'react-router-dom'
import { useTranslation } from 'react-i18next'

import { Toaster } from 'sonner'

import { useAppState, readErrorMessage } from '../hooks/use-app-state'
import { cn } from '../lib/utils'
import { AuthDialog } from './auth-dialog'
import { DestinationDeviceDialog } from './destination-device-dialog'
import { DeveloperActivePopup } from './developer-active-popup'
import { FileOfferDialog } from './file-offer-dialog'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'
import { Segmented } from './ui/segmented'

export function AppLayout({ children }: PropsWithChildren) {
  const navigate = useNavigate()
  const location = useLocation()
  const {
    bootstrapError,
    cloud,
    logout,
    session,
    theme,
    setTheme,
    settingsDirty,
    settings,
    notesDraftDirty,
    notesDraftBusy,
    discardNotesDraft,
    terminalSessionActive,
    trafficStayOnPage,
    headerActions,
  } = useAppState()
  const { t } = useTranslation()

  const [isOnline, setIsOnline] = useState(() => typeof navigator !== 'undefined' ? navigator.onLine : true)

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

  const [showThemeModal, setShowThemeModal] = useState(false)
  const [showAuthDialog, setShowAuthDialog] = useState(false)
  const [showLogoutConfirm, setShowLogoutConfirm] = useState(false)
  const [loggingOut, setLoggingOut] = useState(false)
  const [discardingNavigation, setDiscardingNavigation] = useState(false)
  const [logoutError, setLogoutError] = useState<string | null>(null)
  const isSettingsRoute = location.pathname === '/settings'

  const terminalRouteActive = terminalSessionActive && location.pathname === '/terminal'
  const notesRouteBlocked = (notesDraftDirty || notesDraftBusy) && location.pathname === '/notes'
  const trafficStayBlocked = trafficStayOnPage && location.pathname === '/developer/traffic'
  const trafficStayBlockedRef = useRef(trafficStayBlocked)
  useEffect(() => {
    trafficStayBlockedRef.current = trafficStayBlocked
  }, [trafficStayBlocked])

  const blocker = useBlocker(({ nextLocation }) =>
    nextLocation.pathname !== location.pathname && (
      trafficStayBlocked || (settingsDirty && isSettingsRoute) || terminalRouteActive || notesRouteBlocked
    )
  )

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
      location.pathname === '/notes' &&
      !notesDraftDirty &&
      !notesDraftBusy
    ) {
      blocker.proceed()
    }
  }, [blocker, location.pathname, notesDraftBusy, notesDraftDirty, trafficStayBlocked])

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

  async function handleConfirmLogout() {
    setLoggingOut(true)
    setLogoutError(null)
    try {
      await logout()
      setShowLogoutConfirm(false)
      navigate('/devices')
    } catch (err) {
      setLogoutError(readErrorMessage(err))
    } finally {
      setLoggingOut(false)
    }
  }

  const getHeaderInfo = () => {
    switch (location.pathname) {
      case '/devices':
        return {
          title: t('nav.devices'),
          description: t('navDesc.devices'),
          icon: Computer,
        }
      case '/transfers':
        return {
          title: t('nav.transfers'),
          description: t('navDesc.transfers'),
          icon: ArrowUpDown,
        }
      case '/files':
        return {
          title: t('nav.files'),
          description: t('navDesc.files'),
          icon: FolderOpen,
        }
      case '/settings':
        return {
          title: t('nav.settings'),
          description: t('navDesc.settings'),
          icon: Settings2,
        }
      case '/developer':
      case '/developer/traffic':
        return {
          title: t('developer.title'),
          description: t('developer.description'),
          icon: Code2,
        }
      case '/castboard':
        return {
          title: t('nav.castboard'),
          description: t('navDesc.castboard'),
          icon: Cast,
        }
      case '/terminal':
        return {
          title: t('nav.terminal'),
          description: t('navDesc.terminal'),
          icon: Terminal,
        }
      case '/camera':
        return {
          title: t('camera.title', { defaultValue: 'Remote camera' }),
          description: t('navDesc.camera'),
          icon: Camera,
        }
      case '/notes':
        return {
          title: t('nav.notes'),
          description: t('navDesc.notes'),
          icon: SquarePen,
        }
      default:
        return {
          title: 'CoLink Desktop',
          description: t('navDesc.default'),
          icon: Computer,
        }
    }
  }

  const headerInfo = getHeaderInfo()
  const HeaderIcon = headerInfo.icon

  return (
    <>
      <div className="grid h-screen w-screen grid-cols-[220px_minmax(0,1fr)] overflow-hidden">
        {/* Sidebar */}
      <aside className="flex h-full flex-col border-r bg-[hsl(var(--sidebar))] select-none">
        {/* Logo/Brand Area */}
        <div className="flex flex-col px-4 pt-7 pb-5 select-none">
          <div className="px-1 font-google-sans text-[18px] font-bold tracking-tight text-[hsl(var(--text))]">
            CoLink Desktop
          </div>
        </div>

        {/* Navigation Items */}
        <nav className="flex flex-1 flex-col gap-1 px-3">
          <SidebarLink icon={Computer} label={t('nav.devices')} to="/devices" />
          <SidebarLink icon={ArrowUpDown} label={t('nav.transfers')} to="/transfers" />
          <SidebarLink icon={FolderOpen} label={t('nav.files')} to="/files" />
          <SidebarLink icon={SquarePen} label={t('nav.notes')} to="/notes" />
          <SidebarLink icon={Cast} label={t('nav.castboard')} to="/castboard" />
          <SidebarLink icon={Terminal} label={t('nav.terminal')} to="/terminal" />
          <SidebarLink icon={Camera} label={t('nav.camera')} to="/camera" />
          <SidebarLink icon={Settings2} label={t('nav.settings')} to="/settings" />
          {settings.developerEnabled && (
            <SidebarLink icon={Code2} label={t('nav.developer')} to="/developer" />
          )}
        </nav>

        {/* Bottom area */}
        <div className="mt-auto border-t p-3 space-y-2">
          {/* Connection Status Widget */}
          <div className="rounded-lg bg-[hsl(var(--panel-2))] border px-3 py-2 select-none space-y-1.5">
            {/* 上一栏：局域网 */}
            <div
              className="flex items-center justify-between gap-2"
              title={lanHealthy ? t('devices.online') : t('devices.offline')}
            >
              <span className="min-w-0 truncate text-[12px] font-medium text-[hsl(var(--muted))]">
                {t('devices.lan')}
              </span>
              <span
                className={cn(
                  "inline-flex h-2 w-2 shrink-0 rounded-full transition-colors duration-300",
                  lanHealthy ? "bg-[hsl(var(--success))]" : "bg-[hsl(var(--danger))]"
                )}
              />
            </div>

            {/* 下一栏：云端 */}
            <div
              className="flex items-center justify-between gap-2"
              title={
                !session
                  ? t('cloud.notLoggedIn')
                  : `${session.username || session.userId} (${getCloudLabel(cloud.state, cloud.attempt, t)})`
              }
            >
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="shrink-0 text-[12px] font-medium text-[hsl(var(--muted))]">
                  {t('devices.cloud')}
                </span>
                {session && (
                  <span
                    className="min-w-0 truncate text-[11px] text-[hsl(var(--muted))]"
                    title={session.username || session.userId}
                  >
                    ({session.username || session.userId})
                  </span>
                )}
              </div>
              <span
                className={cn(
                  "inline-flex h-2 w-2 shrink-0 rounded-full transition-colors duration-300",
                  getCloudDotClass(session, cloud)
                )}
              />
            </div>
          </div>

          {/* Action Buttons Stack */}
          <div className="flex flex-col gap-1">
            <button
              onClick={() => setShowThemeModal(true)}
              className="group flex h-[38px] w-full items-center gap-2.5 rounded-lg px-3 text-[13px] font-medium text-[hsl(var(--muted))] transition-all duration-200 hover:bg-[hsl(var(--panel-2))] hover:text-[hsl(var(--text))]"
              type="button"
            >
              <div className="flex h-5 w-5 shrink-0 items-center justify-center">
                {theme === 'dark' && <Moon className="h-4 w-4 text-[hsl(var(--muted))] group-hover:text-[hsl(var(--text))] transition-colors duration-200" />}
                {theme === 'light' && <Sun className="h-4 w-4 text-[hsl(var(--muted))] group-hover:text-[hsl(var(--text))] transition-colors duration-200" />}
                {theme === 'auto' && <Laptop className="h-4 w-4 text-[hsl(var(--muted))] group-hover:text-[hsl(var(--text))] transition-colors duration-200" />}
              </div>
              <span className="flex h-5 items-center translate-x-0 transition-transform duration-200 group-hover:translate-x-[2px] leading-none">
                {t('nav.theme')}
              </span>
            </button>

            <button
              onClick={() => {
                if (session) {
                  setLogoutError(null)
                  setShowLogoutConfirm(true)
                } else {
                  setShowAuthDialog(true)
                }
              }}
              className={cn(
                "group flex h-[38px] w-full items-center gap-2.5 rounded-lg px-3 text-[13px] font-medium text-[hsl(var(--muted))] transition-all duration-200 hover:bg-[hsl(var(--panel-2))]",
                session ? "hover:text-[hsl(var(--danger))]" : "hover:text-[hsl(var(--text))]"
              )}
              type="button"
            >
              <div className="flex h-5 w-5 shrink-0 items-center justify-center">
                {session ? (
                  <LogOut className="h-4 w-4 text-[hsl(var(--muted))] group-hover:text-[hsl(var(--danger))]" />
                ) : (
                  <LogIn className="h-4 w-4 text-[hsl(var(--muted))] group-hover:text-[hsl(var(--text))]" />
                )}
              </div>
              <span className="flex h-5 items-center translate-x-0 transition-transform duration-200 group-hover:translate-x-[2px] leading-none">
                {session ? t('nav.logout') : t('auth.login')}
              </span>
            </button>
          </div>
        </div>
      </aside>

      {/* Main content */}
      <div className="flex h-full flex-col overflow-hidden bg-[hsl(var(--background))]">
        <header className="flex h-16 shrink-0 items-center justify-between border-b px-8">
          <div className="flex items-center gap-3 select-none">
            <HeaderIcon className="h-5 w-5 shrink-0 text-[hsl(var(--accent))]" />
            <div className="flex flex-col justify-center min-w-0">
              <h1 className="text-[15px] font-semibold tracking-tight text-[hsl(var(--text))] leading-tight select-none">
                {headerInfo.title}
              </h1>
              <p className="mt-0.5 text-[12px] text-[hsl(var(--muted))] leading-tight truncate select-none">
                {headerInfo.description}
              </p>
            </div>
          </div>

          <div className="flex items-center gap-2">
            {headerActions}
            {isSettingsRoute && (
              <Button
                disabled={!settingsDirty}
                form="settings-form"
                type="submit"
                size="sm"
                className="gap-1.5"
              >
                <Save className="h-3.5 w-3.5" />
                {t('common.save')}
              </Button>
            )}
          </div>
        </header>

        <main key={location.pathname} className={cn(
          "flex-1 min-h-0 animate-page-enter",
          (location.pathname === '/messages' || location.pathname === '/transfers' || location.pathname === '/files' || location.pathname === '/terminal' || location.pathname === '/camera' || location.pathname === '/notes')
            ? "overflow-hidden"
            : "overflow-y-auto px-8 py-6"
        )}>
          {children}
        </main>
      </div>
    </div>

      <DeveloperActivePopup />

      {/* Theme Modal */}
      <Dialog className="w-[340px] px-5 pb-4 pt-5" dismissible={false} open={showThemeModal}>
        <h3 className="text-[15px] font-semibold text-[hsl(var(--text))] select-none">{t('nav.theme')}</h3>
        <p className="mt-1.5 text-[12.5px] text-[hsl(var(--text-secondary))]">
          {t('theme.subtitle')}
        </p>
        <div className="mt-4">
          <Segmented
            ariaLabel={t('nav.theme')}
            className="w-full"
            onChange={(next) => setTheme(next)}
            options={[
              { value: 'light', label: t('theme.light'), icon: Sun },
              { value: 'dark', label: t('theme.dark'), icon: Moon },
              { value: 'auto', label: t('theme.auto'), icon: Laptop },
            ]}
            size="sm"
            value={theme}
          />
        </div>

        <div className="mt-5 flex items-center justify-end gap-2">
          <Button
            onClick={() => setShowThemeModal(false)}
            size="sm"
            variant="secondary"
          >
            {t('theme.done')}
          </Button>
        </div>
      </Dialog>

      <Dialog className="w-[384px] px-5 pb-4 pt-5" dismissible={false} open={showLogoutConfirm}>
        <h3 className="text-[15px] font-semibold text-[hsl(var(--text))] select-none">{t('nav.logout')}</h3>
        <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
          {t('auth.logoutConfirmDesc')}
        </p>

        {logoutError && (
          <div className="mt-4 rounded-lg border border-[hsl(var(--danger)/0.15)] bg-[hsl(var(--danger)/0.08)] px-3.5 py-2.5 text-[12px] text-[hsl(var(--danger))]">
            {logoutError}
          </div>
        )}

        <div className="mt-5 flex items-center justify-end gap-2">
          <Button
            disabled={loggingOut}
            onClick={() => setShowLogoutConfirm(false)}
            variant="secondary"
          >
            {t('common.cancel')}
          </Button>
          <Button
            disabled={loggingOut}
            onClick={handleConfirmLogout}
            variant="danger"
          >
            {loggingOut ? t('nav.logout') : t('common.confirm')}
          </Button>
        </div>
      </Dialog>

      <Dialog
        className="w-[384px] px-5 pb-4 pt-5"
        dismissible={false}
        open={blocker.state === 'blocked' && !trafficStayBlocked}
      >
        <h3 className="text-[15px] font-semibold text-[hsl(var(--text))] select-none">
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
        offset={16}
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


function getCloudDotClass(session: unknown, cloud: { connected: boolean; state: string }): string {
  if (!session) {
    return 'bg-[hsl(var(--muted))]'
  }
  if (cloud.connected) {
    return 'bg-[hsl(var(--success))]'
  }
  if (cloud.state === 'connecting' || cloud.state === 'reconnecting') {
    return 'bg-[hsl(var(--warning))]'
  }
  return 'bg-[hsl(var(--danger))]'
}

function getCloudLabel(state: string, attempt: number, t: TFunction) {
  if (state === 'connected') {
    return t('cloud.connected')
  }

  if (state === 'connecting') {
    return t('cloud.connecting')
  }

  if (state === 'reconnecting') {
    return t('cloud.reconnecting', { attempt })
  }

  return t('cloud.disconnected')
}

interface SidebarLinkProps {
  icon: LucideIcon
  label: string
  to: string
}

function SidebarLink({ icon: Icon, label, to }: SidebarLinkProps) {
  return (
    <NavLink
      className={({ isActive }) =>
        cn(
          'group relative flex h-[38px] items-center gap-2.5 rounded-lg px-3 text-[13px] font-medium transition-all duration-200',
          isActive
            ? 'bg-[hsl(var(--panel-2))] text-[hsl(var(--text))]'
            : 'text-[hsl(var(--muted))] hover:bg-[hsl(var(--panel-2))/0.4] hover:text-[hsl(var(--text))]',
        )
      }
      to={to}
    >
      {({ isActive }) => (
        <>
          {/* Active side indicator - pushed further to the left (from left-1.5 to left-1) */}
          {isActive && (
            <div className="absolute left-1 h-3.5 w-1 rounded-full bg-[hsl(var(--accent))]" />
          )}
          {/* Fixed-width icon wrapper for grid-perfect alignment */}
          <div className="flex h-5 w-5 shrink-0 items-center justify-center">
            <Icon className={cn(
              "h-4 w-4 transition-colors duration-200",
              isActive ? "text-[hsl(var(--accent))]" : "text-[hsl(var(--muted))] group-hover:text-[hsl(var(--text))]"
            )} />
          </div>
          {/* h-5 and items-center guarantees mathematical baseline vertical alignment with the icon wrapper */}
          <span className="flex h-5 items-center translate-x-0 transition-transform duration-200 group-hover:translate-x-[2px] leading-none">
            {label}
          </span>
        </>
      )}
    </NavLink>
  )
}
