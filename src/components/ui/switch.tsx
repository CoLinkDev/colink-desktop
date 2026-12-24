import type { InputHTMLAttributes } from 'react'

import { cn } from '../../lib/utils'

type SwitchProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'type'>

export function Switch({ className, checked, ...props }: SwitchProps) {
  return (
    <label className={cn('colink-switch relative inline-flex h-5 w-9 shrink-0 cursor-pointer items-center select-none has-[:disabled]:cursor-not-allowed has-[:disabled]:opacity-45', className)}>
      <input
        checked={checked}
        className="colink-switch-input peer sr-only"
        type="checkbox"
        {...props}
      />
      <span className="absolute inset-0 rounded-[10px] bg-[hsl(var(--border-strong))] transition-colors duration-[220ms] ease-[var(--ease)] peer-checked:bg-[hsl(var(--success))] peer-focus-visible:outline peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-[hsl(var(--success))]" />
      <span className="colink-switch-thumb pointer-events-none absolute left-[3px] top-[3px] h-[14px] w-[14px] rounded-[7px] bg-white shadow-[0_1px_2px_rgba(0,0,0,0.18)] transition-[left,width] duration-[260ms] ease-[var(--ease-out)] peer-checked:left-[19px]" />
    </label>
  )
}
