import type { TFunction } from 'i18next'

import type { FileTransferRecord } from './types'

export function transferProgress(transfer: Pick<FileTransferRecord, 'fileSize' | 'transferredBytes' | 'status'>) {
  if (transfer.fileSize === 0 && transfer.status === 'completed') return 1
  return transfer.fileSize > 0
    ? Math.max(0, Math.min(1, transfer.transferredBytes / transfer.fileSize))
    : 0
}

const transferReasonKeys: Record<string, string> = {
  'colink:transfer.checksum_mismatch.v1': 'checksumMismatch',
  'colink:transfer.destination_exists.v1': 'destinationExists',
  'colink:transfer.generic.v1': 'generic',
  'colink:transfer.interrupted.v1': 'interrupted',
  'colink:transfer.manifest_invalid.v1': 'manifestInvalid',
  'colink:transfer.name_conflict.v1': 'nameConflict',
  'colink:transfer.no_route.v1': 'noRoute',
  'colink:transfer.offer_expired.v1': 'offerExpired',
  'colink:transfer.peer_unreachable.v1': 'peerUnreachable',
  'colink:transfer.route_failed.v1': 'routeFailed',
  'colink:transfer.route_unsupported.v1': 'routeUnsupported',
  'colink:transfer.source_changed.v1': 'sourceChanged',
  'colink:transfer.storage_full.v1': 'storageFull',
  'colink:transfer.user_cancelled.v1': 'userCancelled',
  'colink:transfer.user_rejected.v1': 'userRejected',
  'colink:transfer.write_failed.v1': 'writeFailed',
}

type TransferSummary = Pick<FileTransferRecord, 'fileName' | 'itemCount' | 'fileCount' | 'dirCount' | 'topLevelNames'>

export function transferKind(transfer: TransferSummary) {
  if (transfer.itemCount > 1) return 'collection'
  return transfer.dirCount > 0 ? 'folder' : 'file'
}

export function transferDisplayName(transfer: TransferSummary, t: TFunction) {
  const kind = transferKind(transfer)
  if (kind === 'folder') {
    return `${transfer.fileName} · ${t('transfers.fileCount', { count: transfer.fileCount })}`
  }
  if (kind === 'collection') {
    const counts = [
      transfer.fileCount > 0 ? t('transfers.fileCount', { count: transfer.fileCount }) : null,
      transfer.dirCount > 0 ? t('transfers.folderCount', { count: transfer.dirCount }) : null,
    ].filter(Boolean).join(' · ')
    if (transfer.topLevelNames.length === 0) return counts
    const names = transfer.topLevelNames.slice(0, 2).join(t('transfers.nameSeparator'))
    return t(transfer.itemCount > 2 ? 'transfers.summaryWithMoreNames' : 'transfers.summaryWithNames', { counts, names })
  }
  return transfer.fileName
}

export function transferErrorMessage(
  error: string | null | undefined,
  protocol: string,
  t: TFunction,
) {
  if (!error) return null
  const key = transferReasonKeys[error]
  if (key) return t(`transfers.failures.${key}`)
  return protocol === 'v4' ? t('transfers.failureGeneric') : error
}

export function showTransferRoute(transfer: Pick<FileTransferRecord, 'route' | 'status'>) {
  return transfer.route !== 'pending'
    || !['completed', 'partial', 'failed', 'cancelled', 'rejected'].includes(transfer.status)
}

export function transferRouteLabel(route: string, t: TFunction) {
  if (route === 'lan') return t('transfers.routeLan')
  if (route === 'cloud') return t('transfers.routeCloud')
  if (route === 'tunnel') return t('transfers.routeTunnel')
  return t('transfers.routePending')
}
