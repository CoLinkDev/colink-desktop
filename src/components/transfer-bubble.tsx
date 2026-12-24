import {
  AlertCircle,
  Archive,
  ExternalLink,
  File,
  FileText,
  Files,
  Folder,
  FolderOpen,
  Image,
  Info,
  LoaderCircle,
  Music,
  Video,
  X,
} from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Button } from './ui/button'
import { cn, formatBytes } from '../lib/utils'
import {
  transferDisplayName,
  transferErrorMessage,
  transferKind,
  transferProgress,
  transferRouteLabel,
} from '../lib/transfer-display'
import type { FileOfferRequest, FileTransferRecord } from '../lib/types'

interface TransferBubbleCardProps {
  transfer: FileTransferRecord
  speed?: number | null
  onCancel: (fileId: string) => void
  onOpen: (fileId: string) => void
  onReveal: (fileId: string) => void
  onDetails: (transfer: FileTransferRecord) => void
}

function TransferFileIcon({ transfer }: { transfer: FileTransferRecord | FileOfferRequest }) {
  const extension = transfer.fileName.split('.').pop()?.toLowerCase() ?? ''
  const className = 'h-[18px] w-[18px] shrink-0'
  const kind = transferKind(transfer)
  if (kind === 'collection') return <Files className={className} strokeWidth={1.6} />
  if (kind === 'folder') return <Folder className={className} strokeWidth={1.6} />
  if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg'].includes(extension)) return <Image className={className} strokeWidth={1.6} />
  if (['mp3', 'wav', 'flac', 'm4a', 'ogg'].includes(extension)) return <Music className={className} strokeWidth={1.6} />
  if (['mp4', 'mov', 'mkv', 'webm', 'avi'].includes(extension)) return <Video className={className} strokeWidth={1.6} />
  if (['zip', '7z', 'rar', 'tar', 'gz', 'bz2'].includes(extension)) return <Archive className={className} strokeWidth={1.6} />
  if (['txt', 'md', 'pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx'].includes(extension)) return <FileText className={className} strokeWidth={1.6} />
  return <File className={className} strokeWidth={1.6} />
}

function parsePartialFailureCount(resultJson: string | null): number {
  if (!resultJson) return 0
  try {
    const parsed = JSON.parse(resultJson) as { failures?: unknown }
    return Array.isArray(parsed.failures) ? parsed.failures.length : 0
  } catch {
    return 0
  }
}

export function TransferBubbleCard({
  transfer,
  speed,
  onCancel,
  onOpen,
  onReveal,
  onDetails,
}: TransferBubbleCardProps) {
  const { t } = useTranslation()
  const active = [
    'offered',
    'pending',
    'waiting',
    'connectingLan',
    'connectingTunnel',
    'transferring',
    'serving',
    'publishing',
    'finalizing',
    'sending',
    'receiving',
  ].includes(transfer.status)
  const inFlight = ['transferring', 'sending', 'receiving'].includes(transfer.status)
  const canOpen = transfer.direction === 'inbound'
    && ['completed', 'partial'].includes(transfer.status)
    && Boolean(transfer.finalPath)
  const failed = ['failed', 'rejected'].includes(transfer.status)
  const isCancelled = transfer.status === 'cancelled'
  const isPartial = transfer.status === 'partial'
  const isUnconfirmed = transfer.status === 'unconfirmed'
  const muted = ['cancelled', 'failed', 'rejected'].includes(transfer.status)
  const progress = transferProgress(transfer)
  const statusLabel = t(`transfers.status.${transfer.status}`, { defaultValue: transfer.status })
  const displayName = transferDisplayName(transfer, t)
  const transferError = transferErrorMessage(transfer.error, transfer.protocol, t)
  const routeLabel = transferRouteLabel(transfer.route, t)
  const partialFailures = isPartial ? parsePartialFailureCount(transfer.resultJson) : 0
  // Success is implicit: completed shows nothing; in-flight transfers already show progress and speed.
  const showStatus = transfer.status !== 'completed' && !inFlight
  const statusText = failed
    ? (transferError || statusLabel)
    : isPartial && partialFailures > 0
      ? `${statusLabel} · ${t('transfers.failureCount', { count: partialFailures })}`
      : statusLabel

  return (
    <div
      className={cn(
        'group/tcard mt-1.5 flex w-[clamp(360px,56%,640px)] max-w-full items-center gap-2.5 rounded-[10px] border border-[hsl(var(--border))] py-2.5 pl-3 pr-2 transition-colors duration-200',
      )}
    >
      <span className={cn('text-[hsl(var(--muted))]', muted && 'opacity-55')}>
        <TransferFileIcon transfer={transfer} />
      </span>

      <div className="min-w-0 flex-1">
        <div
          className={cn(
            'truncate text-[13px] font-medium text-[hsl(var(--text))]',
            muted && 'opacity-55',
          )}
          title={displayName}
        >
          {displayName}
        </div>

        {active && (
          <div className="my-1.5 h-[3px] overflow-hidden rounded-[2px] bg-[hsl(var(--border))]">
            <div
              className="h-full rounded-[2px] bg-[hsl(var(--success))] transition-[width] duration-[250ms] ease-linear"
              style={{ width: `${Math.max(4, progress * 100)}%` }}
            />
          </div>
        )}

        <div className="flex flex-nowrap items-center gap-x-3 text-[12px] text-[hsl(var(--muted))]">
          <span className="shrink-0 tabular-nums">
            {active
              ? `${formatBytes(transfer.transferredBytes)} / ${formatBytes(transfer.fileSize)}`
              : formatBytes(transfer.fileSize)}
          </span>

          {active && inFlight && speed !== null && speed !== undefined && (
            <span className="shrink-0 tabular-nums">{formatBytes(Math.max(0, speed))}/s</span>
          )}

          {active && transfer.route !== 'pending' && (
            <span className="shrink-0 truncate">{routeLabel}</span>
          )}

          {showStatus && (
            <span className="inline-flex min-w-0 items-center gap-1">
              {failed && (
                <AlertCircle className="h-3.5 w-3.5 shrink-0 text-[hsl(var(--danger))]" />
              )}
              <span
                className={cn(
                  'min-w-0 truncate',
                  failed && 'text-[hsl(var(--danger))]',
                  (isPartial || isUnconfirmed) && 'text-[hsl(var(--warning))]',
                  isCancelled && 'text-[hsl(var(--muted))]',
                )}
                title={statusText}
              >
                {statusText}
              </span>
            </span>
          )}
        </div>
      </div>

      <div className="flex shrink-0 items-center gap-0.5">
        {canOpen && (
          <>
            <button
              aria-label={t('transfers.openFile')}
              className="grid h-7 w-7 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94]"
              onClick={() => onOpen(transfer.fileId)}
              title={t('transfers.openFile')}
              type="button"
            >
              <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.6} />
            </button>
            <button
              aria-label={t('transfers.revealFile')}
              className="grid h-7 w-7 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94]"
              onClick={() => onReveal(transfer.fileId)}
              title={t('transfers.revealFile')}
              type="button"
            >
              <FolderOpen className="h-3.5 w-3.5" strokeWidth={1.6} />
            </button>
          </>
        )}

        {active && (
          <button
            aria-label={t('transfers.cancelTitle')}
            className="grid h-7 w-7 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94]"
            onClick={() => onCancel(transfer.fileId)}
            title={t('transfers.cancelTitle')}
            type="button"
          >
            {inFlight ? (
              <X className="h-3.5 w-3.5" strokeWidth={1.7} />
            ) : (
              <LoaderCircle className="h-3.5 w-3.5 animate-spin" strokeWidth={1.7} />
            )}
          </button>
        )}

        <button
          aria-label={t('transfers.detailsTitle')}
          className="grid h-7 w-7 place-items-center rounded-[6px] text-[hsl(var(--muted))] opacity-0 transition-[opacity,background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] focus-visible:opacity-100 active:scale-[0.94] group-hover/tcard:opacity-100"
          onClick={() => onDetails(transfer)}
          title={t('transfers.detailsTitle')}
          type="button"
        >
          <Info className="h-3.5 w-3.5" strokeWidth={1.6} />
        </button>
      </div>
    </div>
  )
}

interface FileOfferBubbleProps {
  request: FileOfferRequest
  acting: boolean
  defaultDestination?: string
  onRespond: (request: FileOfferRequest, accepted: boolean, destination?: string) => void
  onChooseDestination: () => Promise<string | null>
}

export function FileOfferBubble({
  request,
  acting,
  defaultDestination,
  onRespond,
  onChooseDestination,
}: FileOfferBubbleProps) {
  const { t } = useTranslation()
  const [destination, setDestination] = useState<string | null>(null)
  const displayName = transferDisplayName(request, t)
  const shownDestination = destination ?? defaultDestination ?? ''

  return (
    <div className="mt-1.5 w-[clamp(380px,64%,720px)] max-w-full rounded-[10px] bg-[hsl(var(--panel-2))] py-3 pl-3.5 pr-3">
      <div className="flex items-center gap-3">
        <span className="shrink-0 text-[hsl(var(--text-secondary))]">
          <TransferFileIcon transfer={request} />
        </span>

        <div className="min-w-0 flex-1">
          <div className="text-[13.5px] font-medium text-[hsl(var(--text))]">
            {t('fileOffers.description', { name: request.deviceName || request.deviceId })}
          </div>
          <div className="mt-0.5 truncate text-[12px] text-[hsl(var(--muted))]" title={displayName}>
            {displayName} · {formatBytes(request.fileSize)}
            {request.itemCount > 1 ? ` · ${t('files.itemCount', { count: request.itemCount })}` : ''}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <Button disabled={acting} onClick={() => onRespond(request, false)} size="sm" variant="secondary">
            {t('common.cancel')}
          </Button>
          <Button
            disabled={acting}
            onClick={() => onRespond(request, true, destination ?? undefined)}
            size="sm"
            variant="primary"
          >
            {acting && <LoaderCircle className="h-3.5 w-3.5 animate-spin" />}
            {t('fileOffers.accept')}
          </Button>
        </div>
      </div>

      <div className="ml-[30px] mt-2 flex items-center gap-2 text-[12px] text-[hsl(var(--muted))]">
        <span className="min-w-0 truncate" title={shownDestination}>
          {t('fileOffers.destination')}: {shownDestination || '—'}
        </span>
        <button
          className="shrink-0 text-[hsl(var(--text))] underline decoration-[hsl(var(--border-strong))] underline-offset-[3px] transition-colors hover:decoration-[hsl(var(--text-secondary))] disabled:opacity-45"
          disabled={acting}
          onClick={() =>
            void onChooseDestination().then((selected) => {
              if (selected) setDestination(selected)
            })
          }
          type="button"
        >
          {t('fileOffers.changeDestination')}
        </button>
      </div>
    </div>
  )
}
