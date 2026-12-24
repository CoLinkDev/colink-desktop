import { listen } from '@tauri-apps/api/event'
import { AlertTriangle, ChevronRight, Download, LoaderCircle, RefreshCw, X } from 'lucide-react'
import { useEffect, useState } from 'react'
import ReactMarkdown, { type Components } from 'react-markdown'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { installTauriUpdate, openUpdateDownload } from '../lib/api'
import { readAppVersion } from '../lib/app-meta'
import { localizeReleaseNotes } from '../lib/release-notes'
import type { AppReleaseNotes, AppUpdateRelease } from '../lib/types'
import { cn, isMacOS } from '../lib/utils'
import { Button } from './ui/button'
import { Dialog } from './ui/dialog'

interface UpdateDialogProps {
  update: AppUpdateRelease | null
  required: boolean
  onClose: () => void
}

const markdownComponents: Components = {
  h1: ({ children }) => <h1 className="mb-3 text-lg font-semibold text-[hsl(var(--text))]">{children}</h1>,
  h2: ({ children }) => <h2 className="mb-2 mt-5 text-base font-semibold text-[hsl(var(--text))] first:mt-0">{children}</h2>,
  h3: ({ children }) => <h3 className="mb-2 mt-4 text-sm font-semibold text-[hsl(var(--text))] first:mt-0">{children}</h3>,
  p: ({ children }) => <p className="mb-3 last:mb-0">{children}</p>,
  ul: ({ children }) => <ul className="mb-3 list-disc space-y-1 pl-5 last:mb-0">{children}</ul>,
  ol: ({ children }) => <ol className="mb-3 list-decimal space-y-1 pl-5 last:mb-0">{children}</ol>,
  li: ({ children }) => <li>{children}</li>,
  a: ({ children, href }) => (
    <a className="text-[hsl(var(--accent))] underline underline-offset-2" href={href} rel="noreferrer" target="_blank">
      {children}
    </a>
  ),
  code: ({ children }) => <code className="rounded bg-[hsl(var(--panel))] px-1 py-0.5 font-mono text-[12px] text-[hsl(var(--text))]">{children}</code>,
  pre: ({ children }) => <pre className="mb-3 overflow-x-auto rounded bg-[hsl(var(--panel))] p-3 text-[12px] text-[hsl(var(--text))]">{children}</pre>,
  blockquote: ({ children }) => <blockquote className="mb-3 border-l-2 border-[hsl(var(--border))] pl-3 text-[hsl(var(--muted))]">{children}</blockquote>,
}

function formatReleaseDate(value: string, language: string) {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) {
    return ''
  }
  return new Intl.DateTimeFormat(language, { year: 'numeric', month: '2-digit', day: '2-digit' }).format(date)
}

interface ReleaseNotesItemProps {
  release: AppReleaseNotes
  latest: boolean
  expanded: boolean
  onToggle: () => void
}

function ReleaseNotesItem({ release, latest, expanded, onToggle }: ReleaseNotesItemProps) {
  const { t, i18n } = useTranslation()
  const notes = localizeReleaseNotes(release.releaseNotes, i18n.language) || t('updates.description')

  return (
    <div className={cn('border-b border-[hsl(var(--border))] last:border-b-0', expanded && 'bg-[hsl(var(--panel))]')}>
      <button
        aria-expanded={expanded}
        className="flex w-full items-center gap-2 px-3.5 py-2.5 text-left text-[13px] text-[hsl(var(--text))] hover:bg-[hsl(var(--panel))]"
        onClick={onToggle}
        type="button"
      >
        <ChevronRight className={cn('h-3.5 w-3.5 shrink-0 text-[hsl(var(--muted))] transition-transform', expanded && 'rotate-90')} />
        <span className="font-semibold">v{release.version}</span>
        {latest && (
          <span className="rounded-md bg-[hsl(var(--accent)/0.15)] px-1.5 py-px text-[11px] text-[hsl(var(--accent))]">
            {t('updates.latest')}
          </span>
        )}
        <span className="ml-auto text-[12px] text-[hsl(var(--muted))]">{formatReleaseDate(release.publishedAt, i18n.language)}</span>
      </button>
      {expanded && (
        <div className="px-4 pb-3 pl-9 pt-1">
          <ReactMarkdown components={markdownComponents}>{notes}</ReactMarkdown>
        </div>
      )}
    </div>
  )
}

export function UpdateDialog({ update, required, onClose }: UpdateDialogProps) {
  const { t } = useTranslation()
  const [installing, setInstalling] = useState(false)
  const [phase, setPhase] = useState<'downloading' | 'installing' | null>(null)
  const [progress, setProgress] = useState<number | null>(null)
  const [currentVersion, setCurrentVersion] = useState<string | null>(null)
  const [expansion, setExpansion] = useState<{ latest: string | null; versions: Set<string> }>({
    latest: null,
    versions: new Set(),
  })
  const latestVersion = update?.releases[0]?.version ?? null
  // Only the latest version starts expanded; choices reset when a different update is shown.
  const expandedVersions = expansion.latest === latestVersion
    ? expansion.versions
    : new Set(latestVersion ? [latestVersion] : [])

  useEffect(() => {
    void readAppVersion().then(setCurrentVersion)
  }, [])

  useEffect(() => {
    let disposed = false
    let unlistenProgress: (() => void) | null = null
    let unlistenInstalling: (() => void) | null = null

    void (async () => {
      try {
        const [nextUnlistenProgress, nextUnlistenInstalling] = await Promise.all([
          listen<number>('update-progress', (event) => {
            if (!disposed) {
              setProgress(event.payload)
            }
          }),
          listen('update-installing', () => {
            if (!disposed) {
              setPhase('installing')
            }
          }),
        ])
        if (disposed) {
          nextUnlistenProgress()
          nextUnlistenInstalling()
        } else {
          unlistenProgress = nextUnlistenProgress
          unlistenInstalling = nextUnlistenInstalling
        }
      } catch {
        // Desktop runtime only.
      }
    })()

    return () => {
      disposed = true
      unlistenProgress?.()
      unlistenInstalling?.()
    }
  }, [])

  const asset = update
    ? (isMacOS
      ? update.assets.find(({ name }) => name.toLowerCase().endsWith('.dmg'))
      : update.assets.find(({ name }) => name.toLowerCase().endsWith('.exe'))
        ?? update.assets.find(({ name }) => name.toLowerCase().endsWith('.msi')))
    : undefined
  const canInstallAutomatically = update?.automaticInstallAvailable ?? false
  const progressText = phase === 'installing'
    ? t('updates.installing')
    : progress === null
      ? t('updates.downloading')
      : t('updates.progress', { percent: progress })

  async function openDownload() {
    if (!asset) {
      return
    }
    try {
      await openUpdateDownload(asset.downloadUrl)
      if (!required) {
        onClose()
      }
    } catch {
      toast.error(t('common.requestFailed'))
    }
  }

  function toggleVersion(version: string) {
    const next = new Set(expandedVersions)
    if (!next.delete(version)) {
      next.add(version)
    }
    setExpansion({ latest: latestVersion, versions: next })
  }

  async function installUpdate() {
    setInstalling(true)
    setPhase('downloading')
    setProgress(0)

    try {
      await installTauriUpdate()
    } catch {
      setInstalling(false)
      setPhase(null)
      setProgress(null)
      toast.error(t('updates.installFailed'))
    }
  }

  return (
    <Dialog
      backdropClassName="z-[80] px-4"
      className="flex h-[34rem] max-h-[calc(100vh-2rem)] w-[576px] max-w-full flex-col overflow-hidden px-5 pb-4 pt-5"
      dismissible={!required && !installing}
      onClose={onClose}
      open={Boolean(update)}
    >
      {update && (
        <>
          <div className="flex items-start justify-between gap-4">
            <div className="flex min-w-0 items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-[hsl(var(--panel-2))]">
                {required ? (
                  <AlertTriangle className="h-4 w-4 text-[hsl(var(--warning))]" />
                ) : (
                  <Download className="h-4 w-4 text-[hsl(var(--accent))]" />
                )}
              </div>
              <div className="min-w-0">
                <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">
                  {t('updates.available', { version: update.version })}
                </h3>
                <div className="mt-1 text-[12px] text-[hsl(var(--muted))]">
                  {required
                    ? t('updates.required')
                    : currentVersion
                      ? t('updates.versionsSummary', { current: currentVersion, count: update.releases.length })
                      : t('updates.description')}
                </div>
              </div>
            </div>
            {!required && (
              <button
                className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[hsl(var(--muted))] hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]"
                disabled={installing}
                onClick={onClose}
                title={t('common.close')}
                type="button"
              >
                <X className="h-4 w-4" />
              </button>
            )}
          </div>

          <div className="mt-4 min-h-0 flex-1 overflow-y-auto rounded-lg border bg-[hsl(var(--panel-2))] text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
            {update.releases.map((release, index) => (
              <ReleaseNotesItem
                expanded={expandedVersions.has(release.version)}
                key={release.version}
                latest={index === 0}
                onToggle={() => toggleVersion(release.version)}
                release={release}
              />
            ))}
          </div>

          {installing && (
            <div className="mt-4">
              <div className="flex items-center justify-between text-[12px] text-[hsl(var(--muted))]">
                <span>{progressText}</span>
                {progress !== null && phase === 'downloading' && <span>{progress}%</span>}
              </div>
              <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-[hsl(var(--border))]">
                <div
                  className="h-full bg-[hsl(var(--accent))] transition-[width] duration-150"
                  style={{ width: `${phase === 'installing' ? 100 : progress ?? 0}%` }}
                />
              </div>
            </div>
          )}

          <div className="mt-5 flex items-center justify-end gap-2">
            {!required && (
              <Button disabled={installing} onClick={onClose} variant="secondary">
                {t('updates.later')}
              </Button>
            )}
            {asset && (
              <Button disabled={installing} onClick={openDownload} variant={canInstallAutomatically ? 'secondary' : 'primary'}>
                <Download className="h-4 w-4" />
                {t('updates.download')}
              </Button>
            )}
            {canInstallAutomatically && (
              <Button disabled={installing} onClick={installUpdate} variant="primary">
                {installing ? <LoaderCircle className="h-4 w-4 animate-spin" /> : <RefreshCw className="h-4 w-4" />}
                {t('updates.install')}
              </Button>
            )}
          </div>
        </>
      )}
    </Dialog>
  )
}
