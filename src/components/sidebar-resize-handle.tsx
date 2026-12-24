import type { KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent, RefObject } from 'react'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import {
  clampSidebarWidth,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SIDEBAR_WIDTH_VAR,
} from '../hooks/use-sidebar-width'

const KEY_STEP = 16

/**
 * Drag handle on the sidebar's right edge. While dragging it writes the width straight to the
 * grid's CSS variable (no React re-render per move) and commits once on release.
 * Double-click restores the default width; arrow keys / Home / End resize when focused.
 */
export function SidebarResizeHandle({
  gridRef,
  onChange,
  width,
}: {
  gridRef: RefObject<HTMLElement | null>
  onChange: (width: number) => void
  width: number
}) {
  const { t } = useTranslation()
  const dragRef = useRef<{ startX: number; startWidth: number; current: number } | null>(null)
  const [dragging, setDragging] = useState(false)

  useEffect(() => {
    if (!dragging) return
    const bodyStyle = document.body.style
    const previousCursor = bodyStyle.cursor
    const previousUserSelect = bodyStyle.userSelect
    bodyStyle.cursor = 'col-resize'
    bodyStyle.userSelect = 'none'
    return () => {
      bodyStyle.cursor = previousCursor
      bodyStyle.userSelect = previousUserSelect
    }
  }, [dragging])

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    event.preventDefault()
    event.currentTarget.setPointerCapture(event.pointerId)
    dragRef.current = { startX: event.clientX, startWidth: width, current: width }
    setDragging(true)
  }

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag) return
    drag.current = clampSidebarWidth(drag.startWidth + event.clientX - drag.startX)
    gridRef.current?.style.setProperty(SIDEBAR_WIDTH_VAR, `${drag.current}px`)
  }

  const finishDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag) return
    dragRef.current = null
    setDragging(false)
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    onChange(drag.current)
  }

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const next =
      event.key === 'ArrowLeft'
        ? width - KEY_STEP
        : event.key === 'ArrowRight'
          ? width + KEY_STEP
          : event.key === 'Home'
            ? SIDEBAR_MIN_WIDTH
            : event.key === 'End'
              ? SIDEBAR_MAX_WIDTH
              : null
    if (next === null) return
    event.preventDefault()
    onChange(next)
  }

  return (
    <div
      aria-label={t('sidebar.resize')}
      aria-orientation="vertical"
      aria-valuemax={SIDEBAR_MAX_WIDTH}
      aria-valuemin={SIDEBAR_MIN_WIDTH}
      aria-valuenow={width}
      className="group/resize absolute -right-[3px] bottom-0 top-[46px] z-[3] w-[6px] cursor-col-resize focus-visible:outline-none"
      data-dragging={dragging ? 'true' : undefined}
      onDoubleClick={() => onChange(SIDEBAR_DEFAULT_WIDTH)}
      onKeyDown={handleKeyDown}
      onLostPointerCapture={finishDrag}
      onPointerCancel={finishDrag}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={finishDrag}
      role="separator"
      tabIndex={0}
    >
      {/* Sits over the main surface's 1px left border; starts below its rounded corner. */}
      <span
        aria-hidden="true"
        className="pointer-events-none absolute bottom-0 left-[2px] top-[8px] border-l-2 border-[hsl(var(--border-strong))] opacity-0 transition-opacity duration-150 group-hover/resize:opacity-100 group-hover/resize:delay-150 group-focus-visible/resize:opacity-100 group-data-[dragging=true]/resize:opacity-100 group-data-[dragging=true]/resize:delay-0"
      />
    </div>
  )
}
