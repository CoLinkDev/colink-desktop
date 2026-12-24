import { useCallback, useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import '@xterm/xterm/css/xterm.css'
import { LoaderCircle, Terminal as TerminalIcon } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { Button } from '../components/ui/button'
import { useTargetDevices } from '../components/device-sidebar'
import { useAppState } from '../hooks/use-app-state'
import { closeTerminal, getRemoteTerminalSupport, openTerminal, resizeTerminal, writeTerminal } from '../lib/api'
import { isDesktopPlatform } from '../lib/device-display'
import type { RemoteTerminalSupport } from '../lib/types'

interface TerminalEvent {
  sessionId: string
  kind: string
  data?: string
  message?: string
}

interface ActiveSession {
  deviceId: string
  sessionId: string
}

export function TerminalPage() {
  const { t } = useTranslation()
  const { setTerminalSessionActive } = useAppState()
  const {
    selectedDeviceId,
    selectedDevice,
  } = useTargetDevices({
    autoSelectFirst: false,
  })
  const isDesktop = selectedDevice ? isDesktopPlatform(selectedDevice.type) : false
  const isAvailable = Boolean(selectedDevice?.online && isDesktop)
  const containerRef = useRef<HTMLDivElement>(null)
  const terminalRef = useRef<Terminal | null>(null)
  const fitRef = useRef<FitAddon | null>(null)
  const activeSessionRef = useRef<ActiveSession | null>(null)
  const generationRef = useRef(0)
  const [connectingDeviceId, setConnectingDeviceId] = useState<string | null>(null)
  const [connectedDeviceId, setConnectedDeviceId] = useState<string | null>(null)
  const [connectedHistory, setConnectedHistory] = useState<ReadonlySet<string>>(() => new Set())
  const [prevConnectedDeviceId, setPrevConnectedDeviceId] = useState<string | null>(null)
  const [terminalVersion, setTerminalVersion] = useState(0)
  const [supportState, setSupportState] = useState<{ deviceId: string; value: RemoteTerminalSupport } | null>(null)

  if (connectedDeviceId !== prevConnectedDeviceId) {
    setPrevConnectedDeviceId(connectedDeviceId)
    if (connectedDeviceId && !connectedHistory.has(connectedDeviceId)) {
      const next = new Set(connectedHistory)
      next.add(connectedDeviceId)
      setConnectedHistory(next)
    }
  }

  const connecting = connectingDeviceId === selectedDeviceId
  const connected = connectedDeviceId === selectedDeviceId
  const hasConnected = Boolean(selectedDeviceId && connectedHistory.has(selectedDeviceId))
  const support = supportState?.deviceId === selectedDeviceId ? supportState.value : 'loading'

  const closeActiveTerminal = useCallback(() => {
    const activeSession = activeSessionRef.current
    activeSessionRef.current = null
    queueMicrotask(() => {
      setConnectedDeviceId(null)
      setTerminalSessionActive(false)
    })
    if (activeSession) {
      void closeTerminal(activeSession.deviceId, activeSession.sessionId)
    }
  }, [setTerminalSessionActive])

  useEffect(() => {
    const monoFont = getComputedStyle(document.documentElement).getPropertyValue('--font-mono').trim() || "'Cascadia Mono', Consolas, monospace"
    const terminal = new Terminal({
      cursorBlink: true,
      fontFamily: monoFont,
      fontSize: 13,
      theme: { background: '#111827' },
    })
    const fit = new FitAddon()
    terminal.loadAddon(fit)
    terminalRef.current = terminal
    fitRef.current = fit

    terminal.onData((data) => {
      const activeSession = activeSessionRef.current
      if (activeSession) void writeTerminal(activeSession.deviceId, activeSession.sessionId, data)
    })
    terminal.onResize(({ cols, rows }) => {
      const activeSession = activeSessionRef.current
      if (activeSession) void resizeTerminal(activeSession.deviceId, activeSession.sessionId, cols, rows)
    })

    let unlisten: (() => void) | undefined
    void listen<TerminalEvent>('terminal-event', ({ payload }) => {
      if (payload.sessionId !== activeSessionRef.current?.sessionId) return
      if (payload.kind === 'output' && payload.data) {
        terminal.write(Uint8Array.from(atob(payload.data), (char) => char.charCodeAt(0)))
      }
      if (payload.kind === 'failed' || payload.kind === 'closed') {
        activeSessionRef.current = null
        setConnectedDeviceId(null)
        setConnectingDeviceId(null)
        setTerminalSessionActive(false)
        setTerminalVersion((version) => version + 1)
      }
    }).then((value) => { unlisten = value })

    return () => {
      unlisten?.()
      terminal.dispose()
      terminalRef.current = null
      fitRef.current = null
    }
  }, [setTerminalSessionActive, terminalVersion])

  useEffect(() => {
    const terminal = terminalRef.current
    const container = containerRef.current
    const fit = fitRef.current
    if (!terminal || !container || !fit) return

    if (!terminal.element) {
      terminal.open(container)
    }
    const resizeObserver = new ResizeObserver(() => fit.fit())
    resizeObserver.observe(container)
    requestAnimationFrame(() => fit.fit())
    return () => resizeObserver.disconnect()
  }, [selectedDeviceId, support, terminalVersion])

  useEffect(() => {
    generationRef.current += 1
    closeActiveTerminal()
    setTerminalVersion((version) => version + 1)
  }, [closeActiveTerminal, selectedDeviceId])

  useEffect(() => {
    if (!selectedDeviceId || !isAvailable) return
    let cancelled = false
    let retryTimer: number | undefined
    const refreshSupport = () => {
      void getRemoteTerminalSupport(selectedDeviceId).then(
        (nextSupport) => {
          if (cancelled) return
          setSupportState({ deviceId: selectedDeviceId, value: nextSupport })
          if (nextSupport === 'unknown') retryTimer = window.setTimeout(refreshSupport, 1000)
        },
        () => {
          if (!cancelled) {
            setSupportState({ deviceId: selectedDeviceId, value: 'unknown' })
            retryTimer = window.setTimeout(refreshSupport, 1000)
          }
        },
      )
    }
    refreshSupport()
    return () => {
      cancelled = true
      if (retryTimer !== undefined) window.clearTimeout(retryTimer)
    }
  }, [isAvailable, selectedDeviceId])

  useEffect(() => () => closeActiveTerminal(), [closeActiveTerminal])

  const connect = useCallback(async () => {
    const terminal = terminalRef.current
    if (!terminal || !selectedDevice || !isAvailable || connecting || connected || support === 'unsupported') return

    const generation = generationRef.current
    setConnectingDeviceId(selectedDevice.deviceId)
    closeActiveTerminal()
    try {
      const sessionId = await openTerminal(selectedDevice.deviceId, terminal.cols, terminal.rows)
      if (generation !== generationRef.current || selectedDevice.deviceId !== selectedDeviceId) {
        void closeTerminal(selectedDevice.deviceId, sessionId)
        return
      }
      activeSessionRef.current = { deviceId: selectedDevice.deviceId, sessionId }
      setConnectedDeviceId(selectedDevice.deviceId)
      setTerminalSessionActive(true)
    } catch {
      if (generation === generationRef.current) {
        setTerminalVersion((version) => version + 1)
      }
    } finally {
      if (generation === generationRef.current) setConnectingDeviceId(null)
    }
  }, [closeActiveTerminal, connected, connecting, isAvailable, selectedDevice, selectedDeviceId, setTerminalSessionActive, support, t])

  const showNotConnectedOverlay = !connected && !connecting && !hasConnected && support !== 'loading' && support !== 'unsupported'

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      {!selectedDevice ? (
        <div className="m-auto flex max-w-[440px] flex-col items-center px-6 pb-10 text-center select-none">
          <TerminalIcon className="mb-3 h-7 w-7 text-[hsl(var(--muted))]" strokeWidth={1.4} />
          <b className="font-display block text-[14px] font-semibold text-[hsl(var(--text))]">{t('terminal.selectDevice')}</b>
          <p className="mt-0.5 text-[13.5px] text-[hsl(var(--muted))]">{t('terminal.selectDeviceDescription')}</p>
        </div>
      ) : !isDesktop ? (
        <TerminalSupportState support="unsupported" />
      ) : !selectedDevice.online ? (
        <div className="m-auto flex max-w-[440px] flex-col items-center px-6 pb-10 text-center select-none">
          <TerminalIcon className="mb-3 h-7 w-7 text-[hsl(var(--muted))]" strokeWidth={1.4} />
          <b className="font-display block text-[14px] font-semibold text-[hsl(var(--text))]">{t('devices.offline')}</b>
          <p className="mt-0.5 text-[13.5px] text-[hsl(var(--muted))]">{t('devices.offlineUnavailable')}</p>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          {/* Status bar (.tstat) */}
          <div className="flex h-[36px] shrink-0 items-center gap-2 border-b border-[hsl(var(--border))] px-6 text-[12.5px] text-[hsl(var(--muted))]">
            {connected ? (
              <>
                <span className="inline-block h-[7px] w-[7px] shrink-0 rounded-full bg-[hsl(var(--success))]" />
                <span>{t('terminal.connected')}</span>
              </>
            ) : connecting ? (
              <>
                <LoaderCircle className="h-3.5 w-3.5 shrink-0 animate-spin" />
                <span>{t('terminal.connecting')}</span>
              </>
            ) : (
              <>
                <span className="inline-block h-[7px] w-[7px] shrink-0 rounded-full bg-[hsl(var(--gray-dot))]" />
                <span>{t('terminal.disconnected')}</span>
                <button
                  className="text-[12.5px] text-[hsl(var(--text))] underline decoration-[hsl(var(--border-strong))] underline-offset-[3px] transition-colors hover:decoration-[hsl(var(--text-secondary))] disabled:cursor-not-allowed disabled:no-underline disabled:opacity-45"
                  disabled={support === 'loading' || support === 'unsupported'}
                  onClick={() => void connect()}
                  type="button"
                >
                  {t(hasConnected ? 'terminal.reconnect' : 'terminal.connect')}
                </button>
              </>
            )}
          </div>

          {support === 'loading' ? (
            <div className="flex flex-1 items-center justify-center">
              <LoaderCircle className="h-5 w-5 animate-spin text-[hsl(var(--muted))]" />
            </div>
          ) : support === 'unsupported' ? (
            <TerminalSupportState support={support} />
          ) : (
            <section className="relative min-h-0 flex-1 overflow-hidden bg-[#111827] px-6 py-3.5">
              <div className="h-full w-full" ref={containerRef} />
              {showNotConnectedOverlay && (
                <div className="absolute inset-0 flex flex-col items-center justify-center bg-[#111827] px-6 pb-8 text-center select-none">
                  <TerminalIcon className="mb-3 h-7 w-7 text-white/50" strokeWidth={1.4} />
                  <b className="font-display block text-[14px] font-semibold text-white/70">
                    {t('terminal.notConnectedTitle')}
                  </b>
                  <p className="mt-1 text-[13px] text-white/50">
                    {t('terminal.connectDescription', { name: selectedDevice.name })}
                  </p>
                  <Button
                    className="mt-4 bg-white text-[#111827] hover:bg-white/90"
                    onClick={() => void connect()}
                    variant="primary"
                  >
                    {t('terminal.connect')}
                  </Button>
                </div>
              )}
            </section>
          )}
        </div>
      )}
    </div>
  )
}

function TerminalSupportState({ support }: { support: RemoteTerminalSupport }) {
  const { t } = useTranslation()
  const unsupported = support === 'unsupported'
  return (
    <div className="m-auto flex max-w-[440px] flex-col items-center px-6 pb-10 text-center select-none">
      <TerminalIcon className="mb-3 h-7 w-7 text-[hsl(var(--muted))]" strokeWidth={1.4} />
      <b className="font-display block text-[14px] font-semibold text-[hsl(var(--text))]">
        {t(unsupported ? 'terminal.unsupportedTitle' : 'terminal.versionUnknownTitle')}
      </b>
      <p className="mt-0.5 text-[13.5px] text-[hsl(var(--muted))]">
        {t(unsupported ? 'terminal.unsupportedDescription' : 'terminal.versionUnknownDescription')}
      </p>
    </div>
  )
}
