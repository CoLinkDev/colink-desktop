import { useCallback, useState } from 'react'

const STORAGE_KEY = 'colink-sidebar-width'
export const SIDEBAR_DEFAULT_WIDTH = 240
export const SIDEBAR_MIN_WIDTH = 200
export const SIDEBAR_MAX_WIDTH = 360

/** CSS custom property on the layout grid that holds the sidebar column width. */
export const SIDEBAR_WIDTH_VAR = '--sidebar-width'

export function clampSidebarWidth(width: number) {
  return Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Math.round(width)))
}

function readStoredWidth() {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    const value = raw === null ? Number.NaN : Number(raw)
    return Number.isFinite(value) ? clampSidebarWidth(value) : SIDEBAR_DEFAULT_WIDTH
  } catch {
    return SIDEBAR_DEFAULT_WIDTH
  }
}

/** Persisted sidebar width (px), clamped to the allowed range. */
export function useSidebarWidth() {
  const [width, setWidth] = useState(readStoredWidth)
  const updateWidth = useCallback((next: number) => {
    const value = clampSidebarWidth(next)
    setWidth(value)
    try {
      localStorage.setItem(STORAGE_KEY, String(value))
    } catch {
      // Ignore storage write errors.
    }
  }, [])
  return [width, updateWidth] as const
}
