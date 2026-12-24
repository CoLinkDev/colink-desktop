import { cva, type VariantProps } from 'class-variance-authority'
import type { ButtonHTMLAttributes } from 'react'

import { cn } from '../../lib/utils'

const buttonVariants = cva(
  'inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-[6px] text-[13px] font-medium transition-[background-color,border-color,color,opacity,filter,transform] duration-150 disabled:pointer-events-none disabled:opacity-45 active:scale-[0.98] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[hsl(var(--success))] focus-visible:ring-offset-1',
  {
    variants: {
      variant: {
        primary:
          'border border-transparent bg-[hsl(var(--accent))] text-[hsl(var(--accent-foreground))] hover:bg-[hsl(var(--accent-hover))]',
        secondary:
          'border border-[hsl(var(--border-strong))] bg-[hsl(var(--panel))] text-[hsl(var(--text))] hover:bg-[hsl(var(--hover-2))]',
        ghost:
          'border border-transparent bg-transparent text-[hsl(var(--text-secondary))] hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]',
        danger:
          'border border-transparent bg-[hsl(var(--danger-button))] text-white hover:brightness-[1.06]',
      },
      size: {
        default: 'h-[30px] px-3',
        sm: 'h-[28px] px-[10px] text-[12.5px]',
        lg: 'h-9 px-4',
      },
    },
    defaultVariants: {
      variant: 'primary',
      size: 'default',
    },
  },
)

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> &
  VariantProps<typeof buttonVariants>

export function Button({
  className,
  variant,
  size,
  type = 'button',
  ...props
}: ButtonProps) {
  return (
    <button
      className={cn(buttonVariants({ variant, size }), className)}
      type={type}
      {...props}
    />
  )
}
