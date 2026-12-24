import { X } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { transferDisplayName, transferErrorMessage, transferRouteLabel } from '../lib/transfer-display'
import type { FileTransferRecord } from '../lib/types'
import { formatBytes } from '../lib/utils'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'

interface TransferDetailDialogProps {
  open: boolean
  transfer: FileTransferRecord | null
  deviceName: string | null
  onClose: () => void
}

interface DetailRowData {
  label: string
  value: string
  mono?: boolean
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

  const rows: DetailRowData[] = transfer ? [
    { label: t('transfers.details.status'), value: statusLabel },
    ...(transferError
      ? [{ label: t('transfers.details.error'), value: transferError }]
      : []),
    { label: t('transfers.details.time'), value: timeText },
    { label: t('transfers.details.fileSize'), value: formatBytes(transfer.fileSize) },
    { label: t('transfers.details.protocol'), value: transfer.protocol.toUpperCase() },
    { label: t('transfers.details.items'), value: String(transfer.itemCount) },
    { label: t('transfers.details.retries'), value: String(transfer.retryCount) },
    ...(resultLabel
      ? [{ label: t('transfers.details.result'), value: resultLabel }]
      : []),
    { label: t('transfers.details.localLocation'), value: localPath || t('common.none'), mono: true },
    { label: t('transfers.details.hashAlgorithm'), value: algorithmLabel },
    { label: t('transfers.details.hash'), value: hashLabel, mono: true },
    { label: t('transfers.details.direction'), value: directionLabel },
    { label: t('transfers.details.route'), value: routeLabel },
    { label: t('transfers.details.device'), value: deviceName || transfer.deviceId },
  ] : []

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
              <h3 className="break-words text-[15px] font-semibold text-[hsl(var(--text))] select-none">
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

          <div className="mt-3.5 min-h-0 flex-1 overflow-y-auto pr-1">
            <div className="grid grid-cols-[110px_minmax(0,1fr)] gap-x-3 gap-y-[9px] text-[13px] select-text">
              {rows.map((row) => (
                <DetailRow key={row.label} row={row} />
              ))}
            </div>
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

function DetailRow({ row }: { row: DetailRowData }) {
  return (
    <>
      <span className="text-[hsl(var(--muted))]">{row.label}</span>
      <span
        className={
          row.mono
            ? 'break-all font-mono text-[12px] text-[hsl(var(--text))]'
            : 'break-all text-[hsl(var(--text))]'
        }
      >
        {row.value}
      </span>
    </>
  )
}
