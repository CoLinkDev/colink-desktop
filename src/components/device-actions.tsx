import { CloudOff, Info, MoreHorizontal, Trash2 } from 'lucide-react'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { readErrorMessage, useAppState } from '../hooks/use-app-state'
import { forgetLanTrust } from '../lib/api'
import { canForgetDeviceTrust, canUnbindCloudDevice } from '../lib/device-display'
import type { DeviceInfo } from '../lib/types'
import { cn } from '../lib/utils'
import { DeviceDetailsDialog } from './device-details-dialog'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'

const MENU_EXIT_MS = 130

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

interface DeviceOverflowMenuProps {
  device: DeviceInfo
}

export function DeviceOverflowMenu({ device }: DeviceOverflowMenuProps) {
  const { t } = useTranslation()
  const { device: localDevice, deleteDevice, refreshDevices } = useAppState()
  const isLocalDevice = device.deviceId === localDevice?.deviceId
  const canForgetTrust = canForgetDeviceTrust(device)
  const canDeleteCloud = canUnbindCloudDevice(device, isLocalDevice)

  const anchorRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)
  const [menuOpen, setMenuOpen] = useState(false)
  const [menuRendered, setMenuRendered] = useState(false)
  const [menuExiting, setMenuExiting] = useState(false)
  const [menuPos, setMenuPos] = useState({ top: 0, right: 0 })

  // The last shown device stays mounted after closing so the dialog can animate out.
  const [detailsDevice, setDetailsDevice] = useState<DeviceInfo | null>(null)
  const [detailsOpen, setDetailsOpen] = useState(false)
  const [forgetTarget, setForgetTarget] = useState<DeviceInfo | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<DeviceInfo | null>(null)
  const [acting, setActing] = useState(false)

  function openMenu() {
    setMenuRendered(true)
    setMenuExiting(false)
    setMenuOpen(true)
  }

  function closeMenu() {
    setMenuOpen(false)
    if (!menuRendered) return
    if (prefersReducedMotion()) {
      setMenuRendered(false)
      setMenuExiting(false)
    } else {
      setMenuExiting(true)
    }
  }

  useEffect(() => {
    if (!menuExiting) return
    const timer = window.setTimeout(() => {
      setMenuRendered(false)
      setMenuExiting(false)
    }, MENU_EXIT_MS)
    return () => window.clearTimeout(timer)
  }, [menuExiting])

  useLayoutEffect(() => {
    if (!menuOpen) return
    const updatePosition = () => {
      const rect = anchorRef.current?.getBoundingClientRect()
      if (!rect) return
      setMenuPos({
        top: rect.bottom + 4,
        right: Math.max(8, window.innerWidth - rect.right),
      })
    }
    updatePosition()
    window.addEventListener('resize', updatePosition)
    window.addEventListener('scroll', updatePosition, true)
    return () => {
      window.removeEventListener('resize', updatePosition)
      window.removeEventListener('scroll', updatePosition, true)
    }
  }, [menuOpen])

  useEffect(() => {
    if (!menuOpen) return
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node
      if (!anchorRef.current?.contains(target) && !menuRef.current?.contains(target)) {
        closeMenu()
      }
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        closeMenu()
        anchorRef.current?.focus()
      }
    }
    document.addEventListener('pointerdown', onPointerDown)
    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('pointerdown', onPointerDown)
      document.removeEventListener('keydown', onKeyDown)
    }
  })

  async function handleConfirmForgetTrust() {
    if (!forgetTarget) return
    setActing(true)
    try {
      await forgetLanTrust(forgetTarget.deviceId)
      await refreshDevices()
      setForgetTarget(null)
    } catch (requestError) {
      toast.error(readErrorMessage(requestError))
    } finally {
      setActing(false)
    }
  }

  async function handleConfirmDeleteCloud() {
    if (!deleteTarget) return
    setActing(true)
    try {
      const notFound = await deleteDevice(deleteTarget.deviceId)
      setDeleteTarget(null)
      if (notFound) {
        toast.info(t('devices.deviceNotFound'))
      }
    } catch (requestError) {
      toast.error(readErrorMessage(requestError))
    } finally {
      setActing(false)
    }
  }

  return (
    <>
      <button
        aria-expanded={menuOpen}
        aria-haspopup="menu"
        aria-label={t('devices.moreActions')}
        className={cn(
          'grid h-[30px] w-[30px] shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94]',
          menuOpen && 'bg-[hsl(var(--hover))] text-[hsl(var(--text))]',
        )}
        onClick={() => (menuOpen ? closeMenu() : openMenu())}
        ref={anchorRef}
        title={t('devices.moreActions')}
        type="button"
      >
        <MoreHorizontal className="h-4 w-4" strokeWidth={1.7} />
      </button>

      {menuRendered && createPortal(
        <div
          className={cn(
            'fixed z-[45] min-w-[184px] rounded-[9px] border border-[hsl(var(--border))] bg-[hsl(var(--elev))] p-1 [box-shadow:var(--shadow-pop)]',
            menuExiting ? 'pointer-events-none animate-menu-out' : 'animate-menu-in',
          )}
          onAnimationEnd={(event) => {
            if (event.target === event.currentTarget && menuExiting) {
              setMenuRendered(false)
              setMenuExiting(false)
            }
          }}
          ref={menuRef}
          role="menu"
          style={{ top: menuPos.top, right: menuPos.right }}
        >
          <button
            className="flex h-8 w-full items-center gap-2.5 rounded-[5px] px-2.5 text-left text-[13px] text-[hsl(var(--text))] transition-colors duration-100 hover:bg-[hsl(var(--elev-hover))]"
            onClick={() => {
              closeMenu()
              setDetailsDevice(device)
              setDetailsOpen(true)
            }}
            role="menuitem"
            type="button"
          >
            <Info className="h-4 w-4 shrink-0 text-[hsl(var(--muted))]" strokeWidth={1.6} />
            <span>{t('devices.details')}</span>
          </button>

          {(canForgetTrust || canDeleteCloud) && (
            <hr className="mx-0.5 my-1 border-t border-[hsl(var(--border))]" />
          )}

          {canForgetTrust && (
            <button
              className="flex h-8 w-full items-center gap-2.5 rounded-[5px] px-2.5 text-left text-[13px] text-[hsl(var(--danger))] transition-colors duration-100 hover:bg-[hsl(var(--elev-hover))]"
              onClick={() => {
                closeMenu()
                setForgetTarget(device)
              }}
              role="menuitem"
              type="button"
            >
              <Trash2 className="h-4 w-4 shrink-0 text-[hsl(var(--danger))]" strokeWidth={1.6} />
              <span>{t('devices.forgetConfirmBtn')}</span>
            </button>
          )}

          {canDeleteCloud && (
            <button
              className="flex h-8 w-full items-center gap-2.5 rounded-[5px] px-2.5 text-left text-[13px] text-[hsl(var(--danger))] transition-colors duration-100 hover:bg-[hsl(var(--elev-hover))]"
              onClick={() => {
                closeMenu()
                setDeleteTarget(device)
              }}
              role="menuitem"
              type="button"
            >
              <CloudOff className="h-4 w-4 shrink-0 text-[hsl(var(--danger))]" strokeWidth={1.6} />
              <span>{t('devices.unbind')}</span>
            </button>
          )}
        </div>,
        document.body,
      )}

      {detailsDevice && (
        <DeviceDetailsDialog
          device={detailsDevice}
          isLocalDevice={detailsDevice.deviceId === localDevice?.deviceId}
          onClose={() => setDetailsOpen(false)}
          open={detailsOpen}
        />
      )}

      <Dialog className="w-[384px] px-5 pb-4 pt-5" dismissible={false} open={Boolean(forgetTarget)}>
        {forgetTarget && (
          <>
            <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">
              {t('devices.forgetConfirmTitle')}
            </h3>
            <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
              {t('devices.forgetConfirmDesc', { name: forgetTarget.name })}
            </p>
            <div className="mt-5 flex items-center justify-end gap-2">
              <Button disabled={acting} onClick={() => setForgetTarget(null)} variant="secondary">
                {t('common.cancel')}
              </Button>
              <Button disabled={acting} onClick={() => void handleConfirmForgetTrust()} variant="danger">
                {acting ? t('common.loading') : t('devices.forgetConfirmBtn')}
              </Button>
            </div>
          </>
        )}
      </Dialog>

      <Dialog className="w-[384px] px-5 pb-4 pt-5" dismissible={false} open={Boolean(deleteTarget)}>
        {deleteTarget && (
          <>
            <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">
              {t('devices.unbindConfirmTitle')}
            </h3>
            <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
              {t('devices.unbindConfirmDesc', { name: deleteTarget.name })}
            </p>
            <div className="mt-5 flex items-center justify-end gap-2">
              <Button disabled={acting} onClick={() => setDeleteTarget(null)} variant="secondary">
                {t('common.cancel')}
              </Button>
              <Button disabled={acting} onClick={() => void handleConfirmDeleteCloud()} variant="danger">
                {acting ? t('common.loading') : t('devices.unbind')}
              </Button>
            </div>
          </>
        )}
      </Dialog>
    </>
  )
}
