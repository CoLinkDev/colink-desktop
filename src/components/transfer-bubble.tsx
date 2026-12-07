import {
  AlertCircle,
  Archive,
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  ExternalLink,
  File,
  FileText,
  FolderOpen,
  Folder,
  Files,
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
import { cn, formatBytes, formatTimestamp } from '../lib/utils'
import { showTransferRoute, transferDisplayName, transferErrorMessage, transferKind, transferProgress, transferRouteLabel } from '../lib/transfer-display'
import type { FileOfferRequest, FileTransferRecord } from '../lib/types'

interface TransferBubbleCardProps {
  transfer: FileTransferRecord
  speed?: number | null
  language?: string
  onCancel: (fileId: string) => void
  onOpen: (fileId: string) => void
  onReveal: (fileId: string) => void
  onDetails: (transfer: FileTransferRecord) => void
}

function TransferFileIcon({ transfer }: { transfer: FileTransferRecord | FileOfferRequest }) {
  const extension = transfer.fileName.split('.').pop()?.toLowerCase() ?? ''
  const className = 'h-4 w-4'
  const kind = transferKind(transfer)
  if (kind === 'collection') return <Files className={className} />
  if (kind === 'folder') return <Folder className={className} />
  if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg'].includes(extension)) return <Image className={className} />
  if (['mp3', 'wav', 'flac', 'm4a', 'ogg'].includes(extension)) return <Music className={className} />
  if (['mp4', 'mov', 'mkv', 'webm', 'avi'].includes(extension)) return <Video className={className} />
  if (['zip', '7z', 'rar', 'tar', 'gz', 'bz2'].includes(extension)) return <Archive className={className} />
  if (['txt', 'md', 'pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx'].includes(extension)) return <FileText className={className} />
  return <File className={className} />
}

export function TransferBubbleCard({
  transfer,
  speed,
  language,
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
  const completed = ['completed', 'partial'].includes(transfer.status)
  const failed = ['failed', 'cancelled', 'rejected'].includes(transfer.status)
  const progress = transferProgress(transfer)
  const statusLabel = t(`transfers.status.${transfer.status}`, { defaultValue: transfer.status })
  const displayName = transferDisplayName(transfer, t)
  const transferError = transferErrorMessage(transfer.error, transfer.protocol, t)
  const routeLabel = transferRouteLabel(transfer.route, t)
  const canOpen = transfer.direction === 'inbound' && completed && Boolean(transfer.finalPath)

  return (
    <div className={cn(
      'max-w-[min(88%,560px)] rounded-2xl border px-3.5 py-3 shadow-sm',
      transfer.direction === 'outbound'
        ? 'ml-auto rounded-br-md border-[hsl(var(--text)/0.08)] bg-[hsl(var(--text)/0.07)]'
        : 'rounded-bl-md border-[hsl(var(--border))] bg-[hsl(var(--panel-2)/0.45)]',
    )}>
      <div className="flex items-start gap-3">
        <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-[hsl(var(--panel-2))] text-[hsl(var(--text-secondary))]">
          <TransferFileIcon transfer={transfer} />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <div className="truncate text-[13px] font-semibold text-[hsl(var(--text))]" title={displayName}>
                {displayName}
              </div>
              <div className="mt-1 flex items-center gap-1.5 text-[11px] text-[hsl(var(--muted))]">
                {transfer.direction === 'outbound' ? <ArrowUp className="h-3 w-3" /> : <ArrowDown className="h-3 w-3" />}
                <span>{formatBytes(transfer.fileSize)}</span>
                {showTransferRoute(transfer) && (
                  <>
                    <span>·</span>
                    <span>{routeLabel}</span>
                  </>
                )}
              </div>
            </div>
            <Button aria-label={t('transfers.detailsTitle')} className="h-7 w-7 shrink-0 px-0" onClick={() => onDetails(transfer)} size="sm" title={t('transfers.detailsTitle')} variant="ghost">
              <Info className="h-3.5 w-3.5" />
            </Button>
          </div>

          <div className="mt-3 flex items-center justify-between gap-2 text-[11px]">
            <span className={cn(
              'truncate font-medium',
              completed ? 'text-[hsl(var(--success))]' : failed ? 'text-[hsl(var(--danger))]' : 'text-[hsl(var(--text-secondary))]',
            )} title={failed ? (transferError || statusLabel) : statusLabel}>
              {failed ? (transferError || statusLabel) : statusLabel}
            </span>
            <span className="shrink-0 text-[hsl(var(--muted))]">
              {formatBytes(transfer.transferredBytes)} / {formatBytes(transfer.fileSize)}
              {inFlight && speed !== null && speed !== undefined ? ` · ${formatBytes(Math.max(0, speed))}/s` : ''}
            </span>
          </div>
          <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-[hsl(var(--border))]">
            <div
              className={cn(
                'h-full rounded-full transition-all duration-300',
                failed ? 'bg-[hsl(var(--danger))]' : completed ? 'bg-[hsl(var(--success))]' : 'bg-[hsl(var(--text-secondary))]',
              )}
              style={{ width: `${Math.max(active || completed ? 4 : 0, progress * 100)}%` }}
            />
          </div>

          <div className="mt-2 flex items-center justify-between gap-2">
            <span className="text-[10px] text-[hsl(var(--muted))]">{formatTimestamp(transfer.createdAt, language)}</span>
            <div className="flex items-center gap-1">
              {canOpen && (
                <>
                  <Button aria-label={t('transfers.openFile')} className="h-7 w-7 px-0" onClick={() => onOpen(transfer.fileId)} size="sm" title={t('transfers.openFile')} variant="ghost"><ExternalLink className="h-3.5 w-3.5" /></Button>
                  <Button aria-label={t('transfers.revealFile')} className="h-7 w-7 px-0" onClick={() => onReveal(transfer.fileId)} size="sm" title={t('transfers.revealFile')} variant="ghost"><FolderOpen className="h-3.5 w-3.5" /></Button>
                </>
              )}
              {active && (
                <Button aria-label={t('transfers.cancelTitle')} className="h-7 w-7 px-0" onClick={() => onCancel(transfer.fileId)} size="sm" title={t('transfers.cancelTitle')} variant="ghost">
                  {inFlight ? <X className="h-3.5 w-3.5" /> : <LoaderCircle className="h-3.5 w-3.5" />}
                </Button>
              )}
              {completed && <CheckCircle2 className="ml-1 h-4 w-4 text-[hsl(var(--success))]" />}
              {failed && <AlertCircle className="ml-1 h-4 w-4 text-[hsl(var(--danger))]" />}
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}

interface FileOfferBubbleProps {
  request: FileOfferRequest
  timestamp: number
  acting: boolean
  onRespond: (request: FileOfferRequest, accepted: boolean, destination?: string) => void
  onChooseDestination: () => Promise<string | null>
}

export function FileOfferBubble({ request, timestamp, acting, onRespond, onChooseDestination }: FileOfferBubbleProps) {
  const { t, i18n } = useTranslation()
  const [destination, setDestination] = useState<string | null>(null)
  const displayName = transferDisplayName(request, t)
  return (
    <div className="max-w-[min(88%,560px)] rounded-2xl rounded-bl-md border border-[hsl(var(--border))] bg-[hsl(var(--panel-2)/0.45)] px-3.5 py-3 shadow-sm">
      <div className="flex items-start gap-3">
        <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-[hsl(var(--panel-2))] text-[hsl(var(--accent))]"><TransferFileIcon transfer={request} /></div>
        <div className="min-w-0 flex-1">
          <div className="text-[12px] font-medium text-[hsl(var(--text-secondary))]">{t('fileOffers.description', { name: request.deviceName || request.deviceId })}</div>
          <div className="mt-2 truncate text-[13px] font-semibold text-[hsl(var(--text))]" title={displayName}>{displayName}</div>
          <div className="mt-1 text-[11px] text-[hsl(var(--muted))]">
            {formatBytes(request.fileSize)}
            {request.itemCount > 1 ? ` · ${t('files.itemCount', { count: request.itemCount })}` : ''}
          </div>
          {destination && (
            <div className="mt-1 truncate text-[11px] text-[hsl(var(--text-secondary))]" title={destination}>
              {destination}
            </div>
          )}
          <div className="mt-3 flex items-center justify-between gap-2">
            <span className="text-[10px] text-[hsl(var(--muted))]">{formatTimestamp(timestamp, i18n.language)}</span>
            <div className="flex gap-2">
              <Button disabled={acting} onClick={() => onRespond(request, false)} size="sm" variant="secondary">{t('common.cancel')}</Button>
              <Button
                disabled={acting}
                onClick={() => void onChooseDestination().then((selected) => {
                  if (selected) setDestination(selected)
                })}
                size="sm"
                variant="secondary"
              >
                <FolderOpen className="h-3.5 w-3.5" />
                {t('fileOffers.changeDestination')}
              </Button>
              <Button disabled={acting} onClick={() => onRespond(request, true, destination ?? undefined)} size="sm">{acting ? <LoaderCircle className="h-3.5 w-3.5 animate-spin" /> : null}{t('fileOffers.accept')}</Button>
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}
