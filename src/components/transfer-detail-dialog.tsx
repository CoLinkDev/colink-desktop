import { X } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { transferDisplayName, transferErrorMessage, transferRouteLabel } from '../lib/transfer-display'
import type { FileTransferRecord } from '../lib/types'
import { formatBytes } from '../lib/utils'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'
import { PropertyGroup, PropertyRow } from './ui/property-list'

interface TransferDetailDialogProps {
  open: boolean
  transfer: FileTransferRecord | null
  deviceName: string | null
  onClose: () => void
}

export function TransferDetailDialog({ open, transfer, deviceName, onClose }: TransferDetailDialogProps) {
  const { t } = useTranslation()

  const separatorIndex = transfer ? transfer.checksum.indexOf(':') : -1
  const algorithm = transfer && separatorIndex >= 0 ? transfer.checksum.slice(0, separatorIndex).toLowerCase() : ''
  const hashContent = transfer && separatorIndex >= 0 ? transfer.checksum.slice(separatorIndex + 1) : ''
  const algorithmLabel = algorithm === 'none'
    ? t('common.none')
    : algorithm === 'blake3'
      ? 'BLAKE3'
      : algorithm === 'sha256'
        ? 'SHA-256'
        : algorithm || '?'
  const hashLabel = algorithm === 'none' ? t('common.none') : hashContent
  const statusLabel = transfer ? t(`transfers.status.${transfer.status}`, { defaultValue: transfer.status }) : ''
  const timeText = transfer ? new Date(transfer.createdAt).toLocaleString() : ''
  const directionLabel = transfer
    ? (transfer.direction === 'outbound' ? t('transfers.directionSend') : t('transfers.directionReceive'))
    : ''
  const routeLabel = transfer ? transferRouteLabel(transfer.route, t) : ''
  const localPath = transfer ? (transfer.finalPath || transfer.tempPath) : null
  const result = transfer ? parseTransferResult(transfer.resultJson) : null
  const displayName = transfer ? transferDisplayName(transfer, t) : ''
  const transferError = transfer ? transferErrorMessage(transfer.error, transfer.protocol, t) : null
  const resultLabel = result
    ? `${t(`transfers.status.${result.outcome === 'success' ? 'completed' : result.outcome}`, { defaultValue: result.outcome })} · ${t('transfers.failureCount', { count: result.failures.length })}`
    : null

  return (
    <Dialog
      className="flex max-h-[82vh] w-[560px] max-w-[calc(100vw-48px)] flex-col overflow-hidden px-5 pb-4 pt-5"
      dismissible={false}
      open={open && Boolean(transfer)}
    >
      {transfer && (
        <>
          <div className="flex shrink-0 items-start justify-between gap-3">
            <div className="min-w-0">
              <h3 className="font-display break-words text-[15px] font-semibold text-[hsl(var(--text))] select-none">
                {displayName}
              </h3>
              <div className="mt-0.5 text-[12px] text-[hsl(var(--muted))]">{statusLabel}</div>
            </div>
            <button
              className="grid h-7 w-7 shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-colors hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]"
              onClick={onClose}
              title={t('common.close')}
              type="button"
            >
              <X className="h-4 w-4" strokeWidth={1.6} />
            </button>
          </div>

          <div className="mt-4 min-h-0 flex-1 space-y-4 overflow-y-auto pr-1">
            <PropertyGroup title={t('transfers.detailsGroups.basic')}>
              <PropertyRow label={t('transfers.details.status')} value={statusLabel} />
              {transferError && <PropertyRow label={t('transfers.details.error')} value={transferError} />}
              <PropertyRow label={t('transfers.details.time')} value={timeText} />
              <PropertyRow label={t('transfers.details.fileSize')} value={formatBytes(transfer.fileSize)} />
              <PropertyRow label={t('transfers.details.protocol')} value={transfer.protocol.toUpperCase()} />
              <PropertyRow label={t('transfers.details.items')} value={String(transfer.itemCount)} />
              <PropertyRow label={t('transfers.details.retries')} value={String(transfer.retryCount)} />
              {resultLabel && <PropertyRow label={t('transfers.details.result')} value={resultLabel} />}
            </PropertyGroup>

            <PropertyGroup title={t('transfers.detailsGroups.integrity')}>
              <PropertyRow
                copyable={Boolean(localPath)}
                copyValue={localPath ?? undefined}
                label={t('transfers.details.localLocation')}
                mono
                value={localPath || t('common.none')}
              />
              <PropertyRow label={t('transfers.details.hashAlgorithm')} value={algorithmLabel} />
              <PropertyRow
                copyable={Boolean(hashContent && algorithm !== 'none')}
                copyValue={hashContent}
                label={t('transfers.details.hash')}
                mono
                value={hashLabel}
              />
            </PropertyGroup>

            <PropertyGroup title={t('transfers.detailsGroups.transfer')}>
              <PropertyRow label={t('transfers.details.direction')} value={directionLabel} />
              <PropertyRow label={t('transfers.details.route')} value={routeLabel} />
              <PropertyRow label={t('transfers.details.device')} value={deviceName || transfer.deviceId} />
            </PropertyGroup>
          </div>

          <div className="mt-5 flex shrink-0 items-center justify-end gap-2">
            <Button onClick={onClose} variant="primary">
              {t('common.close')}
            </Button>
          </div>
        </>
      )}
    </Dialog>
  )
}

interface TransferResultSummary {
  outcome: string
  failures: Array<{ index: number; reason: string }>
}

function parseTransferResult(value: string | null): TransferResultSummary | null {
  if (!value) return null
  try {
    const result = JSON.parse(value) as Partial<TransferResultSummary>
    return typeof result.outcome === 'string' && Array.isArray(result.failures)
      ? { outcome: result.outcome, failures: result.failures }
      : null
  } catch {
    return null
  }
}
