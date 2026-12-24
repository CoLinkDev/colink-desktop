import { memo, useEffect, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'

import { ownsCurrentGesture, useLayer } from '../../lib/layer-stack'
import { cn } from '../../lib/utils'

const EXIT_FALLBACK_MS = 190

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

interface FrozenSlotProps {
  frozen: boolean
  children: ReactNode
}

const FrozenSlot = memo(
  function FrozenSlot({ children }: FrozenSlotProps) {
    return <>{children}</>
  },
  (_prev, next) => next.frozen,
)

export interface DialogProps {
  open: boolean
  onClose?: () => void
  /**
   * When false, neither Escape nor clicking the backdrop calls `onClose`. Default: true.
   * Use false for dialogs that ask the user to confirm or decide, and while an action is in flight.
   * Only the topmost open dialog reacts, so stacked dialogs close one at a time.
   */
  dismissible?: boolean
  /** Override backdrop-click dismissal independently. Defaults to `dismissible`. */
  closeOnBackdrop?: boolean
  /** Override Escape-key dismissal independently. Defaults to `dismissible`. */
  closeOnEscape?: boolean
  backdropClassName?: string
  className?: string
  ariaModal?: boolean
  children: ReactNode
}

export function Dialog({
  open,
  onClose,
  dismissible = true,
  closeOnBackdrop = dismissible,
  closeOnEscape = dismissible,
  backdropClassName,
  className,
  ariaModal = true,
  children,
}: DialogProps) {
  const [rendered, setRendered] = useState(open)
  const [exiting, setExiting] = useState(false)
  const [prevOpen, setPrevOpen] = useState(open)
  const layerRef = useLayer(open)
  const pointerDownOnBackdropRef = useRef(false)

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

  useEffect(() => {
    if (!open || !closeOnEscape || !onClose) return
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !event.defaultPrevented && ownsCurrentGesture(layerRef.current)) {
        onClose()
      }
    }
    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  }, [closeOnEscape, layerRef, onClose, open])

  if (!rendered) {
    return null
  }

  return createPortal(
    <div
      className={cn(
        'fixed inset-0 z-50 flex items-center justify-center p-6 [background:var(--backdrop)]',
        exiting ? 'pointer-events-none animate-fade-out' : 'animate-fade-in',
        backdropClassName,
      )}
      data-state={exiting ? 'closed' : 'open'}
      onAnimationEnd={(event) => {
        if (event.target === event.currentTarget && exiting) {
          setRendered(false)
          setExiting(false)
        }
      }}
      onClick={(event) => {
        // Require the press to start on the backdrop too, so dragging a text selection out of the
        // dialog does not close it.
        if (
          event.target === event.currentTarget &&
          pointerDownOnBackdropRef.current &&
          ownsCurrentGesture(layerRef.current) &&
          !exiting &&
          closeOnBackdrop &&
          onClose
        ) {
          onClose()
        }
      }}
      onPointerDown={(event) => {
        pointerDownOnBackdropRef.current = event.target === event.currentTarget
      }}
    >
      <div
        aria-modal={ariaModal}
        className={cn(
          'w-[420px] max-w-[calc(100vw-48px)] max-h-[calc(100vh-64px)] overflow-auto rounded-[12px] border border-[hsl(var(--border))] bg-[hsl(var(--panel))] px-5 pb-4 pt-5 text-[hsl(var(--text))] [box-shadow:var(--shadow-pop)]',
          exiting ? 'animate-dialog-out' : 'animate-dialog-in',
          className,
        )}
        data-state={exiting ? 'closed' : 'open'}
        role="dialog"
      >
        <FrozenSlot frozen={exiting}>{children}</FrozenSlot>
      </div>
    </div>,
    document.body,
  )
}
