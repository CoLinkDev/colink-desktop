import type { LucideIcon } from 'lucide-react'
import { isValidElement, useCallback, useEffect, useLayoutEffect, useRef, type ReactNode } from 'react'

import { cn } from '../../lib/utils'

export interface SegmentedOption<T extends string = string> {
  value: T
  label: string
  icon?: LucideIcon | ReactNode
}

export interface SegmentedProps<T extends string = string> {
  value: T
  onChange: (value: T) => void
  options: SegmentedOption<T>[]
  size?: 'sm' | 'default'
  disabled?: boolean
  className?: string
  ariaLabel?: string
}

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

function renderIcon(icon: LucideIcon | ReactNode) {
  if (!icon) return null
  if (isValidElement(icon) || typeof icon === 'string' || typeof icon === 'number') {
    return icon
  }
  const Icon = icon as LucideIcon
  return <Icon className="h-3.5 w-3.5 shrink-0" strokeWidth={1.7} />
}

export function Segmented<T extends string = string>({
  value,
  onChange,
  options,
  size = 'default',
  disabled = false,
  className,
  ariaLabel,
}: SegmentedProps<T>) {
  const containerRef = useRef<HTMLDivElement>(null)
  const thumbRef = useRef<HTMLSpanElement>(null)
  const buttonRefs = useRef(new Map<string, HTMLButtonElement>())
  const placedRef = useRef(false)

  const placeThumb = useCallback(
    (animate: boolean) => {
      const thumb = thumbRef.current
      const activeButton = buttonRefs.current.get(value)
      if (!thumb || !activeButton) {
        if (thumb) thumb.style.opacity = '0'
        return
      }
      const shouldAnimate = animate && placedRef.current && !prefersReducedMotion()
      if (!shouldAnimate) {
        thumb.style.transition = 'none'
      }
      thumb.style.opacity = '1'
      thumb.style.transform = `translateX(${activeButton.offsetLeft}px)`
      thumb.style.width = `${activeButton.offsetWidth}px`
      if (!shouldAnimate) {
        void thumb.offsetWidth
        thumb.style.transition = ''
      }
      placedRef.current = true
    },
    [value],
  )

  useLayoutEffect(() => {
    placeThumb(true)
  }, [options, placeThumb, size])

  useEffect(() => {
    const container = containerRef.current
    if (!container) return

    const remeasure = () => placeThumb(false)
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(remeasure) : null
    observer?.observe(container)
    for (const button of buttonRefs.current.values()) {
      observer?.observe(button)
    }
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
  }, [options, placeThumb])

  return (
    <div
      aria-label={ariaLabel}
      className={cn(
        'relative inline-flex shrink-0 items-center rounded-[7px] bg-[hsl(var(--selected))] p-[2px]',
        disabled && 'opacity-45',
        className,
      )}
      ref={containerRef}
      role="radiogroup"
    >
      <span
        aria-hidden="true"
        className="pointer-events-none absolute left-0 top-[2px] h-[calc(100%-4px)] rounded-[5px] bg-[hsl(var(--seg-on))] opacity-0 shadow-[0_1px_2px_rgba(0,0,0,0.1)] transition-[transform,width] duration-300 ease-[var(--ease-out)]"
        ref={thumbRef}
      />
      {options.map((option) => {
        const selected = option.value === value
        return (
          <button
            aria-checked={selected}
            className={cn(
              'relative z-[1] inline-flex flex-1 items-center justify-center gap-1.5 whitespace-nowrap rounded-[5px] transition-colors duration-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[hsl(var(--success))]',
              size === 'sm' ? 'h-6 px-[11px] text-[12.5px]' : 'h-7 px-3 text-[13px]',
              selected
                ? 'font-medium text-[hsl(var(--text))]'
                : 'text-[hsl(var(--text-secondary))] hover:text-[hsl(var(--text))]',
              disabled && 'pointer-events-none',
            )}
            disabled={disabled}
            key={option.value}
            onClick={() => {
              if (!disabled && option.value !== value) {
                onChange(option.value)
              }
            }}
            ref={(node) => {
              if (node) {
                buttonRefs.current.set(option.value, node)
              } else {
                buttonRefs.current.delete(option.value)
              }
            }}
            role="radio"
            type="button"
          >
            {renderIcon(option.icon)}
            <span>{option.label}</span>
          </button>
        )
      })}
    </div>
  )
}
