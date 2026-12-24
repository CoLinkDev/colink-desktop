import type { ReactNode } from 'react'
import { Copy } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { cn } from '../../lib/utils'

export interface PropertyGroupProps {
  title?: string
  children: ReactNode
  className?: string
}

export function PropertyGroup({ title, children, className }: PropertyGroupProps) {
  return (
    <section className={className}>
      {title && (
        <h4 className="mb-2 ml-0.5 text-[12px] font-medium text-[hsl(var(--muted))]">
          {title}
        </h4>
      )}
      <div className="overflow-hidden rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--panel-2)/0.5)]">
        {children}
      </div>
    </section>
  )
}

export interface PropertyRowProps {
  label: string
  value: ReactNode
  mono?: boolean
  copyable?: boolean
  copyValue?: string
  layout?: 'inline' | 'stacked'
  className?: string
}

export function PropertyRow({
  label,
  value,
  mono = false,
  copyable = false,
  copyValue,
  layout = 'inline',
  className,
}: PropertyRowProps) {
  const { t } = useTranslation()
  const resolvedCopyText = copyValue ?? (typeof value === 'string' || typeof value === 'number' ? String(value) : '')

  function handleCopy() {
    if (!resolvedCopyText) return
    void navigator.clipboard.writeText(resolvedCopyText).then(
      () => toast.success(t('common.copied')),
      () => toast.error(t('common.requestFailed')),
    )
  }

  return (
    <div
      className={cn(
        "group/prow relative grid gap-1 px-[14px] py-[10px] before:absolute before:inset-x-[14px] before:top-0 before:border-t before:border-[hsl(var(--border))] before:content-[''] first:before:hidden",
        layout === 'inline' && 'sm:grid-cols-[132px_minmax(0,1fr)] sm:items-start sm:gap-3',
        className,
      )}
    >
      <div className="text-[12.5px] leading-5 text-[hsl(var(--muted))]">{label}</div>
      <div
        className={cn(
          'min-w-0 break-all text-[hsl(var(--text))] select-text',
          mono ? 'font-mono text-[12px] leading-5' : 'text-[13px] leading-5',
          copyable && 'pr-7',
        )}
      >
        {value}
      </div>
      {copyable && resolvedCopyText && (
        <button
          aria-label={t('common.copy')}
          className="absolute right-2.5 top-2 grid h-6 w-6 place-items-center rounded-[5px] text-[hsl(var(--muted))] opacity-0 transition-[opacity,background-color,color] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] focus-visible:opacity-100 group-hover/prow:opacity-100"
          onClick={handleCopy}
          title={t('common.copy')}
          type="button"
        >
          <Copy className="h-3.5 w-3.5" strokeWidth={1.65} />
        </button>
      )}
    </div>
  )
}
