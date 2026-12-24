import type { InputHTMLAttributes } from 'react'

import { cn } from '../../lib/utils'

type SliderProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'type'>

export function Slider({ className, min = 0, max = 100, value = 0, style, ...props }: SliderProps) {
  const minimum = Number(min)
  const maximum = Number(max)
  const current = Number(value)
  const progress = maximum > minimum
    ? Math.max(0, Math.min(100, ((current - minimum) / (maximum - minimum)) * 100))
    : 0

  return (
    <input
      className={cn(
        'h-1 w-full cursor-pointer appearance-none rounded-full outline-none disabled:pointer-events-none disabled:opacity-45',
        'focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[hsl(var(--success))]',
        '[&::-webkit-slider-thumb]:h-3.5 [&::-webkit-slider-thumb]:w-3.5 [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:rounded-full [&::-webkit-slider-thumb]:border-[1.5px] [&::-webkit-slider-thumb]:border-[hsl(var(--text))] [&::-webkit-slider-thumb]:bg-[hsl(var(--panel))] [&::-webkit-slider-thumb]:shadow-[0_1px_2px_rgba(0,0,0,0.18)]',
        '[&::-moz-range-thumb]:h-3.5 [&::-moz-range-thumb]:w-3.5 [&::-moz-range-thumb]:rounded-full [&::-moz-range-thumb]:border-[1.5px] [&::-moz-range-thumb]:border-[hsl(var(--text))] [&::-moz-range-thumb]:bg-[hsl(var(--panel))] [&::-moz-range-thumb]:shadow-[0_1px_2px_rgba(0,0,0,0.18)]',
        className,
      )}
      max={max}
      min={min}
      style={{
        background: `linear-gradient(to right, hsl(var(--text)) 0%, hsl(var(--text)) ${progress}%, hsl(var(--border-strong)) ${progress}%, hsl(var(--border-strong)) 100%)`,
        ...style,
      }}
      type="range"
      value={value}
      {...props}
    />
  )
}
