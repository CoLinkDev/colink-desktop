import { getCurrentWindow } from '@tauri-apps/api/window'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { cn, isWindows } from '../lib/utils'

// Segoe Fluent Icons (Windows 11) / Segoe MDL2 Assets (Windows 10) caption glyphs.
const GLYPH_FONT = "'Segoe Fluent Icons', 'Segoe MDL2 Assets'"
const GLYPHS = {
  minimize: '\uE921',
  maximize: '\uE922',
  restore: '\uE923',
  close: '\uE8BB',
}

/**
 * Window caption buttons for the undecorated main window on Windows
 * (`decorations: false` in `src-tauri/tauri.windows.conf.json`). Other platforms keep the
 * native title bar, so this renders nothing there.
 */
export function WindowControls() {
  const { t } = useTranslation()
  const [maximized, setMaximized] = useState(false)

  useEffect(() => {
    if (!isWindows) return
    const appWindow = getCurrentWindow()
    let disposed = false
    let unlisten: (() => void) | undefined
    const sync = () => {
      void appWindow.isMaximized().then((value) => {
        if (!disposed) setMaximized(value)
      })
    }
    sync()
    void appWindow.onResized(sync).then((dispose) => {
      if (disposed) dispose()
      else unlisten = dispose
    })
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [])

  if (!isWindows) return null

  const appWindow = getCurrentWindow()
  return (
    <div className="flex shrink-0 self-stretch">
      <CaptionButton
        glyph={GLYPHS.minimize}
        label={t('windowControls.minimize')}
        onClick={() => void appWindow.minimize()}
      />
      <CaptionButton
        glyph={maximized ? GLYPHS.restore : GLYPHS.maximize}
        label={maximized ? t('windowControls.restore') : t('windowControls.maximize')}
        onClick={() => void appWindow.toggleMaximize()}
      />
      <CaptionButton
        close
        glyph={GLYPHS.close}
        label={t('windowControls.close')}
        onClick={() => void appWindow.close()}
      />
    </div>
  )
}

function CaptionButton({
  close = false,
  glyph,
  label,
  onClick,
}: {
  close?: boolean
  glyph: string
  label: string
  onClick: () => void
}) {
  return (
    <button
      aria-label={label}
      className={cn(
        'grid w-[46px] place-items-center text-[hsl(var(--text-secondary))] transition-colors duration-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[hsl(var(--success))]',
        close
          ? 'hover:bg-[#c42b1c] hover:text-white active:bg-[#c42b1c]/85 active:text-white'
          : 'hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:bg-[hsl(var(--selected))]',
      )}
      onClick={onClick}
      style={{ fontFamily: GLYPH_FONT, fontSize: 10 }}
      title={label}
      type="button"
    >
      <span aria-hidden="true">{glyph}</span>
    </button>
  )
}
