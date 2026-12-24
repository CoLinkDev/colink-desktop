import { useEffect, type RefObject } from 'react'

const TOAST_OFFSET_VAR = '--toast-offset-bottom'
const DEFAULT_TOAST_OFFSET_PX = 16

interface UseToastOffsetOptions {
  active?: boolean
  extraGap?: number
}

/**
 * Raises bottom-right toasts above a bottom-anchored element (such as a composer or save bar)
 * via `--toast-offset-bottom`, restoring the default offset on deactivation or unmount.
 */
export function useToastOffset(
  ref: RefObject<HTMLElement | null>,
  { active = true, extraGap = 2 }: UseToastOffsetOptions = {},
) {
  useEffect(() => {
    const root = document.documentElement
    const element = ref.current
    if (!active || !element) {
      root.style.removeProperty(TOAST_OFFSET_VAR)
      return
    }

    const update = () => {
      const height = Math.round(element.getBoundingClientRect().height)
      root.style.setProperty(TOAST_OFFSET_VAR, `${Math.max(DEFAULT_TOAST_OFFSET_PX, height + extraGap)}px`)
    }

    update()
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(update) : null
    observer?.observe(element)
    window.addEventListener('resize', update)

    return () => {
      observer?.disconnect()
      window.removeEventListener('resize', update)
      root.style.removeProperty(TOAST_OFFSET_VAR)
    }
  }, [active, extraGap, ref])
}
