import type { InputHTMLAttributes } from 'react'
import { Check } from 'lucide-react'

import { cn } from '../../lib/utils'

export type CheckboxProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'type'>

export function Checkbox({ className, checked, disabled, ...props }: CheckboxProps) {
  return (
    <span
      className={cn(
        'relative inline-flex h-[15px] w-[15px] shrink-0 items-center justify-center align-middle',
        disabled && 'opacity-45',
        className,
      )}
    >
      <input
        checked={checked}
        className="peer sr-only"
        disabled={disabled}
        type="checkbox"
        {...props}
      />
      <span
        aria-hidden="true"
        className={cn(
          'flex h-full w-full items-center justify-center rounded-[4px] border-[1.5px] transition-[background-color,border-color,box-shadow] duration-150',
          'peer-focus-visible:shadow-[0_0_0_3px_hsl(var(--muted)/0.2)]',
          checked
            ? 'border-[hsl(var(--text))] bg-[hsl(var(--text))] text-[hsl(var(--panel))]'
            : 'border-[hsl(var(--border-strong))] bg-transparent text-transparent',
        )}
      >
        <Check className="h-[11px] w-[11px]" strokeWidth={3} />
      </span>
    </span>
  )
}
