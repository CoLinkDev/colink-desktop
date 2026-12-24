import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react'
import { createPortal } from 'react-dom'
import { Check, ChevronDown } from 'lucide-react'

import { cn } from '../../lib/utils'

export interface SelectOption {
  value: string
  label: string
}

interface SelectProps {
  value: string
  options: SelectOption[]
  onValueChange: (value: string) => void
  ariaLabel?: string
  className?: string
  disabled?: boolean
}

const OPTION_HEIGHT = 30
const MENU_PADDING = 4
const MENU_BORDER = 1
const MAX_VISIBLE_OPTIONS = 8
const EXIT_FALLBACK_MS = 120

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

export function Select({
  value,
  options,
  onValueChange,
  ariaLabel,
  className,
  disabled = false,
}: SelectProps) {
  const baseId = useId()
  const [open, setOpen] = useState(false)
  const [rendered, setRendered] = useState(false)
  const [exiting, setExiting] = useState(false)
  const [prevOpen, setPrevOpen] = useState(false)
  const [activeIndex, setActiveIndex] = useState(0)
  const [placement, setPlacement] = useState<'bottom' | 'top'>('bottom')
  const [menuPosition, setMenuPosition] = useState({ left: 0, top: 0, minWidth: 0, maxHeight: 0 })

  const containerRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)
  const optionRefs = useRef(new Map<number, HTMLButtonElement>())

  const selectedIndex = options.findIndex((option) => option.value === value)
  const selected = selectedIndex >= 0 ? options[selectedIndex] : undefined
  const optionId = (index: number) => `${baseId}-opt-${index}`

  if (open !== prevOpen) {
    setPrevOpen(open)
    if (open) {
      setRendered(true)
      setExiting(false)
      setActiveIndex(selectedIndex >= 0 ? selectedIndex : 0)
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
      const naturalHeight = options.length * OPTION_HEIGHT + MENU_PADDING * 2 + MENU_BORDER * 2
      const maxHeight = Math.min(naturalHeight, MAX_VISIBLE_OPTIONS * OPTION_HEIGHT + MENU_PADDING * 2 + MENU_BORDER * 2)
      const below = rect.bottom + 4
      const fitsBelow = below + maxHeight <= window.innerHeight - 8
      const nextPlacement: 'bottom' | 'top' = fitsBelow || rect.top - 4 < maxHeight ? 'bottom' : 'top'
      const top = nextPlacement === 'bottom'
        ? Math.min(below, Math.max(8, window.innerHeight - maxHeight - 8))
        : Math.max(8, rect.top - maxHeight - 4)
      const left = Math.min(
        Math.max(8, rect.left),
        Math.max(8, window.innerWidth - rect.width - 8),
      )
      setPlacement(nextPlacement)
      setMenuPosition({
        left,
        top,
        minWidth: rect.width,
        maxHeight,
      })
    }

    updatePosition()
    window.addEventListener('resize', updatePosition)
    window.addEventListener('scroll', updatePosition, true)
    return () => {
      window.removeEventListener('resize', updatePosition)
      window.removeEventListener('scroll', updatePosition, true)
    }
  }, [open, options.length])

  useEffect(() => {
    if (!open || !rendered) return
    const node = optionRefs.current.get(activeIndex)
    node?.scrollIntoView({ block: 'nearest' })
  }, [activeIndex, open, rendered])

  useEffect(() => {
    if (!open) return

    const closeOnOutsidePointer = (event: PointerEvent) => {
      const target = event.target as Node
      if (!containerRef.current?.contains(target) && !menuRef.current?.contains(target)) {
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
    document.addEventListener('keydown', closeOnEscape, true)
    return () => {
      document.removeEventListener('pointerdown', closeOnOutsidePointer)
      document.removeEventListener('keydown', closeOnEscape, true)
    }
  }, [open])

  function selectOption(index: number) {
    const option = options[index]
    if (!option) return
    onValueChange(option.value)
    setOpen(false)
    triggerRef.current?.focus()
  }

  function handleTriggerKeyDown(event: ReactKeyboardEvent<HTMLButtonElement>) {
    if (disabled || options.length === 0) return
    if (!open) {
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp' || event.key === 'Enter' || event.key === ' ') {
        event.preventDefault()
        setOpen(true)
      }
      return
    }

    switch (event.key) {
      case 'ArrowDown':
        event.preventDefault()
        setActiveIndex((current) => (current + 1) % options.length)
        break
      case 'ArrowUp':
        event.preventDefault()
        setActiveIndex((current) => (current - 1 + options.length) % options.length)
        break
      case 'Home':
        event.preventDefault()
        setActiveIndex(0)
        break
      case 'End':
        event.preventDefault()
        setActiveIndex(options.length - 1)
        break
      case 'Enter':
      case ' ':
        event.preventDefault()
        selectOption(activeIndex)
        break
      case 'Tab':
        setOpen(false)
        break
      default:
        break
    }
  }

  const animationClass = exiting
    ? placement === 'bottom' ? 'animate-select-out-down' : 'animate-select-out-up'
    : placement === 'bottom' ? 'animate-select-in-down' : 'animate-select-in-up'

  return (
    <div className={cn('relative', className)} ref={containerRef}>
      <button
        aria-activedescendant={open && options[activeIndex] ? optionId(activeIndex) : undefined}
        aria-controls={rendered ? `${baseId}-listbox` : undefined}
        aria-expanded={open}
        aria-haspopup="listbox"
        aria-label={ariaLabel}
        className="flex h-[30px] w-full items-center justify-between gap-2 rounded-[6px] border border-[hsl(var(--border-strong))] bg-[hsl(var(--panel))] px-[10px] text-left text-[13px] text-[hsl(var(--text))] outline-none transition-[border-color,box-shadow] duration-150 hover:border-[hsl(var(--muted))] focus:border-[hsl(var(--muted))] focus:shadow-[0_0_0_3px_hsl(var(--muted)/0.18)] disabled:pointer-events-none disabled:opacity-45"
        disabled={disabled}
        onClick={() => setOpen((current) => !current)}
        onKeyDown={handleTriggerKeyDown}
        ref={triggerRef}
        type="button"
      >
        <span className="truncate">{selected?.label ?? value}</span>
        <ChevronDown
          className={cn(
            'h-3.5 w-3.5 shrink-0 text-[hsl(var(--muted))] transition-transform duration-200 ease-[var(--ease-out)]',
            open && 'rotate-180',
          )}
        />
      </button>
      {rendered && createPortal(
        <div
          className={cn(
            'colink-select-scroll fixed z-[80] overflow-y-auto rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--elev))] p-1 [box-shadow:var(--shadow-pop)]',
            animationClass,
            exiting && 'pointer-events-none',
          )}
          data-placement={placement}
          data-state={exiting ? 'closed' : 'open'}
          id={`${baseId}-listbox`}
          onAnimationEnd={(event) => {
            if (event.target === event.currentTarget && exiting) {
              setRendered(false)
              setExiting(false)
            }
          }}
          ref={menuRef}
          role="listbox"
          style={{
            left: menuPosition.left,
            top: menuPosition.top,
            minWidth: menuPosition.minWidth,
            maxWidth: 'calc(100vw - 16px)',
            maxHeight: menuPosition.maxHeight || 250,
          }}
        >
          {options.map((option, index) => {
            const isSelected = option.value === value
            const isActive = index === activeIndex
            return (
              <button
                aria-selected={isSelected}
                className={cn(
                  'flex h-[30px] w-full items-center gap-1.5 rounded-[6px] px-2 text-left text-[13px] transition-colors duration-100',
                  isActive && 'bg-[hsl(var(--elev-hover))]',
                  isSelected
                    ? 'font-medium text-[hsl(var(--text))]'
                    : isActive
                      ? 'text-[hsl(var(--text))]'
                      : 'text-[hsl(var(--text-secondary))]',
                )}
                id={optionId(index)}
                key={option.value}
                onClick={() => selectOption(index)}
                onMouseDown={(event) => event.preventDefault()}
                onMouseEnter={() => setActiveIndex(index)}
                ref={(node) => {
                  if (node) {
                    optionRefs.current.set(index, node)
                  } else {
                    optionRefs.current.delete(index)
                  }
                }}
                role="option"
                tabIndex={-1}
                type="button"
              >
                <span className="flex h-4 w-4 shrink-0 items-center justify-center">
                  {isSelected && <Check className="h-3.5 w-3.5" strokeWidth={2} />}
                </span>
                <span className="truncate">{option.label}</span>
              </button>
            )
          })}
        </div>,
        document.body,
      )}
    </div>
  )
}
