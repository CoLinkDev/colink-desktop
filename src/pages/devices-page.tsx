import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { LoaderCircle } from 'lucide-react'
import { QRCodeSVG } from 'qrcode.react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { Button } from '../components/ui/button'
import { readErrorMessage } from '../hooks/use-app-state'
import { createPairString, listLanPairingCandidates, startLanPairing } from '../lib/api'
import { devicePlatformIcon } from '../lib/device-display'
import type { LanPairingCandidate } from '../lib/types'
import { formatPlatformName } from '../lib/utils'

export function DevicesPage() {
  const { t } = useTranslation()
  const [candidates, setCandidates] = useState<LanPairingCandidate[]>([])
  const [actingId, setActingId] = useState<string | null>(null)

  const [pairString, setPairString] = useState<string | null>(null)
  const [legacyPairQr, setLegacyPairQr] = useState(false)
  const [qrLoading, setQrLoading] = useState(true)
  const [qrError, setQrError] = useState<string | null>(null)

  const loadPairString = useCallback(async (legacy: boolean) => {
    setQrLoading(true)
    setQrError(null)
    try {
      const value = await createPairString(legacy)
      setPairString(value)
      setLegacyPairQr(legacy)
    } catch (requestError) {
      setQrError(readErrorMessage(requestError))
    } finally {
      setQrLoading(false)
    }
  }, [])

  useEffect(() => {
    let disposed = false
    void (async () => {
      try {
        const value = await createPairString(false)
        if (!disposed) {
          setPairString(value)
          setLegacyPairQr(false)
          setQrError(null)
        }
      } catch (requestError) {
        if (!disposed) {
          setQrError(readErrorMessage(requestError))
        }
      } finally {
        if (!disposed) {
          setQrLoading(false)
        }
      }
    })()

    return () => {
      disposed = true
    }
  }, [])

  useEffect(() => {
    let disposed = false
    let unlisten: (() => void) | null = null

    void (async () => {
      try {
        const initial = await listLanPairingCandidates()
        if (!disposed) {
          setCandidates(initial)
        }
        unlisten = await listen<LanPairingCandidate[]>('lan-pairing-candidates-updated', (event) => {
          if (!disposed) {
            setCandidates(event.payload)
          }
        })
      } catch {
        // Desktop runtime only.
      }
    })()

    return () => {
      disposed = true
      unlisten?.()
    }
  }, [])

  async function handleSwitchPairQr() {
    await loadPairString(!legacyPairQr)
  }

  async function handleStartPairing(deviceId: string) {
    setActingId(deviceId)
    try {
      await startLanPairing(deviceId)
    } catch (requestError) {
      toast.error(readErrorMessage(requestError))
    } finally {
      setActingId(null)
    }
  }

  return (
    <div className="colink-page-container">
      <div className="colink-add-grid">
        {/* Pairing QR card */}
        <section className="flex flex-col items-start rounded-[10px] border border-[hsl(var(--border))] p-4">
          <div className="mb-3.5 flex h-[168px] w-[168px] items-center justify-center rounded-[12px] border border-[hsl(var(--border))] bg-white p-[9px]">
            {qrLoading ? (
              <LoaderCircle className="h-5 w-5 animate-spin text-[#535A63]" />
            ) : qrError || !pairString ? (
              <div className="px-2 text-center text-[12px] leading-snug text-[hsl(var(--danger))]">
                {qrError ?? t('common.requestFailed')}
              </div>
            ) : (
              <QRCodeSVG
                bgColor="#ffffff"
                className="h-full w-full"
                fgColor="#111820"
                includeMargin={false}
                size={150}
                value={pairString}
              />
            )}
          </div>

          <h2 className="text-[15px] font-semibold text-[hsl(var(--text))]">
            {t('devices.pairQrTitle')}
          </h2>
          <p className="mb-3.5 mt-1 text-[13px] text-[hsl(var(--text-secondary))]">
            {t('devices.pairQrDescription')}
          </p>

          {qrError ? (
            <Button
              disabled={qrLoading}
              onClick={() => void loadPairString(legacyPairQr)}
              variant="secondary"
            >
              {t('common.retry')}
            </Button>
          ) : (
            <Button
              disabled={qrLoading}
              onClick={() => void handleSwitchPairQr()}
              variant="secondary"
            >
              {legacyPairQr ? t('devices.switchToNewPairQr') : t('devices.switchToLegacyPairQr')}
            </Button>
          )}
        </section>

        {/* LAN pairing candidates */}
        <section>
          <div className="mb-2 ml-0.5 flex min-h-[28px] flex-col justify-end">
            <b className="text-[13px] font-semibold text-[hsl(var(--text-secondary))]">
              {t('devices.lanCandidates')}
            </b>
            <span className="text-[12.5px] text-[hsl(var(--muted))]">
              {t('devices.lanCandidatesDesc')}
            </span>
          </div>

          <div className="rounded-[10px] border border-[hsl(var(--border))]">
            {candidates.length === 0 ? (
              <div className="flex min-h-[52px] flex-col justify-center px-4 py-3">
                <span className="text-[13.5px] font-medium text-[hsl(var(--text))]">
                  {t('devices.lanCandidatesEmpty')}
                </span>
                <span className="mt-0.5 text-[12px] text-[hsl(var(--muted))]">
                  {t('devices.lanCandidatesEmptyHint')}
                </span>
              </div>
            ) : (
              candidates.map((candidate, index) => {
                const Icon = devicePlatformIcon(candidate.type)
                const subtitle = [
                  formatPlatformName(candidate.type, t),
                  `${candidate.ip}:${candidate.port}`,
                  candidate.state,
                ].filter(Boolean).join(' · ')
                return (
                  <div
                    className={
                      index === 0
                        ? 'flex min-h-[52px] items-center gap-3.5 px-4 py-2.5'
                        : 'flex min-h-[52px] items-center gap-3.5 border-t border-[hsl(var(--border))] px-4 py-2.5'
                    }
                    key={candidate.deviceId}
                  >
                    <Icon className="h-4 w-4 shrink-0 text-[hsl(var(--muted))]" strokeWidth={1.6} />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13.5px] font-medium text-[hsl(var(--text))]">
                        {candidate.name || candidate.deviceId}
                      </div>
                      <div className="truncate text-[12px] text-[hsl(var(--muted))]">
                        {subtitle}
                      </div>
                    </div>
                    <Button
                      disabled={actingId === candidate.deviceId}
                      onClick={() => void handleStartPairing(candidate.deviceId)}
                      variant="secondary"
                    >
                      {t('devices.pair')}
                    </Button>
                  </div>
                )
              })
            )}
          </div>
        </section>
      </div>
    </div>
  )
}
