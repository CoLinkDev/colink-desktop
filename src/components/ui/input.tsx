import type { InputHTMLAttributes } from 'react'

import { cn } from '../../lib/utils'

export function Input({
  className,
  ...props
}: InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      className={cn(
        'h-[30px] w-full min-w-0 rounded-[6px] border border-[hsl(var(--border-strong))] bg-[hsl(var(--panel))] px-[10px] text-[13px] text-[hsl(var(--text))] outline-none transition-[border-color,box-shadow] duration-150 placeholder:text-[hsl(var(--muted))] focus:border-[hsl(var(--muted))] focus:shadow-[0_0_0_3px_hsl(var(--muted)/0.18)] disabled:cursor-not-allowed disabled:opacity-45',
        className,
      )}
      {...props}
    />
  )
}
