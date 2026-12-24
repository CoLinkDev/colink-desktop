import { listen } from '@tauri-apps/api/event'
import { ArrowUp, FolderOpen, Paperclip } from 'lucide-react'
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { useTargetDevices } from '../components/device-sidebar'
import { FileOfferBubble, TransferBubbleCard } from '../components/transfer-bubble'
import { TransferDetailDialog } from '../components/transfer-detail-dialog'
import { useAppState } from '../hooks/use-app-state'
import { useToastOffset } from '../hooks/use-toast-offset'
import {
  openReceivedFile,
  pendingFileOffers,
  pickFolders,
  respondFileOffer,
  revealReceivedFile,
} from '../lib/api'
import { localizedErrorMessage } from '../lib/command-error'
import type {
  FileOfferRequest,
  FileTransferRecord,
  TextMessageRecord,
  TransferPreparingPayload,
} from '../lib/types'
import { cn, formatTimestamp } from '../lib/utils'

const TRANSFER_PREPARING_EVENT = 'transfer-preparing'
const EASE_OUT = 'cubic-bezier(.16,1,.3,1)'
const EASE_IO = 'cubic-bezier(.4,0,.2,1)'

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

interface PendingOffer {
  request: FileOfferRequest
  receivedAt: number
}

type TimelineItem =
  | { kind: 'message'; id: string; timestamp: number; direction: 'inbound' | 'outbound'; data: TextMessageRecord }
  | { kind: 'transfer'; id: string; timestamp: number; direction: 'inbound' | 'outbound'; data: FileTransferRecord }
  | { kind: 'offer'; id: string; timestamp: number; direction: 'inbound'; data: FileOfferRequest }

interface DisplayTimelineItem {
  item: TimelineItem
  showHeader: boolean
  isContinuation: boolean
  signature: string
}

function itemSignature(item: TimelineItem, showHeader: boolean): string {
  if (item.kind === 'message') {
    return `msg|${Boolean(item.data.deliveredAt)}|${showHeader}`
  }
  if (item.kind === 'transfer') {
    return `tr|${item.data.status}|${showHeader}`
  }
  return `offer|${item.data.sessionId}`
}

export function TransfersPage() {
  const { t, i18n } = useTranslation()
  const {
    devices,
    messages,
    transfers,
    transferSpeeds,
    settings,
    pickFiles,
    pickDownloadDirectory,
    sendText,
    sendFiles,
    cancelTransfer,
  } = useAppState()
  const { selectedDeviceId, selectedDevice } = useTargetDevices({
    autoSelectFirst: false,
  })
  const [text, setText] = useState('')
  const [submitting, setSubmitting] = useState(false)
  const [preparing, setPreparing] = useState<TransferPreparingPayload | null>(null)
  const [isDragging, setIsDragging] = useState(false)
  const [detailTransfer, setDetailTransfer] = useState<FileTransferRecord | null>(null)
  const [pendingOffers, setPendingOffers] = useState<PendingOffer[]>([])
  const [actingOfferId, setActingOfferId] = useState<string | null>(null)

  const timelineRef = useRef<HTMLDivElement>(null)
  const composerRef = useRef<HTMLDivElement>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  const selectedDeviceIdRef = useRef('')
  const atBottomRef = useRef(true)
  const prevSnapshotRef = useRef<{
    deviceId: string
    ids: Set<string>
    sigs: Map<string, string>
    heights: Map<string, number>
  }>({
    deviceId: '',
    ids: new Set(),
    sigs: new Map(),
    heights: new Map(),
  })

  useToastOffset(composerRef)

  const collapseOfferAndRemove = useCallback((sessionId: string) => {
    const node = timelineRef.current?.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(sessionId)}"]`) ?? null
    const remove = () => {
      setPendingOffers((current) => current.filter((item) => item.request.sessionId !== sessionId))
    }
    if (!node || prefersReducedMotion() || typeof node.animate !== 'function') {
      remove()
      return
    }
    const cs = window.getComputedStyle(node)
    node.style.overflow = 'hidden'
    node.style.pointerEvents = 'none'
    const anim = node.animate(
      [
        {
          height: `${node.offsetHeight}px`,
          opacity: 1,
          marginTop: cs.marginTop,
        },
        {
          height: '0px',
          opacity: 0,
          marginTop: '0px',
        },
      ],
      { duration: 240, easing: EASE_IO, fill: 'forwards' },
    )
    anim.onfinish = () => remove()
    anim.oncancel = () => remove()
  }, [])

  const sendPaths = useCallback(
    async (paths: string[]) => {
      if (!paths.length) return
      const currentDeviceId = selectedDeviceIdRef.current
      if (!currentDeviceId) {
        toast.error(t('transfers.errorSelectDevice'))
        return
      }
      setSubmitting(true)
      setPreparing(null)
      try {
        await sendFiles({ deviceId: currentDeviceId, paths })
      } catch (cause) {
        toast.error(localizedErrorMessage(cause, t('common.requestFailed')))
      } finally {
        setSubmitting(false)
        setPreparing(null)
      }
    },
    [sendFiles, t],
  )

  useEffect(() => {
    selectedDeviceIdRef.current = selectedDeviceId
  }, [selectedDeviceId])

  useEffect(() => {
    let disposed = false
    const unlisteners: Array<() => void> = []
    void (async () => {
      try {
        unlisteners.push(
          await listen<TransferPreparingPayload>(TRANSFER_PREPARING_EVENT, (event) => {
            if (!disposed) setPreparing(event.payload)
          }),
        )
        unlisteners.push(
          await listen<FileOfferRequest>('file-offer-requested', (event) => {
            if (disposed) return
            if (event.payload.purpose !== 'transfer') return
            setPendingOffers((current) =>
              current.some((item) => item.request.sessionId === event.payload.sessionId)
                ? current
                : [...current, { request: event.payload, receivedAt: Date.now() }],
            )
          }),
        )
        unlisteners.push(
          await listen<string>('file-offer-ended', (event) => {
            if (!disposed) collapseOfferAndRemove(event.payload)
          }),
        )
        const pending = await pendingFileOffers()
        if (!disposed) {
          setPendingOffers(
            pending
              .filter((request) => request.purpose === 'transfer')
              .map((request) => ({ request, receivedAt: Date.now() })),
          )
        }
      } catch {
        // Ignore browser-mode event failures. The desktop runtime provides these events.
      }
    })()
    return () => {
      disposed = true
      unlisteners.forEach((unlisten) => unlisten())
    }
  }, [collapseOfferAndRemove])

  useEffect(() => {
    let disposed = false
    const unlisteners: Array<() => void> = []
    void (async () => {
      try {
        const enter = await listen('tauri://drag-enter', () => {
          if (!disposed) setIsDragging(true)
        })
        const leave = await listen('tauri://drag-leave', () => {
          if (!disposed) setIsDragging(false)
        })
        const drop = await listen<{ paths: string[] }>('tauri://drag-drop', async (event) => {
          if (disposed) return
          setIsDragging(false)
          await sendPaths(event.payload.paths)
        })
        if (disposed) {
          enter()
          leave()
          drop()
        } else {
          unlisteners.push(enter, leave, drop)
        }
      } catch {
        // Ignore browser-mode event failures.
      }
    })()
    return () => {
      disposed = true
      unlisteners.forEach((unlisten) => unlisten())
    }
  }, [sendPaths])

  // Auto-resize composer textarea.
  useLayoutEffect(() => {
    const el = textareaRef.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 128)}px`
  }, [text])

  const timelineItems = useMemo<TimelineItem[]>(() => {
    const items: TimelineItem[] = [
      ...messages
        .filter((item) => item.deviceId === selectedDeviceId)
        .map((data) => ({
          kind: 'message' as const,
          id: data.messageId,
          timestamp: data.createdAt,
          direction: data.direction,
          data,
        })),
      ...transfers
        .filter((item) => item.deviceId === selectedDeviceId)
        .map((data) => ({
          kind: 'transfer' as const,
          id: data.fileId,
          timestamp: data.createdAt,
          direction: data.direction,
          data,
        })),
      ...pendingOffers
        .filter((item) => item.request.deviceId === selectedDeviceId)
        .map((item) => ({
          kind: 'offer' as const,
          id: item.request.sessionId,
          timestamp: item.receivedAt,
          direction: 'inbound' as const,
          data: item.request,
        })),
    ]
    return items.sort((left, right) => left.timestamp - right.timestamp || left.id.localeCompare(right.id))
  }, [messages, pendingOffers, selectedDeviceId, transfers])

  // Merge headers for consecutive plain items (messages & transfers) from the same sender.
  // Pending file offers never merge headers and reset the run.
  const displayItems = useMemo<DisplayTimelineItem[]>(() => {
    const result: DisplayTimelineItem[] = []
    let lastPlainSender: 'inbound' | 'outbound' | null = null
    for (const item of timelineItems) {
      const isPlain = item.kind !== 'offer'
      const showHeader = isPlain && lastPlainSender !== item.direction
      const isContinuation = isPlain && !showHeader
      lastPlainSender = isPlain ? item.direction : null
      result.push({
        item,
        showHeader,
        isContinuation,
        signature: itemSignature(item, showHeader),
      })
    }
    return result
  }, [timelineItems])

  // Timeline expand-in / height-transition animations and smart bottom auto-scroll.
  useLayoutEffect(() => {
    const scrollEl = timelineRef.current
    const prev = prevSnapshotRef.current
    const switchingDevice = prev.deviceId !== selectedDeviceId
    const reduced = prefersReducedMotion()

    if (switchingDevice) {
      if (scrollEl) {
        scrollEl.scrollTop = scrollEl.scrollHeight
      }
      atBottomRef.current = true
    } else if (!reduced && scrollEl) {
      for (const entry of displayItems) {
        const node = scrollEl.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(entry.item.id)}"]`)
        if (!node || typeof node.animate !== 'function') continue
        if (!prev.ids.has(entry.item.id)) {
          const targetHeight = node.offsetHeight
          node.style.overflow = 'hidden'
          const anim = node.animate(
            [
              { height: '0px', opacity: 0 },
              { height: `${targetHeight}px`, opacity: 1 },
            ],
            { duration: 320, easing: EASE_OUT },
          )
          anim.onfinish = anim.oncancel = () => {
            node.style.overflow = ''
          }
        } else {
          const prevSig = prev.sigs.get(entry.item.id)
          const prevHeight = prev.heights.get(entry.item.id)
          const nextHeight = node.offsetHeight
          if (prevSig && prevSig !== entry.signature && prevHeight !== undefined && Math.abs(prevHeight - nextHeight) > 1) {
            node.style.overflow = 'hidden'
            const anim = node.animate(
              [{ height: `${prevHeight}px` }, { height: `${nextHeight}px` }],
              { duration: 300, easing: EASE_OUT },
            )
            anim.onfinish = anim.oncancel = () => {
              node.style.overflow = ''
            }
          }
        }
      }
    }

    if (!switchingDevice && scrollEl && atBottomRef.current) {
      window.requestAnimationFrame(() => {
        scrollEl.scrollTo({ top: scrollEl.scrollHeight, behavior: reduced ? 'auto' : 'smooth' })
      })
    }

    const nextIds = new Set<string>()
    const nextSigs = new Map<string, string>()
    const nextHeights = new Map<string, number>()
    for (const entry of displayItems) {
      nextIds.add(entry.item.id)
      nextSigs.set(entry.item.id, entry.signature)
      const node = scrollEl?.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(entry.item.id)}"]`)
      if (node) {
        nextHeights.set(entry.item.id, node.offsetHeight)
      }
    }
    prevSnapshotRef.current = {
      deviceId: selectedDeviceId,
      ids: nextIds,
      sigs: nextSigs,
      heights: nextHeights,
    }
  }, [displayItems, selectedDeviceId])

  const submitLabel = submitting
    ? preparing
      ? t('transfers.hashingProgress', { current: preparing.current, total: preparing.total })
      : t('transfers.preparingSend')
    : t('transfers.selectBtn')

  const inputDisabled = submitting || !selectedDeviceId || !selectedDevice?.online
  const composerPlaceholder = selectedDevice
    ? selectedDevice.online
      ? t('transfers.inputPlaceholder', { name: selectedDevice.name })
      : t('transfers.inputOffline')
    : t('messages.errorSelectDevice')

  async function handlePickFiles() {
    try {
      const paths = await pickFiles(true)
      await sendPaths(paths)
    } catch (cause) {
      toast.error(localizedErrorMessage(cause, t('common.requestFailed')))
    }
  }

  async function handlePickFolders() {
    try {
      const paths = await pickFolders(true)
      await sendPaths(paths)
    } catch (cause) {
      toast.error(localizedErrorMessage(cause, t('common.requestFailed')))
    }
  }

  async function handleSendText() {
    if (!selectedDeviceId) {
      toast.error(t('messages.errorSelectDevice'))
      return
    }
    const value = text.trim()
    if (!value) {
      toast.error(t('messages.errorEmptyText'))
      return
    }
    setSubmitting(true)
    try {
      await sendText({ deviceId: selectedDeviceId, text: value })
      setText('')
    } catch (cause) {
      toast.error(localizedErrorMessage(cause, t('common.requestFailed')))
    } finally {
      setSubmitting(false)
    }
  }

  function handleTextKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault()
      void handleSendText()
    }
  }

  async function handleOffer(request: FileOfferRequest, accepted: boolean, destination?: string) {
    setActingOfferId(request.sessionId)
    try {
      await respondFileOffer(
        request.sessionId,
        accepted,
        accepted ? destination ?? settings.downloadPath : undefined,
      )
      collapseOfferAndRemove(request.sessionId)
    } catch (cause) {
      toast.error(localizedErrorMessage(cause, t('common.requestFailed')))
    } finally {
      setActingOfferId(null)
    }
  }

  async function handleOpen(fileId: string) {
    try {
      await openReceivedFile(fileId)
    } catch (cause) {
      toast.error(localizedErrorMessage(cause, t('common.requestFailed')))
    }
  }

  async function handleReveal(fileId: string) {
    try {
      await revealReceivedFile(fileId)
    } catch (cause) {
      toast.error(localizedErrorMessage(cause, t('common.requestFailed')))
    }
  }

  return (
    <div className="relative flex h-full min-h-0 flex-col overflow-hidden">
      {/* Timeline list */}
      <div
        className="flex-1 overflow-y-auto px-6 pb-1 pt-5 select-text"
        onScroll={(event) => {
          const el = event.currentTarget
          atBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60
        }}
        ref={timelineRef}
      >
        {displayItems.length === 0 ? (
          <div className="max-w-[440px] pt-1.5 select-none">
            <b className="font-display block text-[14px] font-semibold text-[hsl(var(--text))]">
              {t('transfers.emptyTitle')}
            </b>
            <p className="mt-0.5 text-[13.5px] text-[hsl(var(--muted))]">
              {selectedDevice
                ? selectedDevice.online
                  ? t('transfers.emptyOnline')
                  : t('transfers.emptyOffline')
                : t('transfers.errorSelectDevice')}
            </p>
          </div>
        ) : (
          displayItems.map(({ item, showHeader, isContinuation }, index) => {
            const senderName = item.direction === 'outbound'
              ? t('devices.localDevice')
              : selectedDevice?.name || item.data.deviceId
            const showDeliveryInHeader = showHeader && item.kind === 'message' && item.direction === 'outbound'
            const showDeliveryInline = !showHeader && item.kind === 'message' && item.direction === 'outbound'

            return (
              <div
                className={cn(index === 0 ? 'mt-0' : isContinuation ? 'mt-2.5' : 'mt-5')}
                data-item-id={item.id}
                key={item.id}
              >
                {showHeader && (
                  <div className="mb-0.5 flex items-baseline gap-2">
                    <b className="font-display text-[13.5px] font-semibold text-[hsl(var(--text))]">{senderName}</b>
                    <span className="text-[12px] text-[hsl(var(--muted))]">
                      {formatTimestamp(item.timestamp, i18n.language)}
                      {showDeliveryInHeader && (
                        <> · {t(item.data.deliveredAt ? 'messages.delivered' : 'messages.sent')}</>
                      )}
                    </span>
                  </div>
                )}

                {item.kind === 'message' ? (
                  <div>
                    <div className="max-w-[46em] whitespace-pre-wrap break-words text-[14px] leading-[1.55] text-[hsl(var(--text))]">
                      {item.data.text}
                    </div>
                    {showDeliveryInline && (
                      <div className="mt-0.5 text-[11.5px] text-[hsl(var(--muted))]">
                        {formatTimestamp(item.timestamp, i18n.language)} · {t(item.data.deliveredAt ? 'messages.delivered' : 'messages.sent')}
                      </div>
                    )}
                  </div>
                ) : item.kind === 'transfer' ? (
                  <TransferBubbleCard
                    language={i18n.language}
                    onCancel={(fileId) => void cancelTransfer(fileId)}
                    onDetails={setDetailTransfer}
                    onOpen={(fileId) => void handleOpen(fileId)}
                    onReveal={(fileId) => void handleReveal(fileId)}
                    showTimestamp={!showHeader}
                    speed={transferSpeeds[item.data.fileId]}
                    transfer={item.data}
                  />
                ) : (
                  <FileOfferBubble
                    acting={actingOfferId === item.data.sessionId}
                    defaultDestination={settings.downloadPath}
                    onChooseDestination={pickDownloadDirectory}
                    onRespond={(request, accepted, destination) => void handleOffer(request, accepted, destination)}
                    request={item.data}
                    timestamp={item.timestamp}
                  />
                )}
              </div>
            )
          })
        )}
      </div>

      {/* Composer */}
      <div className="shrink-0 px-6 pb-[18px] pt-3" ref={composerRef}>
        {submitting && preparing && (
          <div className="mb-1.5 px-1 text-[12px] text-[hsl(var(--muted))]">
            {submitLabel}
          </div>
        )}
        <div
          className={cn(
            'flex items-end gap-0.5 rounded-[10px] border border-[hsl(var(--border-strong))] py-1.5 pl-3.5 pr-1.5 transition-[border-color,box-shadow] duration-150 focus-within:border-[hsl(var(--muted))] focus-within:shadow-[0_0_0_3px_hsl(var(--muted)/0.14)]',
            inputDisabled && 'bg-[hsl(var(--panel-2))]',
          )}
        >
          <textarea
            aria-label={composerPlaceholder}
            className="max-h-32 flex-1 resize-none border-0 bg-transparent py-[5px] text-[13.5px] leading-5 text-[hsl(var(--text))] outline-none placeholder:text-[hsl(var(--muted))] disabled:cursor-not-allowed"
            disabled={inputDisabled}
            onChange={(event) => setText(event.target.value)}
            onKeyDown={handleTextKeyDown}
            placeholder={composerPlaceholder}
            ref={textareaRef}
            rows={1}
            value={text}
          />
          <button
            aria-label={submitLabel}
            className="grid h-[30px] w-[30px] shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94] disabled:pointer-events-none disabled:opacity-45"
            disabled={submitting || !selectedDeviceId || !selectedDevice?.online}
            onClick={() => void handlePickFiles()}
            title={submitLabel}
            type="button"
          >
            <Paperclip className="h-4 w-4" strokeWidth={1.6} />
          </button>
          <button
            aria-label={t('transfers.selectFolderBtn')}
            className="grid h-[30px] w-[30px] shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-[background-color,color,transform] duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] active:scale-[0.94] disabled:pointer-events-none disabled:opacity-45"
            disabled={submitting || !selectedDeviceId || !selectedDevice?.online}
            onClick={() => void handlePickFolders()}
            title={t('transfers.selectFolderBtn')}
            type="button"
          >
            <FolderOpen className="h-4 w-4" strokeWidth={1.6} />
          </button>
          <button
            aria-label={t('messages.send')}
            className="ml-1 grid h-[30px] w-[30px] shrink-0 place-items-center rounded-[7px] bg-[hsl(var(--accent))] text-[hsl(var(--accent-foreground))] transition-[background-color,color,transform] duration-[180ms] hover:bg-[hsl(var(--accent-hover))] active:scale-[0.92] disabled:pointer-events-none disabled:bg-[hsl(var(--selected))] disabled:text-[hsl(var(--muted))]"
            disabled={submitting || !selectedDeviceId || !selectedDevice?.online || !text.trim()}
            onClick={() => void handleSendText()}
            title={t('messages.send')}
            type="button"
          >
            <ArrowUp className="h-4 w-4" strokeWidth={1.9} />
          </button>
        </div>
      </div>

      {/* Drag & drop overlay */}
      <div
        className={cn(
          'pointer-events-none absolute inset-0 z-[5] flex items-center justify-center bg-[hsl(var(--panel)/0.88)] transition-opacity duration-[180ms]',
          isDragging ? 'opacity-100' : 'opacity-0',
        )}
      >
        <div
          className={cn(
            'rounded-[12px] border-[1.5px] border-dashed border-[hsl(var(--border-strong))] px-10 py-7 text-center transition-transform duration-300 ease-[var(--ease-out)]',
            isDragging ? 'scale-100' : 'scale-[0.97]',
          )}
        >
          <b className="font-display block text-[14px] font-semibold text-[hsl(var(--text))]">
            {selectedDevice ? t('transfers.dropToDevice', { name: selectedDevice.name }) : t('transfers.errorSelectDevice')}
          </b>
          <span className="mt-0.5 block text-[12.5px] text-[hsl(var(--muted))]">
            {t('transfers.dropHint')}
          </span>
        </div>
      </div>

      <TransferDetailDialog
        deviceName={
          detailTransfer
            ? devices.find((item) => item.deviceId === detailTransfer.deviceId)?.name ?? null
            : null
        }
        onClose={() => setDetailTransfer(null)}
        open={Boolean(detailTransfer)}
        transfer={detailTransfer}
      />
    </div>
  )
}
