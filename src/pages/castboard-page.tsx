import { useCallback, useEffect, useMemo, useState } from 'react'
import { Play, Puzzle, RefreshCw, Settings, Square, Trash2, Upload } from 'lucide-react'
import { toast } from 'sonner'
import { useTranslation } from 'react-i18next'

import {
  deleteCastBoardPlugin,
  listCastBoardMonitors,
  listCastBoardPlugins,
  openCastBoardOnMonitor,
  pickCastBoardPlugin,
  stopCastBoard,
  toggleCastBoardPlugin,
} from '../lib/api'
import type { CastBoardMonitor, CastBoardPlugin } from '../lib/types'
import { Button } from '../components/ui/button'
import { Dialog } from '../components/ui/dialog'
import { Switch } from '../components/ui/switch'
import { PluginConfigDialog } from '../components/castboard/plugin-config-dialog'
import { cn } from '../lib/utils'
import { readErrorMessage } from '../hooks/use-app-state'
import { refreshCastBoardStatus, useCastBoardStatus } from '../hooks/use-castboard-status'

const pluginErrorKeys: Record<string, string> = {
  castboard_plugin_invalid_archive: 'castboard.plugins.errors.invalidArchive',
  castboard_plugin_invalid_manifest: 'castboard.plugins.errors.invalidManifest',
  castboard_plugin_incompatible: 'castboard.plugins.errors.incompatible',
  castboard_plugin_storage_error: 'castboard.plugins.errors.storage',
  castboard_plugin_not_found: 'castboard.plugins.errors.notFound',
}

function localizedText(values: Record<string, string> | null, language: string): string {
  if (!values) return ''
  const normalizedLanguage = language.toLowerCase()
  const exact = Object.entries(values).find(([key]) => key.toLowerCase() === normalizedLanguage)?.[1]
  if (exact) return exact
  const baseLanguage = normalizedLanguage.split('-')[0]
  const base = Object.entries(values).find(([key]) => key.toLowerCase() === baseLanguage)?.[1]
  return base ?? values.en ?? Object.values(values)[0] ?? ''
}

export function CastBoardPage() {
  const { t, i18n } = useTranslation()
  const [monitors, setMonitors] = useState<CastBoardMonitor[]>([])
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const [opening, setOpening] = useState(false)
  const [stopping, setStopping] = useState(false)
  const [plugins, setPlugins] = useState<CastBoardPlugin[]>([])
  const [pluginsLoading, setPluginsLoading] = useState(true)
  const [importing, setImporting] = useState(false)
  const [actingPluginId, setActingPluginId] = useState<string | null>(null)
  const [deletePlugin, setDeletePlugin] = useState<CastBoardPlugin | null>(null)
  // The last configured plugin stays mounted after closing so the dialog can animate out;
  // a new session key remounts it (fresh values) on every open.
  const [configPlugin, setConfigPlugin] = useState<CastBoardPlugin | null>(null)
  const [configOpen, setConfigOpen] = useState(false)
  const [configSession, setConfigSession] = useState(0)
  const pluginsBusy = importing || actingPluginId !== null

  const status = useCastBoardStatus()

  const selectedMonitor = useMemo(
    () => monitors.find((monitor) => monitor.id === selectedId) ?? null,
    [monitors, selectedId],
  )
  const language = i18n.resolvedLanguage ?? i18n.language

  const pluginErrorMessage = useCallback((error: unknown) => {
    const code = typeof error === 'string' ? error : ''
    const key = pluginErrorKeys[code]
    return key ? t(key) : t('castboard.plugins.errors.unknown')
  }, [t])

  const refreshMonitors = useCallback(async () => {
    setLoading(true)
    try {
      const next = await listCastBoardMonitors()
      setMonitors(next)
      setSelectedId((current) => {
        if (current && next.some((monitor) => monitor.id === current)) return current
        return next[0]?.id ?? null
      })
    } catch (error) {
      toast.error(readErrorMessage(error))
    } finally {
      setLoading(false)
    }
  }, [])

  const refreshPlugins = useCallback(async () => {
    setPluginsLoading(true)
    try {
      setPlugins(await listCastBoardPlugins())
    } catch (error) {
      toast.error(pluginErrorMessage(error))
    } finally {
      setPluginsLoading(false)
    }
  }, [pluginErrorMessage])

  async function handleOpen() {
    if (!selectedMonitor) return
    setOpening(true)
    try {
      await openCastBoardOnMonitor(selectedMonitor.id, language)
      toast.success(t('castboard.started'))
    } catch (error) {
      toast.error(readErrorMessage(error))
    } finally {
      setOpening(false)
    }
  }

  async function handleStop() {
    setStopping(true)
    try {
      await stopCastBoard()
    } catch (error) {
      toast.error(readErrorMessage(error))
    } finally {
      setStopping(false)
    }
  }

  async function handleImportPlugin() {
    setImporting(true)
    try {
      const plugin = await pickCastBoardPlugin()
      if (!plugin) return
      await refreshPlugins()
      toast.success(t('castboard.plugins.imported', { name: localizedText(plugin.name, language) }))
    } catch (error) {
      toast.error(pluginErrorMessage(error))
    } finally {
      setImporting(false)
    }
  }

  async function handleTogglePlugin(plugin: CastBoardPlugin, enabled: boolean) {
    setActingPluginId(plugin.id)
    try {
      await toggleCastBoardPlugin(plugin.id, enabled)
      setPlugins((current) => current.map((item) => item.id === plugin.id ? { ...item, enabled } : item))
    } catch (error) {
      toast.error(pluginErrorMessage(error))
    } finally {
      setActingPluginId(null)
    }
  }

  async function handleDeletePlugin() {
    if (!deletePlugin) return
    setActingPluginId(deletePlugin.id)
    try {
      await deleteCastBoardPlugin(deletePlugin.id)
      setPlugins((current) => current.filter((plugin) => plugin.id !== deletePlugin.id))
      toast.success(t('castboard.plugins.deleted'))
      setDeletePlugin(null)
    } catch (error) {
      toast.error(pluginErrorMessage(error))
    } finally {
      setActingPluginId(null)
    }
  }

  useEffect(() => {
    let disposed = false
    refreshCastBoardStatus().catch((error) => {
      if (!disposed) toast.error(readErrorMessage(error))
    })
    return () => { disposed = true }
  }, [])

  useEffect(() => {
    void refreshMonitors()
    void refreshPlugins()
  }, [refreshMonitors, refreshPlugins])

  const isStarting = opening || status.state === 'opening'
  const isStopping = stopping || status.state === 'closing'
  const showStop = status.state === 'open' || status.state === 'closing'

  return (
    <div className="colink-page-container">
      <div className="colink-grid2" style={{ rowGap: 24 }}>
        {/* Left column: status + displays */}
        <div className="space-y-6">
          <section className="rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--panel))] px-4 py-3.5">
            <div className="flex flex-wrap items-center gap-3.5">
              <span
                className={cn(
                  'h-[8px] w-[8px] shrink-0 rounded-full transition-colors duration-300',
                  status.state === 'open' && 'bg-[hsl(var(--success))] animate-pulse-soft',
                  (status.state === 'opening' || status.state === 'closing') && 'bg-[hsl(var(--accent))] animate-pulse-soft',
                  status.state === 'failed' && 'bg-[hsl(var(--danger))]',
                  status.state === 'closed' && 'bg-[hsl(var(--gray-dot))]',
                )}
              />
              <div className="min-w-0 flex-1">
                <div className="text-[13.5px] font-semibold text-[hsl(var(--text))]">
                  {t(`castboard.status.${status.state}`)}
                </div>
                <div className="mt-0.5 truncate text-[12.5px] text-[hsl(var(--muted))]">
                  {status.monitor ? t('castboard.statusMonitor', { name: status.monitor.name }) : t('castboard.statusNoMonitor')}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                {showStop && (
                  <Button disabled={isStopping} onClick={() => { void handleStop() }} size="sm" variant="secondary">
                    {isStopping ? <RefreshCw className="h-3.5 w-3.5 animate-spin" /> : <Square className="h-3.5 w-3.5" strokeWidth={1.7} />}
                    {isStopping ? t('castboard.stopping') : t('castboard.stop')}
                  </Button>
                )}
                <Button disabled={!selectedMonitor || isStarting} onClick={() => { void handleOpen() }} size="sm" variant="primary">
                  {isStarting ? <RefreshCw className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" strokeWidth={1.7} />}
                  {isStarting ? t('castboard.starting') : t('castboard.start')}
                </Button>
              </div>
            </div>
            {status.state === 'failed' && status.message && (
              <div className="mt-3 rounded-[8px] border border-[hsl(var(--danger)/0.25)] bg-[hsl(var(--danger)/0.08)] px-3 py-2 text-[12px] text-[hsl(var(--danger))]">
                {t('castboard.startFailed')}
              </div>
            )}
          </section>

          <section>
            <div className="mb-2 flex items-center justify-between gap-3">
              <h2 className="text-[13px] font-semibold text-[hsl(var(--text))]">{t('castboard.displays')}</h2>
              <Button disabled={loading} onClick={() => { void refreshMonitors() }} size="sm" variant="secondary">
                <RefreshCw className={cn('h-3.5 w-3.5', loading && 'animate-spin')} strokeWidth={1.7} />
                {t('castboard.refreshDisplays')}
              </Button>
            </div>
            <div className="divide-y divide-[hsl(var(--border))] overflow-hidden rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--panel))]">
              {monitors.map((monitor) => {
                const active = monitor.id === selectedId
                return (
                  <button
                    className={cn(
                      'flex min-h-[56px] w-full items-center gap-3 px-4 py-3 text-left transition-colors duration-150',
                      active ? 'bg-[hsl(var(--selected)/0.45)]' : 'hover:bg-[hsl(var(--hover-2))]',
                    )}
                    key={monitor.id}
                    onClick={() => setSelectedId(monitor.id)}
                    type="button"
                  >
                    <span
                      aria-hidden="true"
                      className={cn(
                        'relative flex h-4 w-4 shrink-0 items-center justify-center rounded-full border-[1.5px] transition-colors duration-200',
                        active ? 'border-[hsl(var(--text))]' : 'border-[hsl(var(--border-strong))]',
                      )}
                    >
                      <span
                        className={cn(
                          'h-2 w-2 rounded-full bg-[hsl(var(--text))] transition-transform duration-200 ease-[var(--ease-out)]',
                          active ? 'scale-100' : 'scale-0',
                        )}
                      />
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13.5px] font-medium text-[hsl(var(--text))]">{monitor.name}</div>
                      <div className="mt-0.5 truncate text-[12px] text-[hsl(var(--muted))]">
                        {monitor.width} × {monitor.height} · {t('castboard.position', { x: monitor.x, y: monitor.y })}
                      </div>
                    </div>
                  </button>
                )
              })}
              {!loading && monitors.length === 0 && (
                <div className="flex min-h-[96px] items-center justify-center px-4 text-[13px] text-[hsl(var(--muted))]">
                  {t('castboard.empty')}
                </div>
              )}
              {loading && monitors.length === 0 && (
                <div className="flex min-h-[96px] items-center justify-center px-4 text-[12.5px] text-[hsl(var(--muted))]">
                  {t('common.loading')}
                </div>
              )}
            </div>
          </section>
        </div>

        {/* Right column: plugin management */}
        <section>
          <div className="mb-2 flex items-start justify-between gap-3">
            <div className="min-w-0">
              <h2 className="text-[13px] font-semibold text-[hsl(var(--text))]">{t('castboard.plugins.title')}</h2>
              <p className="mt-0.5 text-[12px] text-[hsl(var(--muted))]">{t('castboard.plugins.description')}</p>
            </div>
            <Button className="shrink-0" disabled={pluginsBusy} onClick={() => { void handleImportPlugin() }} size="sm" variant="secondary">
              <Upload className="h-3.5 w-3.5" strokeWidth={1.7} />
              {importing ? t('castboard.plugins.importing') : t('castboard.plugins.import')}
            </Button>
          </div>

          <div className="divide-y divide-[hsl(var(--border))] overflow-hidden rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--panel))]">
            {plugins.map((plugin) => {
              const name = localizedText(plugin.name, language)
              const description = localizedText(plugin.description, language)
              return (
                <div className="flex items-center gap-3 px-4 py-3" key={plugin.id}>
                  <span className="grid h-8 w-8 shrink-0 place-items-center rounded-[8px] bg-[hsl(var(--panel-2))] text-[hsl(var(--text-secondary))]">
                    <Puzzle className="h-4 w-4" strokeWidth={1.65} />
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13.5px] font-medium text-[hsl(var(--text))]">{name}</span>
                      <span className="rounded-[5px] border border-[hsl(var(--border))] bg-[hsl(var(--panel-2))] px-1.5 py-[1px] text-[10.5px] font-medium text-[hsl(var(--text-secondary))]">
                        {t(`castboard.plugins.types.${plugin.type}`)}
                      </span>
                      <span className="text-[11.5px] text-[hsl(var(--muted))]">v{plugin.version}</span>
                    </div>
                    {description && <p className="mt-0.5 line-clamp-2 text-[12px] text-[hsl(var(--muted))]">{description}</p>}
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    {plugin.configSchema && (
                      <button
                        aria-label={t('castboard.plugins.configure', { name })}
                        className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[6px] text-[hsl(var(--muted))] transition-colors duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] disabled:pointer-events-none disabled:opacity-35"
                        disabled={pluginsBusy}
                        onClick={() => {
                          setConfigPlugin(plugin)
                          setConfigOpen(true)
                          setConfigSession((session) => session + 1)
                        }}
                        title={t('castboard.plugins.configure', { name })}
                        type="button"
                      >
                        <Settings className="h-4 w-4" strokeWidth={1.65} />
                      </button>
                    )}
                    <Switch
                      aria-label={t('castboard.plugins.toggle', { name })}
                      checked={plugin.enabled}
                      disabled={pluginsBusy}
                      onChange={(event) => { void handleTogglePlugin(plugin, event.target.checked) }}
                    />
                    <button
                      aria-label={t('castboard.plugins.delete')}
                      className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[6px] text-[hsl(var(--muted))] transition-colors duration-150 hover:bg-[hsl(var(--danger)/0.1)] hover:text-[hsl(var(--danger))] disabled:pointer-events-none disabled:opacity-35"
                      disabled={pluginsBusy}
                      onClick={() => setDeletePlugin(plugin)}
                      title={t('castboard.plugins.delete')}
                      type="button"
                    >
                      <Trash2 className="h-4 w-4" strokeWidth={1.65} />
                    </button>
                  </div>
                </div>
              )
            })}
            {!pluginsLoading && plugins.length === 0 && (
              <div className="flex min-h-[96px] items-center justify-center px-4 text-[13px] text-[hsl(var(--muted))]">
                {t('castboard.plugins.empty')}
              </div>
            )}
            {pluginsLoading && (
              <div className="flex min-h-[96px] items-center justify-center px-4 text-[12.5px] text-[hsl(var(--muted))]">
                {t('common.loading')}
              </div>
            )}
          </div>
        </section>
      </div>

      <Dialog className="w-[384px]" dismissible={false} open={Boolean(deletePlugin)}>
        {deletePlugin && (
          <>
            <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))]">{t('castboard.plugins.deleteTitle')}</h3>
            <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
              {t('castboard.plugins.deleteDescription', { name: localizedText(deletePlugin.name, language) })}
            </p>
            <div className="mt-5 flex justify-end gap-2">
              <Button disabled={actingPluginId === deletePlugin.id} onClick={() => setDeletePlugin(null)} variant="secondary">
                {t('common.cancel')}
              </Button>
              <Button disabled={actingPluginId === deletePlugin.id} onClick={() => { void handleDeletePlugin() }} variant="danger">
                {t('castboard.plugins.delete')}
              </Button>
            </div>
          </>
        )}
      </Dialog>

      {configPlugin && (
        <PluginConfigDialog
          language={language}
          key={configSession}
          onClose={() => setConfigOpen(false)}
          open={configOpen}
          plugin={configPlugin}
        />
      )}
    </div>
  )
}
