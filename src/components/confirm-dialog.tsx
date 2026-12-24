import { useTranslation } from 'react-i18next'

import { Button } from './ui/button'
import { Dialog } from './ui/dialog'

interface ConfirmDialogProps {
  open: boolean
  title: string
  description: string
  confirmLabel?: string
  destructive?: boolean
  onConfirm: () => void
  onCancel: () => void
}

/** In-app replacement for `window.confirm`. Asks for a decision, so clicking outside / Escape do nothing. */
export function ConfirmDialog({ open, title, description, confirmLabel, destructive = false, onConfirm, onCancel }: ConfirmDialogProps) {
  const { t } = useTranslation()
  return (
    <Dialog
      backdropClassName="z-[70]"
      className="w-[448px] px-5 pb-4 pt-5"
      dismissible={false}
      open={open}
    >
      <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))]">{title}</h3>
      <p className="mt-1.5 whitespace-pre-line text-[13px] text-[hsl(var(--text-secondary))]">{description}</p>
      <div className="mt-5 flex items-center justify-end gap-2">
        <Button onClick={onCancel} size="sm" variant="secondary">{t('common.cancel')}</Button>
        <Button onClick={onConfirm} size="sm" variant={destructive ? 'danger' : 'primary'}>
          {confirmLabel ?? t('common.confirm')}
        </Button>
      </div>
    </Dialog>
  )
}
