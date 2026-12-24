import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'
import type { LucideIcon } from 'lucide-react'
import {
  AlertCircle,
  Archive,
  CornerLeftUp,
  Download,
  ExternalLink,
  EyeOff,
  File,
  FileAudio,
  FileCode2,
  FileImage,
  FileText,
  FileVideo,
  Folder,
  FolderOpen,
  FolderUp,
  HardDrive,
  LoaderCircle,
  LockKeyhole,
  RefreshCw,
  Upload,
  X,
} from 'lucide-react'

import { Button } from '../components/ui/button'
import { useTargetDevices } from '../components/device-sidebar'
import { readErrorMessage, useAppState } from '../hooks/use-app-state'
import {
  downloadRemoteFilesystemFile,
  listRemoteFilesystem,
  listRemoteFilesystemDownloads,
  listRemoteFilesystemRoots,
  listRemoteFilesystemUploads,
  openReceivedFile,
  pickFolders,
  revealReceivedFile,
  uploadRemoteFilesystemFile,
} from '../lib/api'
import type {
  RemoteFilesystemDownload,
  RemoteFilesystemEntry,
  RemoteFilesystemRoot,
  RemoteFilesystemUpload,
} from '../lib/types'
import { cn, formatBytes, formatTimestamp } from '../lib/utils'

const REMOTE_FILESYSTEM_DOWNLOADS_UPDATED_EVENT = 'remote-filesystem-downloads-updated'
const REMOTE_FILESYSTEM_UPLOADS_UPDATED_EVENT = 'remote-filesystem-uploads-updated'
const REMOTE_FILESYSTEM_UNSUPPORTED_ERROR = 'colink:filesystem.unsupported.v1'

type NavDirection = 'fwd' | 'back' | 'fade'

export function FilesPage() {
  const { t } = useTranslation()
  const { transfers, pickFiles, cancelTransfer } = useAppState()
  const { selectedDeviceId, selectedDevice } = useTargetDevices({
    autoSelectFirst: false,
  })
  const deviceOnline = Boolean(selectedDevice?.online)
  const [roots, setRoots] = useState<RemoteFilesystemRoot[]>([])
  const [entries, setEntries] = useState<RemoteFilesystemEntry[]>([])
  const [currentPath, setCurrentPath] = useState<string | null>(null)
  const [total, setTotal] = useState(0)
  const [hasMore, setHasMore] = useState(false)
  const [loading, setLoading] = useState(false)
  const [loadingMore, setLoadingMore] = useState(false)
  const [unsupported, setUnsupported] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [downloads, setDownloads] = useState<RemoteFilesystemDownload[]>([])
  const [uploads, setUploads] = useState<RemoteFilesystemUpload[]>([])
  const [navAnim, setNavAnim] = useState<{ key: number; dir: NavDirection }>({ key: 0, dir: 'fade' })
  const generationRef = useRef(0)
  const refreshedUploadSessionIds = useRef(new Set<string>())
  const selectedDeviceKey = deviceOnline && selectedDevice ? selectedDevice.deviceId : null

  const bumpNavAnim = useCallback((dir: NavDirection) => {
    setNavAnim((prev) => ({ key: prev.key + 1, dir }))
  }, [])

  const loadRoots = useCallback(async (dir: NavDirection = 'fade') => {
    if (!selectedDeviceId) {
      return
    }

    const generation = generationRef.current + 1
    generationRef.current = generation
    bumpNavAnim(dir)
    setLoading(true)
    setLoadingMore(false)
    setCurrentPath(null)
    setRoots([])
    setEntries([])
    setTotal(0)
    setHasMore(false)
    setUnsupported(false)
    setError(null)

    try {
      const result = await listRemoteFilesystemRoots(selectedDeviceId)
      if (generationRef.current !== generation) {
        return
      }
      setRoots(result.roots)
    } catch (requestError) {
      if (generationRef.current === generation) {
        if (isRemoteFilesystemUnsupportedError(requestError)) {
          setUnsupported(true)
          setError(null)
        } else {
          setError(remoteFilesystemErrorMessage(requestError, t))
        }
      }
    } finally {
      if (generationRef.current === generation) {
        setLoading(false)
      }
    }
  }, [bumpNavAnim, selectedDeviceId, t])

  const loadDirectory = useCallback(async (path: string, append = false, dir: NavDirection = 'fade') => {
    if (!selectedDeviceId) {
      return
    }

    const offset = append ? entries.length : 0
    const generation = append ? generationRef.current : generationRef.current + 1
    if (!append) {
      generationRef.current = generation
      bumpNavAnim(dir)
      setLoading(true)
      setLoadingMore(false)
      setCurrentPath(path)
      setEntries([])
      setTotal(0)
      setHasMore(false)
      setUnsupported(false)
      setError(null)
    } else {
      setLoadingMore(true)
      setError(null)
    }

    try {
      const result = await listRemoteFilesystem(selectedDeviceId, path, offset)
      if (generationRef.current !== generation) {
        return
      }
      setCurrentPath(result.path)
      setEntries((current) => (append ? [...current, ...result.entries] : result.entries))
      setTotal(result.total)
      setHasMore(result.hasMore)
      setUnsupported(false)
      setError(null)
    } catch (requestError) {
      if (generationRef.current === generation) {
        if (isRemoteFilesystemUnsupportedError(requestError)) {
          setUnsupported(true)
          setError(null)
        } else {
          setError(remoteFilesystemErrorMessage(requestError, t))
        }
      }
    } finally {
      if (generationRef.current === generation) {
        if (append) {
          setLoadingMore(false)
        } else {
          setLoading(false)
        }
      }
    }
  }, [bumpNavAnim, entries.length, selectedDeviceId, t])

  const refresh = useCallback(() => {
    if (currentPath) {
      void loadDirectory(currentPath, false, 'fade')
    } else {
      void loadRoots('fade')
    }
  }, [currentPath, loadDirectory, loadRoots])

  useEffect(() => {
    generationRef.current += 1
    if (!selectedDeviceKey) {
      let disposed = false
      void Promise.resolve().then(() => {
        if (disposed) return
        setRoots([])
        setEntries([])
        setCurrentPath(null)
        setTotal(0)
        setHasMore(false)
        setUnsupported(false)
        setError(null)
        setLoading(false)
        setLoadingMore(false)
      })
      return () => {
        disposed = true
      }
    }
    void Promise.resolve().then(() => loadRoots('fade'))
  }, [loadRoots, selectedDeviceKey])

  useEffect(() => {
    let disposed = false
    let unlistenDownloads: (() => void) | null = null
    let unlistenUploads: (() => void) | null = null

    void (async () => {
      try {
        const [initialDownloads, initialUploads] = await Promise.all([
          listRemoteFilesystemDownloads(),
          listRemoteFilesystemUploads(),
        ])
        if (!disposed) {
          setDownloads(initialDownloads)
          setUploads(initialUploads)
        }
        unlistenDownloads = await listen<RemoteFilesystemDownload[]>(
          REMOTE_FILESYSTEM_DOWNLOADS_UPDATED_EVENT,
          (event) => {
            if (!disposed) {
              setDownloads(event.payload)
            }
          },
        )
        unlistenUploads = await listen<RemoteFilesystemUpload[]>(
          REMOTE_FILESYSTEM_UPLOADS_UPDATED_EVENT,
          (event) => {
            if (!disposed) {
              setUploads(event.payload)
            }
          },
        )
      } catch {
        // Desktop runtime only.
      }
    })()

    return () => {
      disposed = true
      unlistenDownloads?.()
      unlistenUploads?.()
    }
  }, [])

  const downloadsByPath = useMemo(() => {
    const result = new Map<string, RemoteFilesystemDownload>()
    for (const download of downloads) {
      if (download.deviceId !== selectedDeviceId) {
        continue
      }
      const previous = result.get(download.remotePath)
      if (!previous || previous.requestedAt < download.requestedAt) {
        result.set(download.remotePath, download)
      }
    }
    return result
  }, [downloads, selectedDeviceId])

  const uploadsByPath = useMemo(() => {
    const result = new Map<string, RemoteFilesystemUpload>()
    for (const upload of uploads) {
      if (upload.deviceId !== selectedDeviceId) {
        continue
      }
      const previous = result.get(upload.remotePath)
      if (!previous || previous.requestedAt < upload.requestedAt) {
        result.set(upload.remotePath, upload)
      }
    }
    return result
  }, [selectedDeviceId, uploads])

  useEffect(() => {
    if (!currentPath) {
      return
    }
    for (const upload of uploadsByPath.values()) {
      if (remoteParent(upload.remotePath) !== currentPath || !upload.sessionId) {
        continue
      }
      const transfer = transfers.find((item) => item.fileId === upload.sessionId)
      if (transfer?.status === 'completed' && !refreshedUploadSessionIds.current.has(upload.sessionId)) {
        refreshedUploadSessionIds.current.add(upload.sessionId)
        refresh()
      }
    }
  }, [currentPath, refresh, transfers, uploadsByPath])

  async function requestDownload(entry: RemoteFilesystemEntry) {
    if (!selectedDeviceId || !currentPath) {
      return
    }
    try {
      const download = await downloadRemoteFilesystemFile(selectedDeviceId, remoteChild(currentPath, entry.name))
      setDownloads((current) => mergeDownload(current, download))
    } catch (requestError) {
      setError(remoteFilesystemErrorMessage(requestError, t))
    }
  }

  const requestUpload = useCallback(async () => {
    if (!selectedDeviceId || !currentPath) return
    try {
      const paths = await pickFiles(true)
      for (const sourcePath of paths) {
        const name = sourcePath.split(/[\\/]/).filter(Boolean).at(-1)
        if (name) {
          const upload = await uploadRemoteFilesystemFile(selectedDeviceId, remoteChild(currentPath, name), sourcePath)
          setUploads((current) => mergeUpload(current, upload))
        }
      }
    } catch (requestError) {
      setError(remoteFilesystemErrorMessage(requestError, t))
    }
  }, [currentPath, pickFiles, selectedDeviceId, t])

  const requestFolderUpload = useCallback(async () => {
    if (!selectedDeviceId || !currentPath) return
    try {
      const paths = await pickFolders(true)
      for (const sourcePath of paths) {
        const name = sourcePath.split(/[\\/]/).filter(Boolean).at(-1)
        if (name) {
          const upload = await uploadRemoteFilesystemFile(selectedDeviceId, remoteChild(currentPath, name), sourcePath)
          setUploads((current) => mergeUpload(current, upload))
        }
      }
    } catch (requestError) {
      setError(remoteFilesystemErrorMessage(requestError, t))
    }
  }, [currentPath, selectedDeviceId, t])

  const requestUploadCancel = useCallback((fileId: string) => {
    void cancelTransfer(fileId).catch((requestError) => {
      setError(remoteFilesystemErrorMessage(requestError, t))
    })
  }, [cancelTransfer, t])

  const activeRoot = useMemo(() => {
    if (!currentPath) return null
    return roots.find((root) => {
      const normRoot = root.path.replace(/[\\/]+$/, '').toLowerCase()
      const normCurrent = currentPath.replace(/[\\/]+$/, '').toLowerCase()
      if (!normRoot) return root.path === '/' && currentPath.startsWith('/')
      return normCurrent === normRoot || normCurrent.startsWith(`${normRoot}/`) || normCurrent.startsWith(`${normRoot}\\`)
    }) ?? null
  }, [currentPath, roots])

  const breadcrumbs = useMemo(() => {
    if (!currentPath) return []
    const items = remoteBreadcrumbs(currentPath)
    if (items.length > 0 && activeRoot?.label) {
      return [{ ...items[0], label: activeRoot.label }, ...items.slice(1)]
    }
    return items
  }, [activeRoot, currentPath])

  function navigateUp() {
    const parent = currentPath ? remoteParent(currentPath) : null
    if (parent) {
      void loadDirectory(parent, false, 'back')
    } else {
      void loadRoots('back')
    }
  }

  function navigateBreadcrumb(targetPath: string, index: number) {
    const currentDepth = breadcrumbs.length - 1
    const dir: NavDirection = index > currentDepth ? 'fwd' : index < currentDepth ? 'back' : 'fade'
    void loadDirectory(targetPath, false, dir)
  }

  const navAnimClass =
    navAnim.dir === 'fwd'
      ? 'animate-slide-in-right'
      : navAnim.dir === 'back'
        ? 'animate-slide-in-left'
        : 'animate-fade-in'

  if (!selectedDevice) {
    return (
      <div className="flex h-full min-h-0 flex-col px-6 py-5">
        <EmptyNotice
          description={t('files.selectDeviceDescription')}
          title={t('files.selectDevice')}
        />
      </div>
    )
  }

  if (!deviceOnline) {
    return (
      <div className="flex h-full min-h-0 flex-col px-6 py-5">
        <EmptyNotice
          description={t('devices.offlineUnavailable')}
          title={t('devices.offline')}
        />
      </div>
    )
  }

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      {/* Toolbar (.fbar) */}
      <div className="flex shrink-0 items-center gap-1.5 pb-2 pl-[17px] pr-4 pt-2.5">
        <button
          aria-label={t('files.up')}
          className="grid h-[30px] w-[30px] shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94] disabled:pointer-events-none disabled:opacity-45"
          disabled={!currentPath || loading || loadingMore || unsupported}
          onClick={navigateUp}
          title={t('files.up')}
          type="button"
        >
          <CornerLeftUp className="h-4 w-4" strokeWidth={1.6} />
        </button>

        <nav
          aria-label={t('files.currentFolder')}
          className="flex min-w-0 flex-1 items-center gap-0.5 overflow-x-auto whitespace-nowrap"
        >
          <button
            className={cn(
              'rounded-[5px] px-1.5 py-[3px] text-[13.5px] transition-colors hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]',
              currentPath === null ? 'font-semibold text-[hsl(var(--text))]' : 'text-[hsl(var(--text-secondary))]',
            )}
            onClick={() => void loadRoots('back')}
            type="button"
          >
            {t('files.rootsTitle')}
          </button>

          {breadcrumbs.map((item, index) => (
            <span className="inline-flex min-w-0 items-center gap-0.5" key={item.path}>
              <span className="text-[hsl(var(--muted))]">/</span>
              <button
                className={cn(
                  'truncate rounded-[5px] px-1.5 py-[3px] text-[13.5px] transition-colors hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]',
                  index === breadcrumbs.length - 1
                    ? 'font-semibold text-[hsl(var(--text))]'
                    : 'text-[hsl(var(--text-secondary))]',
                )}
                onClick={() => navigateBreadcrumb(item.path, index)}
                title={item.path}
                type="button"
              >
                {item.label}
              </button>
            </span>
          ))}
        </nav>

        {activeRoot && hasByteCount(activeRoot.totalBytes) && hasByteCount(activeRoot.freeBytes) && (
          <span className="mr-1.5 shrink-0 whitespace-nowrap text-[12px] text-[hsl(var(--muted))]">
            {t('files.storageAvailable', {
              free: formatBytes(activeRoot.freeBytes),
              total: formatBytes(activeRoot.totalBytes),
            })}
          </span>
        )}

        <Button
          disabled={!selectedDevice || !deviceOnline || !currentPath || loading || loadingMore || unsupported}
          onClick={() => void requestUpload()}
          size="sm"
          title={t('files.upload')}
          variant="secondary"
        >
          <Upload className="h-3.5 w-3.5" strokeWidth={1.7} />
          <span>{t('files.upload')}</span>
        </Button>

        <button
          aria-label={t('files.uploadFolder')}
          className="grid h-[30px] w-[30px] shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94] disabled:pointer-events-none disabled:opacity-45"
          disabled={!selectedDevice || !deviceOnline || !currentPath || loading || loadingMore || unsupported}
          onClick={() => void requestFolderUpload()}
          title={t('files.uploadFolder')}
          type="button"
        >
          <FolderUp className="h-4 w-4" strokeWidth={1.6} />
        </button>

        <button
          aria-label={t('common.refresh')}
          className="grid h-[30px] w-[30px] shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94] disabled:pointer-events-none disabled:opacity-45"
          disabled={!selectedDevice || !deviceOnline || loading || loadingMore || unsupported}
          onClick={refresh}
          title={t('common.refresh')}
          type="button"
        >
          <RefreshCw className={cn('h-4 w-4', (loading || loadingMore) && 'animate-spin')} strokeWidth={1.6} />
        </button>
      </div>

      {/* Main content area (.ftable) */}
      <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-4">
        {error && (
          <div className="mb-3 flex items-center gap-3 rounded-[8px] border border-[hsl(var(--danger)/0.22)] bg-[hsl(var(--danger)/0.08)] px-3 py-2.5">
            <AlertCircle className="h-4 w-4 shrink-0 text-[hsl(var(--danger))]" />
            <div className="min-w-0 flex-1">
              <b className="block text-[13px] font-medium text-[hsl(var(--text))]">{t('files.errorTitle')}</b>
              <span className="block break-words text-[12px] text-[hsl(var(--text-secondary))]">{error}</span>
            </div>
            <Button onClick={refresh} size="sm" variant="secondary">
              {t('files.retry')}
            </Button>
          </div>
        )}

        {loading ? (
          <div className="flex min-h-[240px] items-center justify-center">
            <LoaderCircle className="h-5 w-5 animate-spin text-[hsl(var(--muted))]" />
          </div>
        ) : unsupported ? (
          <div className="px-2 pt-3">
            <EmptyNotice
              description={t('files.unsupportedDescription')}
              title={t('files.unsupportedTitle')}
            />
          </div>
        ) : currentPath === null ? (
          <div className={navAnimClass} key={`roots:${navAnim.key}`}>
            <RootsView
              onOpen={(path) => void loadDirectory(path, false, 'fwd')}
              roots={roots}
            />
          </div>
        ) : (
          <DirectoryView
            animClass={navAnimClass}
            animKey={navAnim.key}
            currentPath={currentPath}
            downloadsByPath={downloadsByPath}
            entries={entries}
            hasMore={hasMore}
            loadingMore={loadingMore}
            onCancelUpload={requestUploadCancel}
            onDownload={requestDownload}
            onLoadMore={() => void loadDirectory(currentPath, true, 'fade')}
            onOpenDirectory={(entry) => void loadDirectory(remoteChild(currentPath, entry.name), false, 'fwd')}
            total={total}
            transfers={transfers}
            uploadsByPath={uploadsByPath}
          />
        )}
      </div>
    </div>
  )
}

function EmptyNotice({ title, description }: { title: string; description?: string }) {
  return (
    <div className="max-w-[440px] pt-1.5 select-none">
      <b className="block text-[14px] font-semibold text-[hsl(var(--text))]">{title}</b>
      {description && (
        <p className="mt-0.5 text-[13.5px] text-[hsl(var(--muted))]">{description}</p>
      )}
    </div>
  )
}

function RootsView({ roots, onOpen }: { roots: RemoteFilesystemRoot[]; onOpen: (path: string) => void }) {
  const { t } = useTranslation()
  if (roots.length === 0) {
    return (
      <div className="px-2 pt-3">
        <EmptyNotice title={t('files.locationsEmpty')} />
      </div>
    )
  }

  return (
    <div className="grid grid-cols-1 gap-2.5 px-2 pt-1 md:grid-cols-2 xl:grid-cols-3">
      {roots.map((root) => (
        <button
          className="flex items-start gap-3 rounded-[10px] border border-[hsl(var(--border))] px-4 py-3.5 text-left transition-colors duration-150 hover:bg-[hsl(var(--hover-2))]"
          key={root.path}
          onClick={() => onOpen(root.path)}
          type="button"
        >
          <HardDrive className="mt-0.5 h-4 w-4 shrink-0 text-[hsl(var(--muted))]" strokeWidth={1.6} />
          <div className="min-w-0 flex-1">
            <div className="truncate text-[13.5px] font-medium text-[hsl(var(--text))]">
              {root.label || root.path}
            </div>
            <div className="mt-0.5 truncate font-mono text-[12px] text-[hsl(var(--muted))]">
              {root.path}
            </div>
            {hasByteCount(root.totalBytes) && hasByteCount(root.freeBytes) && (
              <div className="mt-1.5 text-[12px] text-[hsl(var(--text-secondary))]">
                {t('files.storageAvailable', {
                  free: formatBytes(root.freeBytes),
                  total: formatBytes(root.totalBytes),
                })}
              </div>
            )}
          </div>
        </button>
      ))}
    </div>
  )
}

interface DirectoryViewProps {
  animClass: string
  animKey: number
  currentPath: string
  downloadsByPath: Map<string, RemoteFilesystemDownload>
  uploadsByPath: Map<string, RemoteFilesystemUpload>
  entries: RemoteFilesystemEntry[]
  hasMore: boolean
  loadingMore: boolean
  onDownload: (entry: RemoteFilesystemEntry) => Promise<void>
  onLoadMore: () => void
  onOpenDirectory: (entry: RemoteFilesystemEntry) => void
  onCancelUpload: (fileId: string) => void
  total: number
  transfers: ReturnType<typeof useAppState>['transfers']
}

function DirectoryView({
  animClass,
  animKey,
  currentPath,
  downloadsByPath,
  uploadsByPath,
  entries,
  hasMore,
  loadingMore,
  onDownload,
  onLoadMore,
  onOpenDirectory,
  onCancelUpload,
  total,
  transfers,
}: DirectoryViewProps) {
  const { t } = useTranslation()
  const [selectedKey, setSelectedKey] = useState<string | null>(null)
  const [prevPath, setPrevPath] = useState(currentPath)
  const listRef = useRef<HTMLDivElement>(null)

  if (currentPath !== prevPath) {
    setPrevPath(currentPath)
    setSelectedKey(null)
  }

  const pendingUploads = [...uploadsByPath.values()].filter(
    (upload) =>
      remoteParent(upload.remotePath) === currentPath
      && !entries.some((entry) => remoteChild(currentPath, entry.name) === upload.remotePath)
      && uploadTransferStatus(upload, transfers) !== 'completed',
  )

  if (entries.length === 0 && pendingUploads.length === 0) {
    return (
      <div className={cn('px-2 pt-3', animClass)} key={`empty:${animKey}`}>
        <EmptyNotice title={t('files.directoryEmpty')} />
      </div>
    )
  }

  const allRowKeys = [
    ...entries.map((entry) => `${entry.kind}:${entry.name}`),
    ...pendingUploads.map((upload) => `upload:${upload.requestId}`),
  ]
  const selectedIndex = selectedKey ? allRowKeys.indexOf(selectedKey) : -1
  const activeTabIndex = selectedIndex >= 0 ? selectedIndex : 0

  function moveSelection(currentIndex: number, delta: -1 | 1) {
    const nextIndex = currentIndex + delta
    if (nextIndex < 0 || nextIndex >= allRowKeys.length) {
      return
    }
    setSelectedKey(allRowKeys[nextIndex])
    const options = listRef.current?.querySelectorAll<HTMLElement>('[role="option"]')
    options?.[nextIndex]?.focus()
  }

  return (
    <div>
      {/* Sticky table header (.fhead.fgrid) */}
      <div className="colink-fgrid sticky top-0 z-[1] h-[30px] bg-[hsl(var(--panel))] pl-2 pr-1 text-[12px] text-[hsl(var(--muted))]">
        <span />
        <span>{t('files.columns.name')}</span>
        <span>{t('files.columns.modified')}</span>
        <span className="pr-2.5 text-right">{t('files.columns.size')}</span>
        <span className="pr-1.5 text-right">{t('files.columns.actions')}</span>
      </div>

      {/* Rows */}
      <div
        aria-label={t('tabs.files')}
        className={animClass}
        key={`rows:${animKey}`}
        ref={listRef}
        role="listbox"
      >
        {entries.map((entry, index) => {
          const path = remoteChild(currentPath, entry.name)
          const upload = uploadsByPath.get(path)
          const rowKey = `${entry.kind}:${entry.name}`
          return (
            <FileEntryRow
              download={downloadsByPath.get(path)}
              entry={entry}
              key={rowKey}
              onCancelUpload={onCancelUpload}
              onDownload={() => void onDownload(entry)}
              onMoveSelection={(delta) => moveSelection(index, delta)}
              onOpenDirectory={() => onOpenDirectory(entry)}
              onSelect={() => setSelectedKey(rowKey)}
              selected={selectedKey === rowKey}
              tabIndex={activeTabIndex === index ? 0 : -1}
              transfers={transfers}
              upload={uploadTransferStatus(upload, transfers) === 'completed' ? undefined : upload}
            />
          )
        })}
        {pendingUploads.map((upload, offset) => {
          const index = entries.length + offset
          const rowKey = `upload:${upload.requestId}`
          return (
            <FileEntryRow
              download={undefined}
              entry={remoteUploadEntry(upload)}
              key={rowKey}
              onCancelUpload={onCancelUpload}
              onDownload={() => undefined}
              onMoveSelection={(delta) => moveSelection(index, delta)}
              onOpenDirectory={() => undefined}
              onSelect={() => setSelectedKey(rowKey)}
              selected={selectedKey === rowKey}
              tabIndex={activeTabIndex === index ? 0 : -1}
              transfers={transfers}
              upload={upload}
            />
          )
        })}
      </div>

      <div className="mt-3 flex items-center justify-between px-2 pb-1 text-[12px] text-[hsl(var(--muted))]">
        <span>{t('files.itemCount', { count: total })}</span>
        {hasMore && (
          <Button disabled={loadingMore} onClick={onLoadMore} size="sm" variant="secondary">
            {loadingMore && <LoaderCircle className="h-3.5 w-3.5 animate-spin" />}
            {t('files.loadMore')}
          </Button>
        )}
      </div>
    </div>
  )
}

function FileEntryRow({
  download,
  entry,
  onCancelUpload,
  onDownload,
  onMoveSelection,
  onOpenDirectory,
  onSelect,
  selected,
  tabIndex,
  transfers,
  upload,
}: {
  download: RemoteFilesystemDownload | undefined
  entry: RemoteFilesystemEntry
  onCancelUpload: (fileId: string) => void
  onDownload: () => void
  onMoveSelection: (delta: -1 | 1) => void
  onOpenDirectory: () => void
  onSelect: () => void
  selected: boolean
  tabIndex: number
  transfers: ReturnType<typeof useAppState>['transfers']
  upload: RemoteFilesystemUpload | undefined
}) {
  const { t } = useTranslation()
  const isDirectory = entry.kind === 'directory'
  const sessionId = download?.sessionId
  const transfer = sessionId ? transfers.find((item) => item.fileId === sessionId) : undefined
  const hasDownloadError = Boolean(download?.error)
  const failed = hasDownloadError || ['failed', 'partial', 'rejected', 'cancelled'].includes(transfer?.status ?? '')
  const completed = transfer?.status === 'completed'
  const terminal = completed || ['partial', 'unconfirmed'].includes(transfer?.status ?? '')
  const waitingForOffer = Boolean(download) && !sessionId && !hasDownloadError
  const waitingForApproval = Boolean(sessionId) && !transfer && !hasDownloadError
  const active = Boolean(transfer) && !failed && !terminal

  const uploadSessionId = upload?.sessionId
  const uploadTransfer = uploadSessionId ? transfers.find((item) => item.fileId === uploadSessionId) : undefined
  const uploadStatus = uploadTransfer?.status
  const uploadFailed = Boolean(upload?.error) || ['failed', 'partial', 'rejected', 'cancelled'].includes(uploadStatus ?? '')
  const uploadCompleted = uploadStatus === 'completed'
  const uploadTerminal = uploadCompleted || ['partial', 'unconfirmed'].includes(uploadStatus ?? '')
  const uploadWaitingForOffer = Boolean(upload) && !uploadSessionId && !upload?.error
  const uploadWaitingForApproval = Boolean(uploadSessionId) && !uploadTransfer && !upload?.error
  const uploadActive = Boolean(uploadTransfer) && !uploadFailed && !uploadTerminal
  const uploadCancellable = uploadStatus === 'offered' || uploadStatus === 'accepted' || uploadStatus === 'sending'
  const uploadProgress = uploadTransfer && uploadTransfer.fileSize > 0
    ? Math.min(1, Math.max(0, uploadTransfer.transferredBytes / uploadTransfer.fileSize))
    : 0
  const downloadProgress = transfer && transfer.fileSize > 0
    ? Math.min(1, Math.max(0, transfer.transferredBytes / transfer.fileSize))
    : 0

  const status = upload
    ? remoteUploadStatus(upload, uploadStatus, uploadTransfer?.transferredBytes, uploadTransfer?.fileSize, t)
    : downloadStatus(download, transfer?.status, t)
  const statusError = upload ? upload.error : download?.error
  const statusFailed = upload ? uploadFailed : failed
  const showInlineProgress = upload
    ? (uploadActive || uploadWaitingForOffer || uploadWaitingForApproval)
    : (active || waitingForOffer || waitingForApproval)
  const inlineProgress = upload ? uploadProgress : downloadProgress
  const inlineActive = upload ? uploadActive : active

  return (
    <div
      aria-selected={selected}
      className={cn(
        'colink-fgrid group/frow min-h-[38px] select-none rounded-[6px] py-0.5 pl-2 pr-1 transition-colors duration-100 focus-visible:outline-none',
        selected
          ? 'bg-[hsl(var(--selected))]'
          : 'hover:bg-[hsl(var(--hover-2))] focus-visible:bg-[hsl(var(--hover-2))]',
      )}
      onClick={onSelect}
      onDoubleClick={isDirectory ? onOpenDirectory : undefined}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) {
          return
        }
        if (event.key === 'ArrowDown') {
          event.preventDefault()
          onMoveSelection(1)
        } else if (event.key === 'ArrowUp') {
          event.preventDefault()
          onMoveSelection(-1)
        } else if (event.key === 'Enter') {
          if (isDirectory) {
            onOpenDirectory()
          }
        } else if (event.key === ' ') {
          event.preventDefault()
          onSelect()
        }
      }}
      role="option"
      tabIndex={tabIndex}
    >
      <span className="text-[hsl(var(--muted))]">
        <EntryIcon entry={entry} />
      </span>

      <div className="flex min-w-0 items-center gap-1.5 pr-3">
        <span
          className={cn(
            'truncate text-[13.5px] text-[hsl(var(--text))]',
            isDirectory && 'font-medium',
          )}
          title={entry.name}
        >
          {entry.name}
        </span>
        {entry.readonly && (
          <LockKeyhole aria-label={t('files.readonly')} className="h-3 w-3 shrink-0 text-[hsl(var(--muted))]" />
        )}
        {entry.hidden && (
          <EyeOff aria-label={t('files.hidden')} className="h-3 w-3 shrink-0 text-[hsl(var(--muted))]" />
        )}
        {status && statusFailed && (
          <span
            className="truncate text-[11.5px] text-[hsl(var(--danger))]"
            title={statusError ? remoteFilesystemErrorMessage(statusError, t) : undefined}
          >
            {status}
          </span>
        )}
      </div>

      <span className="truncate text-[12.5px] tabular-nums text-[hsl(var(--muted))]">
        {entry.modified ? formatTimestamp(entry.modified) : '—'}
      </span>

      <div className="pr-2.5 text-right">
        {showInlineProgress ? (
          <div className="flex flex-col items-end gap-[3px]" title={status || undefined}>
            <div className="h-[3px] w-[88px] overflow-hidden rounded-[2px] bg-[hsl(var(--border))]">
              <div
                className="h-full rounded-[2px] bg-[hsl(var(--success))] transition-[width] duration-[250ms] ease-linear"
                style={{ width: `${inlineActive ? Math.max(4, inlineProgress * 100) : 0}%` }}
              />
            </div>
            {status && (
              <span className="max-w-full truncate text-[11.5px] text-[hsl(var(--muted))]">
                {status}
              </span>
            )}
          </div>
        ) : (
          <span className="text-[12.5px] tabular-nums text-[hsl(var(--muted))]">
            {hasByteCount(entry.size) ? formatBytes(entry.size) : '—'}
          </span>
        )}
      </div>

      <div
        className="flex justify-end gap-0.5"
        onClick={(event) => event.stopPropagation()}
        onDoubleClick={(event) => event.stopPropagation()}
      >
        {upload ? (
          <>
            {(uploadActive || uploadWaitingForOffer || uploadWaitingForApproval) && !uploadCancellable && (
              <span className="grid h-7 w-7 place-items-center text-[hsl(var(--muted))]" title={status || undefined}>
                <LoaderCircle className="h-3.5 w-3.5 animate-spin" />
              </span>
            )}
            {uploadCancellable && uploadTransfer && (
              <ActionButton icon={X} label={t('transfers.cancelTitle')} onClick={() => onCancelUpload(uploadTransfer.fileId)} />
            )}
          </>
        ) : completed && transfer ? (
          <>
            <ActionButton
              className={cn('opacity-0 focus-visible:opacity-100 group-hover/frow:opacity-100', selected && 'opacity-100')}
              icon={ExternalLink}
              label={t('files.open')}
              onClick={() => void openReceivedFile(transfer.fileId)}
            />
            <ActionButton
              className={cn('opacity-0 focus-visible:opacity-100 group-hover/frow:opacity-100', selected && 'opacity-100')}
              icon={FolderOpen}
              label={t('files.showInFolder')}
              onClick={() => void revealReceivedFile(transfer.fileId)}
            />
          </>
        ) : active || waitingForOffer || waitingForApproval ? (
          <span className="grid h-7 w-7 place-items-center text-[hsl(var(--muted))]" title={status || undefined}>
            <LoaderCircle className="h-3.5 w-3.5 animate-spin" />
          </span>
        ) : (
          <ActionButton
            className={cn('opacity-0 focus-visible:opacity-100 group-hover/frow:opacity-100', selected && 'opacity-100')}
            icon={Download}
            label={t('files.download')}
            onClick={onDownload}
          />
        )}
      </div>
    </div>
  )
}

function ActionButton({
  className,
  icon: Icon,
  label,
  onClick,
}: {
  className?: string
  icon: LucideIcon
  label: string
  onClick: () => void
}) {
  return (
    <button
      aria-label={label}
      className={cn(
        'grid h-7 w-7 shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[opacity,background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94]',
        className,
      )}
      onClick={onClick}
      title={label}
      type="button"
    >
      <Icon className="h-3.5 w-3.5" strokeWidth={1.6} />
    </button>
  )
}

function EntryIcon({ entry }: { entry: RemoteFilesystemEntry }) {
  const className = 'h-4 w-4'
  if (entry.kind === 'directory') return <Folder className={className} strokeWidth={1.6} />
  const extension = entry.name.split('.').pop()?.toLowerCase() ?? ''
  if (['jpg', 'jpeg', 'png', 'webp', 'gif', 'bmp', 'svg'].includes(extension)) return <FileImage className={className} strokeWidth={1.6} />
  if (['mp4', 'mkv', 'avi', 'mov', 'webm', 'flv', '3gp'].includes(extension)) return <FileVideo className={className} strokeWidth={1.6} />
  if (['mp3', 'wav', 'ogg', 'flac', 'm4a', 'aac', 'wma'].includes(extension)) return <FileAudio className={className} strokeWidth={1.6} />
  if (['zip', 'rar', '7z', 'tar', 'gz', 'bz2'].includes(extension)) return <Archive className={className} strokeWidth={1.6} />
  if (['kt', 'java', 'py', 'js', 'ts', 'tsx', 'html', 'css', 'json', 'xml', 'cpp', 'c', 'sh', 'bat'].includes(extension)) return <FileCode2 className={className} strokeWidth={1.6} />
  if (['pdf', 'doc', 'docx', 'txt', 'rtf', 'odt', 'xls', 'xlsx', 'csv', 'ods', 'ppt', 'pptx', 'odp'].includes(extension)) return <FileText className={className} strokeWidth={1.6} />
  return <File className={className} strokeWidth={1.6} />
}

function downloadStatus(
  download: RemoteFilesystemDownload | undefined,
  transferStatus: string | undefined,
  t: TFunction,
) {
  if (!download) return null
  if (download.error) return t('transfers.status.failed')
  if (!download.sessionId) return t('files.waitingForOffer')
  if (!transferStatus) return t('files.waitingForApproval')
  return t(`transfers.status.${transferStatus}`, { defaultValue: transferStatus })
}

function remoteUploadStatus(
  upload: RemoteFilesystemUpload,
  status: string | undefined,
  transferredBytes: number | undefined,
  fileSize: number | undefined,
  t: TFunction,
) {
  if (upload.error) return t('transfers.status.failed')
  if (!upload.sessionId) return t('files.waitingForOffer')
  if (!status) return t('files.waitingForApproval')
  if (status === 'sending') {
    return `${t('transfers.status.sending')} ${formatBytes(transferredBytes ?? 0)} / ${formatBytes(fileSize ?? 0)}`
  }
  if (status === 'accepted') return t('transfers.status.offered')
  return t(`transfers.status.${status}`, { defaultValue: status })
}

function uploadTransferStatus(
  upload: RemoteFilesystemUpload | undefined,
  transfers: ReturnType<typeof useAppState>['transfers'],
) {
  if (!upload || upload.error || !upload.sessionId) return null
  return transfers.find((item) => item.fileId === upload.sessionId)?.status
}

function remoteUploadEntry(upload: RemoteFilesystemUpload): RemoteFilesystemEntry {
  const name = upload.remotePath.split(/[\\/]/).filter(Boolean).at(-1) || upload.remotePath
  return {
    name,
    kind: 'file',
    readonly: false,
    hidden: false,
  }
}

function mergeDownload(current: RemoteFilesystemDownload[], next: RemoteFilesystemDownload) {
  const index = current.findIndex((item) => item.requestId === next.requestId)
  if (index < 0) return [next, ...current]
  const updated = [...current]
  updated[index] = next
  return updated
}

function mergeUpload(current: RemoteFilesystemUpload[], next: RemoteFilesystemUpload) {
  const index = current.findIndex((item) => item.requestId === next.requestId)
  if (index < 0) return [next, ...current]
  const updated = [...current]
  updated[index] = next
  return updated
}

function isRemoteFilesystemUnsupportedError(error: unknown) {
  return readErrorMessage(error) === REMOTE_FILESYSTEM_UNSUPPORTED_ERROR
}

function remoteFilesystemErrorMessage(error: unknown, t: TFunction) {
  const message = readErrorMessage(error)
  const match = /^colink:fs\.([a-z_]+)\.v1$/.exec(message)
  if (!match) {
    return t('files.errors.generic')
  }
  return t(`files.errors.${match[1]}`, { defaultValue: t('files.errors.generic') })
}

function hasByteCount(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0
}

function remoteChild(parent: string, name: string) {
  const separator = parent.includes('\\') && !parent.includes('/') ? '\\' : '/'
  return `${parent.replace(/[\\/]+$/, '')}${separator}${name}`
}

function remoteParent(path: string) {
  const trimmed = path.replace(/[\\/]+$/, '')
  if (!trimmed) return null
  const index = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
  if (index === 0 && trimmed.startsWith('/')) return '/'
  if (index <= 0) return null
  if (index === 2 && trimmed[1] === ':') return `${trimmed.slice(0, 2)}\\`
  return trimmed.slice(0, index)
}

function remoteBreadcrumbs(path: string) {
  const windowsPath = path.includes('\\') && !path.includes('/')
  const separator = windowsPath ? '\\' : '/'
  const trimmed = path.replace(/[\\/]+$/, '')
  if (windowsPath) {
    const root = /^[A-Za-z]:/.exec(trimmed)?.[0] ?? ''
    const parts = trimmed.slice(root.length).split('\\').filter(Boolean)
    const breadcrumbs = root ? [{ label: root, path: `${root}\\` }] : []
    let current = root ? `${root}\\` : ''
    for (const part of parts) {
      current = current ? `${current.replace(/[\\/]+$/, '')}${separator}${part}` : part
      breadcrumbs.push({ label: part, path: current })
    }
    return breadcrumbs
  }

  const parts = trimmed.split('/').filter(Boolean)
  const breadcrumbs = [{ label: '/', path: '/' }]
  let current = ''
  for (const part of parts) {
    current = `${current}/${part}`
    breadcrumbs.push({ label: part, path: current })
  }
  return breadcrumbs
}
