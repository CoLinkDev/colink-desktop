import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'

import { Button } from './ui/button'

interface ConfirmDialogProps {
  title: string
  description: string
  confirmLabel?: string
  destructive?: boolean
  onConfirm: () => void
  onCancel: () => void
}

/** In-app replacement for `window.confirm`, styled like the other dialogs. */
export function ConfirmDialog({ title, description, confirmLabel, destructive = false, onConfirm, onCancel }: ConfirmDialogProps) {
  const { t } = useTranslation()
  return createPortal(
    <div className="fixed inset-0 z-[70] flex items-center justify-center bg-black/40 backdrop-blur-sm animate-fade-in" onClick={onCancel}>
      <div
        aria-modal="true"
        className="w-full max-w-md rounded-xl border bg-[hsl(var(--panel))] p-6 shadow-xl animate-scale-in"
        data-traffic-overlay="true"
        onClick={(event) => event.stopPropagation()}
        role="dialog"
      >
        <div className="text-[16px] font-semibold text-[hsl(var(--text))]">{title}</div>
        <p className="mt-2 whitespace-pre-line text-[13px] text-[hsl(var(--text-secondary))]">{description}</p>
        <div className="mt-6 flex justify-end gap-2">
          <Button onClick={onCancel} size="sm" variant="secondary">{t('common.cancel')}</Button>
          <Button onClick={onConfirm} size="sm" variant={destructive ? 'danger' : 'primary'}>
            {confirmLabel ?? t('common.confirm')}
          </Button>
        </div>
      </div>
    </div>,
    document.body,
  )
}
