import { listen } from '@tauri-apps/api/event'
import { useCallback, useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { controlConfirmRespond } from '../lib/api'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'

interface ConfirmRequestPayload {
  id: string
  action: string
  subject: string
}

interface ConfirmClosedPayload {
  id: string
}

export function ControlConfirmDialog() {
  const { t } = useTranslation()
  const [request, setRequest] = useState<ConfirmRequestPayload | null>(null)
  const [responding, setResponding] = useState(false)

  useEffect(() => {
    let unlistenRequest: (() => void) | null = null
    let unlistenClosed: (() => void) | null = null

    void (async () => {
      try {
        unlistenRequest = await listen<ConfirmRequestPayload>('control-confirm-requested', (event) => {
          setResponding(false)
          setRequest(event.payload)
        })
        unlistenClosed = await listen<ConfirmClosedPayload>('control-confirm-closed', (event) => {
          setRequest((current) => (current?.id === event.payload.id ? null : current))
          setResponding(false)
        })
      } catch {
        // Desktop runtime only.
      }
    })()

    return () => {
      unlistenRequest?.()
      unlistenClosed?.()
    }
  }, [])

  const respond = useCallback(
    async (accept: boolean) => {
      if (!request || responding) return
      const current = request
      setResponding(true)
      setRequest(null)
      try {
        await controlConfirmRespond(current.id, accept)
      } finally {
        setResponding(false)
      }
    },
    [request, responding],
  )

  const title =
    request?.action === 'notes.delete'
      ? t('controlConfirm.notesDeleteTitle')
      : t('controlConfirm.defaultTitle')
  const description =
    request?.action === 'notes.delete'
      ? t('controlConfirm.notesDeleteDesc', { title: request.subject })
      : t('controlConfirm.defaultDesc', { action: request?.action ?? '' })
  const confirmLabel =
    request?.action === 'notes.delete'
      ? t('controlConfirm.delete')
      : t('common.confirm')

  return (
    <Dialog
      backdropClassName="z-[70]"
      className="w-[448px] px-5 pb-4 pt-5"
      onClose={() => {
        void respond(false)
      }}
      open={Boolean(request)}
    >
      <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))]">{title}</h3>
      <p className="mt-1.5 whitespace-pre-line text-[13px] text-[hsl(var(--text-secondary))]">{description}</p>
      <div className="mt-5 flex items-center justify-end gap-2">
        <Button onClick={() => { void respond(false) }} size="sm" variant="secondary">
          {t('common.cancel')}
        </Button>
        <Button
          onClick={() => { void respond(true) }}
          size="sm"
          variant={request?.action === 'notes.delete' ? 'danger' : 'primary'}
        >
          {confirmLabel}
        </Button>
      </div>
    </Dialog>
  )
}
