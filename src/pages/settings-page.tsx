import type { FormEvent, ReactNode } from 'react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { DndContext, PointerSensor, closestCenter, useSensor, useSensors, type DragEndEvent } from '@dnd-kit/core'
import { SortableContext, arrayMove, useSortable, verticalListSortingStrategy } from '@dnd-kit/sortable'
import { CSS } from '@dnd-kit/utilities'
import { z } from 'zod'
import { toast } from 'sonner'
import { Trans, useTranslation } from 'react-i18next'
import { GripVertical, Info, Key, Laptop, LoaderCircle, LogIn, LogOut, Moon, RefreshCw, Sun, X } from 'lucide-react'

import { AuthDialog } from '../components/auth-dialog'
import { DeviceDetailsDialog } from '../components/device-details-dialog'
import { UpdateDialog } from '../components/update-dialog'
import { Button } from '../components/ui/button'
import { Dialog } from '../components/ui/dialog'
import { Input } from '../components/ui/input'
import { Segmented } from '../components/ui/segmented'
import { Select } from '../components/ui/select'
import { Switch } from '../components/ui/switch'
import { readErrorMessage, useAppState } from '../hooks/use-app-state'
import { useToastOffset } from '../hooks/use-toast-offset'
import { buildTime, fallbackVersion, formatBuildTime, isReleaseBuild, projectUrl, readAppVersion } from '../lib/app-meta'
import { checkUpdate, getMusicProviders, listAvailableMusicProviders, updateMusicProviders } from '../lib/api'
import { getCloudLabel } from '../lib/device-display'
import type { AppSettings, AppUpdateRelease, DeviceInfo, MusicProviderConfig, MusicProviderMeta } from '../lib/types'
import { isBreakingVersionUpdate } from '../lib/update-policy'
import { DEFAULT_SERVER_URL, isValidServerUrl, normalizeServerUrl } from '../lib/server-url'
import { cn, formatPlatformName, isMacOS } from '../lib/utils'
import { resolveLanguage } from '../i18n'

export function SettingsPage() {
  const { settings, saveSettings, pickDownloadDirectory } = useAppState()

  return (
    <SettingsForm
      key={JSON.stringify(settings)}
      onPickDownloadDirectory={pickDownloadDirectory}
      onSave={saveSettings}
      settings={settings}
    />
  )
}

const SUPPORTED_LANGUAGES = [
  { code: 'en', labelKey: 'settings.languages.en' },
  { code: 'zh-CN', labelKey: 'settings.languages.zhCN' },
  { code: 'zh-TW', labelKey: 'settings.languages.zhTW' },
  { code: 'ja', labelKey: 'settings.languages.ja' },
  { code: 'ko', labelKey: 'settings.languages.ko' },
  { code: 'es', labelKey: 'settings.languages.es' },
  { code: 'de', labelKey: 'settings.languages.de' },
  { code: 'ru', labelKey: 'settings.languages.ru' },
] as const

interface SettingsFormProps {
  settings: AppSettings
  onSave: (settings: AppSettings) => Promise<void>
  onPickDownloadDirectory: () => Promise<string | null>
}

interface ProviderItem extends MusicProviderConfig {
  name: string
  implemented: boolean
}

function SettingsForm({ settings, onSave, onPickDownloadDirectory }: SettingsFormProps) {
  const { t, i18n } = useTranslation()
  const [form, setForm] = useState<AppSettings>(settings)
  const [providerItems, setProviderItems] = useState<ProviderItem[]>([])
  const [initialProviderItems, setInitialProviderItems] = useState<ProviderItem[]>([])
  const [providersLoading, setProvidersLoading] = useState(true)
  const [providersLoadError, setProvidersLoadError] = useState<string | null>(null)
  const [showNcmHelp, setShowNcmHelp] = useState(false)
  const [version, setVersion] = useState(fallbackVersion)
  const [checkingUpdate, setCheckingUpdate] = useState(false)
  const [availableUpdate, setAvailableUpdate] = useState<AppUpdateRelease | null>(null)
  const navigate = useNavigate()
  const developerTapRef = useRef({ count: 0, startedAt: 0 })
  const saveBarRef = useRef<HTMLDivElement>(null)
  const {
    setSettingsDirty,
    session,
    cloud,
    logout,
    theme,
    setTheme,
    device,
    devices,
    rotateDeviceKey,
  } = useAppState()
  const [showAuthDialog, setShowAuthDialog] = useState(false)
  const [showLogoutConfirm, setShowLogoutConfirm] = useState(false)
  const [loggingOut, setLoggingOut] = useState(false)
  const [logoutError, setLogoutError] = useState<string | null>(null)
  const [showLocalDetails, setShowLocalDetails] = useState(false)
  const [showRotateConfirm, setShowRotateConfirm] = useState(false)
  const [rotatingKey, setRotatingKey] = useState(false)
  const [rotateError, setRotateError] = useState<string | null>(null)
  const [pendingSettings, setPendingSettings] = useState<AppSettings | null>(null)
  const [saving, setSaving] = useState(false)

  const localDeviceInfo = useMemo<DeviceInfo | null>(() => {
    if (!device) return null
    const existing = devices.find((item) => item.deviceId === device.deviceId)
    if (existing) return existing
    return {
      deviceId: device.deviceId,
      name: device.name,
      type: device.deviceType,
      online: true,
      cloudAvailable: false,
      lastSeen: null,
      publicKey: '',
      publicKeyUpdatedAt: null,
      localIp: null,
      localPort: null,
      lanAvailable: true,
      lanState: 'alive',
      activeRoute: null,
      deviceSources: ['local'],
      trustedByLan: false,
      trustedByCloud: false,
      securityState: 'verified',
    }
  }, [device, devices])

  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 6 } }))
  const formDirty = useMemo(() => JSON.stringify(form) !== JSON.stringify(settings), [form, settings])
  const providersDirty = useMemo(
    () => serializeProviderItems(providerItems) !== serializeProviderItems(initialProviderItems),
    [initialProviderItems, providerItems],
  )
  const isDirty = formDirty || providersDirty
  // Once the save bar has faded out it collapses (zero height, clipped) so it leaves no blank
  // space or extra scroll at the end of the page; it expands again as soon as there are changes.
  const [saveBarCollapsed, setSaveBarCollapsed] = useState(!isDirty)
  if (isDirty && saveBarCollapsed) setSaveBarCollapsed(false)
  const requiredUpdate =
    availableUpdate != null &&
    isReleaseBuild &&
    availableUpdate.assets.length > 0 &&
    isBreakingVersionUpdate(availableUpdate.version, version)

  useToastOffset(saveBarRef, { active: isDirty, extraGap: 24 })

  const settingsSchema = useMemo(() => z.object({
    serverUrl: z.string().refine(isValidServerUrl, { message: t('settings.validation.serverUrl') }),
    autoStart: z.boolean(),
    startMinimized: z.boolean(),
    downloadPath: z.string().min(1, t('settings.validation.downloadPath')),
    autoAcceptFileOffers: z.boolean(),
    developerEnabled: z.boolean(),
    recordTraffic: z.boolean(),
    cliControlEnabled: z.boolean(),
    cliControlAllowBrowser: z.boolean(),
    cliControlAllowRemote: z.boolean(),
    language: z.string().min(1),
  }), [t])

  useEffect(() => {
    setSettingsDirty(isDirty)

    return () => {
      setSettingsDirty(false)
    }
  }, [isDirty, setSettingsDirty])

  useEffect(() => {
    let cancelled = false

    void readAppVersion().then((nextVersion) => {
      if (!cancelled) {
        setVersion(nextVersion)
      }
    })

    return () => {
      cancelled = true
    }
  }, [])

  useEffect(() => {
    let cancelled = false

    async function loadProviders() {
      setProvidersLoading(true)
      setProvidersLoadError(null)
      try {
        const [available, configured] = await Promise.all([
          listAvailableMusicProviders(),
          getMusicProviders(),
        ])
        if (cancelled) return
        const merged = mergeProviders(available, configured)
        setProviderItems(merged)
        setInitialProviderItems(merged)
      } catch (error) {
        if (!cancelled) {
          setProvidersLoadError(readErrorMessage(error))
        }
      } finally {
        if (!cancelled) {
          setProvidersLoading(false)
        }
      }
    }

    void loadProviders()

    return () => {
      cancelled = true
    }
  }, [])

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const parsed = settingsSchema.safeParse(form)
    if (!parsed.success) {
      toast.error(parsed.error.issues[0]?.message ?? t('settings.validation.incomplete'))
      return
    }
    if (saving) return
    if (session && normalizeServerUrl(parsed.data.serverUrl) !== normalizeServerUrl(settings.serverUrl)) {
      setPendingSettings(parsed.data)
      return
    }
    await persistSettings(parsed.data)
  }

  async function persistSettings(nextSettings: AppSettings) {
    setSaving(true)
    try {
      if (formDirty) {
        await onSave(nextSettings)
      }
      if (providersDirty) {
        const providers = normalizeProviderPriorities(providerItems).map(({ id, enabled, priority }) => ({
          id,
          enabled,
          priority,
        }))
        await updateMusicProviders(providers)
        const nextItems = normalizeProviderPriorities(providerItems)
        setProviderItems(nextItems)
        setInitialProviderItems(nextItems)
      }
      toast.success(i18n.t('settings.saveSuccess'))
    } catch (e) {
      toast.error(readErrorMessage(e))
    } finally {
      setSaving(false)
      setPendingSettings(null)
    }
  }

  function handleDiscardChanges() {
    setForm(settings)
    setProviderItems(initialProviderItems)
  }

  function handleLanguageChange(language: string) {
    const resolved = resolveLanguage(language)
    setForm((current) => ({ ...current, language: resolved }))
  }

  async function handleVersionClick() {
    if (settings.developerEnabled) return
    const now = Date.now()
    const taps = developerTapRef.current
    if (now - taps.startedAt > 3_000) {
      taps.count = 0
      taps.startedAt = now
    }
    if (taps.count === 0) taps.startedAt = now
    taps.count += 1
    if (taps.count >= 5) {
      taps.count = 0
      await onSave({ ...settings, developerEnabled: true })
      toast.success(t('developer.enabledConfirmation'))
      return
    }
    if (taps.count >= 2) {
      toast(t('developer.moreTaps', { count: 5 - taps.count }))
    }
  }

  async function handleCheckUpdate() {
    setCheckingUpdate(true)
    try {
      const update = await checkUpdate()
      if (!update) {
        toast.success(t('updates.upToDate'))
        return
      }

      setAvailableUpdate(update)
    } catch {
      toast.error(t('updates.checkFailed'))
    } finally {
      setCheckingUpdate(false)
    }
  }

  function handleProviderDragEnd(event: DragEndEvent) {
    const { active, over } = event
    if (!over || active.id === over.id) return

    setProviderItems((current) => {
      const oldIndex = current.findIndex((item) => item.id === active.id)
      const newIndex = current.findIndex((item) => item.id === over.id)
      if (oldIndex < 0 || newIndex < 0) return current
      return normalizeProviderPriorities(arrayMove(current, oldIndex, newIndex))
    })
  }

  async function handleConfirmLogout() {
    setLoggingOut(true)
    setLogoutError(null)
    try {
      await logout()
      setShowLogoutConfirm(false)
      navigate('/devices')
    } catch (err) {
      setLogoutError(readErrorMessage(err))
    } finally {
      setLoggingOut(false)
    }
  }

  async function handleConfirmRotate() {
    if (!device) return
    setRotatingKey(true)
    setRotateError(null)
    try {
      await rotateDeviceKey(device.deviceId)
      setShowRotateConfirm(false)
      toast.success(t('devices.rotateSuccess'))
    } catch (requestError) {
      const msg = readErrorMessage(requestError)
      setRotateError(msg)
      toast.error(msg)
    } finally {
      setRotatingKey(false)
    }
  }

  function handleProviderToggle(id: string, enabled: boolean) {
    setProviderItems((current) =>
      normalizeProviderPriorities(
        current.map((item) =>
          item.id === id ? { ...item, enabled: item.implemented && enabled } : item,
        ),
      ),
    )
  }

  const languageOptions = useMemo(
    () => SUPPORTED_LANGUAGES.map((lang) => ({ value: lang.code, label: t(lang.labelKey) })),
    [t],
  )

  // No bottom padding: the sticky save bar reserves its own space in the flow.
  return (
    <div className="colink-page-container relative">
      <UpdateDialog
        update={availableUpdate}
        required={requiredUpdate}
        onClose={() => {
          if (!requiredUpdate) {
            setAvailableUpdate(null)
          }
        }}
      />

      <form id="settings-form" onSubmit={handleSubmit}>
        <div className="colink-grid2">
          {/* Left column: Account / General / About */}
          <div>
            <Section title={t('settings.account')}>
              <Row
                action={
                  session ? (
                    <Button
                      onClick={() => {
                        setLogoutError(null)
                        setShowLogoutConfirm(true)
                      }}
                      variant="secondary"
                    >
                      <LogOut className="h-3.5 w-3.5" />
                      {t('nav.logout')}
                    </Button>
                  ) : (
                    <Button onClick={() => setShowAuthDialog(true)} variant="primary">
                      <LogIn className="h-3.5 w-3.5" />
                      {t('auth.login')}
                    </Button>
                  )
                }
                description={
                  session ? (
                    <span className="inline-flex items-center gap-1.5">
                      <span
                        className={cn(
                          'inline-block h-1.5 w-1.5 rounded-full',
                          cloud.connected
                            ? 'bg-[hsl(var(--success))]'
                            : cloud.state === 'connecting' || cloud.state === 'reconnecting'
                              ? 'bg-[hsl(var(--warning))]'
                              : 'bg-[hsl(var(--danger))]',
                        )}
                      />
                      <span>{getCloudLabel(cloud.state, cloud.attempt, t)}</span>
                    </span>
                  ) : undefined
                }
                title={session ? (session.username || session.userId) : t('cloud.notLoggedIn')}
              />
            </Section>

            <Section title={t('settings.general')}>
              <StackRow label={t('settings.serverUrl')} tip={t('settings.serverTip')}>
                <div className="flex gap-2">
                  <Input
                    className="flex-1"
                    disabled={saving}
                    onChange={(event) => setForm((current) => ({ ...current, serverUrl: event.target.value }))}
                    value={form.serverUrl}
                  />
                  <Button
                    disabled={saving}
                    onClick={() => setForm((current) => ({ ...current, serverUrl: DEFAULT_SERVER_URL }))}
                    type="button"
                    variant="secondary"
                  >
                    {t('settings.useOfficialServer')}
                  </Button>
                </div>
              </StackRow>

              <StackRow label={t('settings.downloadPath')} tip={t('settings.downloadPathTip')}>
                <div className="flex gap-2">
                  <Input
                    className="flex-1"
                    onChange={(e) => setForm((c) => ({ ...c, downloadPath: e.target.value }))}
                    value={form.downloadPath}
                  />
                  <Button
                    onClick={async () => {
                      const p = await onPickDownloadDirectory()
                      if (p) setForm((c) => ({ ...c, downloadPath: p }))
                    }}
                    type="button"
                    variant="secondary"
                  >
                    {t('settings.select')}
                  </Button>
                </div>
              </StackRow>

              <Row
                action={
                  <Select
                    ariaLabel={t('settings.language')}
                    className="min-w-[150px]"
                    onValueChange={handleLanguageChange}
                    options={languageOptions}
                    value={resolveLanguage(form.language || i18n.language)}
                  />
                }
                description={t('settings.languageTip')}
                title={t('settings.language')}
              />

              <Row
                action={
                  <Segmented
                    ariaLabel={t('theme.title')}
                    onChange={(next) => setTheme(next)}
                    options={[
                      { value: 'light', label: t('theme.light'), icon: Sun },
                      { value: 'dark', label: t('theme.dark'), icon: Moon },
                      { value: 'auto', label: t('theme.auto'), icon: Laptop },
                    ]}
                    size="sm"
                    value={theme}
                  />
                }
                description={t('theme.subtitle')}
                title={t('theme.title')}
              />
            </Section>

            <Section title={t('settings.about')}>
              <Row
                action={
                  <div className="flex items-center gap-2.5">
                    <button
                      className="text-[12.5px] font-medium text-[hsl(var(--text))] transition-colors hover:text-[hsl(var(--text-secondary))]"
                      onClick={() => { void handleVersionClick() }}
                      type="button"
                    >
                      {version}
                    </button>
                    <Button disabled={checkingUpdate} onClick={handleCheckUpdate} size="sm" variant="secondary">
                      <RefreshCw className={cn('h-3.5 w-3.5', checkingUpdate && 'animate-spin')} />
                      {checkingUpdate ? t('updates.checking') : t('updates.check')}
                    </Button>
                  </div>
                }
                title={t('settings.version')}
              />
              <Row
                action={<span className="text-[12.5px] text-[hsl(var(--text-secondary))]">{formatBuildTime(buildTime)}</span>}
                title={t('settings.buildTime')}
              />
              <Row
                action={<span className="break-all text-right text-[12.5px] text-[hsl(var(--text-secondary))]">{projectUrl}</span>}
                title={t('settings.projectUrl')}
              />
            </Section>
          </div>

          {/* Right column: Local Device / Behavior / Music Providers */}
          <div>
            {device && (
              <Section title={t('settings.localDevice')}>
                <Row
                  action={
                    <div className="flex shrink-0 items-center gap-2">
                      <Button onClick={() => setShowLocalDetails(true)} size="sm" variant="secondary">
                        <Info className="h-3.5 w-3.5" />
                        {t('devices.details')}
                      </Button>
                      <Button
                        disabled={rotatingKey}
                        onClick={() => {
                          setRotateError(null)
                          setShowRotateConfirm(true)
                        }}
                        size="sm"
                        variant="secondary"
                      >
                        <Key className="h-3.5 w-3.5" />
                        {rotatingKey ? t('devices.rotating') : t('devices.rotateKey')}
                      </Button>
                    </div>
                  }
                  description={formatPlatformName(device.deviceType, t)}
                  title={device.name}
                />
              </Section>
            )}

            <Section title={t('settings.behavior')}>
              {isReleaseBuild && (
                <SwitchRow
                  checked={form.autoStart}
                  label={t('settings.autoStart')}
                  onChange={(v) => setForm((c) => ({ ...c, autoStart: v }))}
                />
              )}
              <SwitchRow
                checked={form.startMinimized}
                label={t('settings.startMinimized')}
                onChange={(v) => setForm((c) => ({ ...c, startMinimized: v }))}
              />
              <SwitchRow
                checked={form.autoAcceptFileOffers}
                label={t('settings.autoAcceptFileOffers')}
                onChange={(v) => setForm((c) => ({ ...c, autoAcceptFileOffers: v }))}
              />
              <SwitchRow
                checked={form.cliControlEnabled}
                label={t('settings.cliControl')}
                tip={t('settings.cliControlTip')}
                onChange={(v) => setForm((c) => ({ ...c, cliControlEnabled: v }))}
              />
              {form.cliControlEnabled && (
                <>
                  <SwitchRow
                    checked={form.cliControlAllowBrowser}
                    label={t('settings.cliControlAllowBrowser')}
                    tip={t('settings.cliControlAllowBrowserTip')}
                    onChange={(v) => setForm((c) => ({ ...c, cliControlAllowBrowser: v }))}
                  />
                  <SwitchRow
                    checked={form.cliControlAllowRemote}
                    label={t('settings.cliControlAllowRemote')}
                    tip={t('settings.cliControlAllowRemoteTip')}
                    onChange={(v) => setForm((c) => ({ ...c, cliControlAllowRemote: v }))}
                  />
                </>
              )}
            </Section>

            <Section description={t('nowPlaying.description')} title={t('nowPlaying.title')}>
              {providersLoading && (
                <div className="flex min-h-[72px] items-center justify-center px-4 text-[13px] text-[hsl(var(--muted))]">
                  {t('common.loading')}
                </div>
              )}

              {!providersLoading && providersLoadError && (
                <div className="px-4 py-3 text-[13px] text-[hsl(var(--danger))]">
                  {providersLoadError}
                </div>
              )}

              {!providersLoading && !providersLoadError && providerItems.length === 0 && (
                <div className="flex min-h-[72px] items-center justify-center px-4 text-[13px] text-[hsl(var(--muted))]">
                  {t('nowPlaying.empty')}
                </div>
              )}

              {!providersLoading && !providersLoadError && providerItems.length > 0 && (
                <DndContext collisionDetection={closestCenter} onDragEnd={handleProviderDragEnd} sensors={sensors}>
                  <SortableContext items={providerItems.map((item) => item.id)} strategy={verticalListSortingStrategy}>
                    {providerItems.map((item, index) => (
                      <ProviderRow
                        isFirst={index === 0}
                        isLast={index === providerItems.length - 1}
                        item={item}
                        key={item.id}
                        onShowNcmHelp={() => setShowNcmHelp(true)}
                        onToggle={handleProviderToggle}
                      />
                    ))}
                  </SortableContext>
                </DndContext>
              )}
            </Section>
          </div>
        </div>
      </form>

      {/* Floating save bar (.savebar) */}
      <div
        className={cn(
          'pointer-events-none sticky bottom-0 z-[6] pt-3 transition-[transform,opacity] duration-[360ms] ease-[var(--ease-out)]',
          isDirty ? 'translate-y-0 opacity-100' : 'translate-y-6 opacity-0',
          saveBarCollapsed && 'h-0 overflow-hidden pt-0',
        )}
        onTransitionEnd={(event) => {
          if (event.target === event.currentTarget && !isDirty) setSaveBarCollapsed(true)
        }}
      >
        <div
          className={cn(
            'flex items-center gap-2 rounded-[10px] border border-[hsl(var(--border))] bg-[hsl(var(--elev))] py-2.5 pl-4 pr-3 [box-shadow:var(--shadow-toast)]',
            isDirty ? 'pointer-events-auto' : 'pointer-events-none',
          )}
          ref={saveBarRef}
        >
          <span className="flex-1 text-[13px] font-medium text-[hsl(var(--text))]">
            {t('settings.unsavedChangesTitle')}
          </span>
          <Button disabled={saving || !isDirty} onClick={handleDiscardChanges} type="button" variant="secondary">
            {t('settings.discardChanges')}
          </Button>
          <Button disabled={saving || !isDirty} form="settings-form" type="submit" variant="primary">
            {saving && <LoaderCircle className="h-3.5 w-3.5 animate-spin" />}
            {t('common.save')}
          </Button>
        </div>
      </div>

      {/* Switch server confirmation dialog */}
      <Dialog
        className="w-[384px] px-5 pb-4 pt-5"
        dismissible={false}
        open={Boolean(pendingSettings)}
      >
        {pendingSettings && (
          <>
            <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))]" id="switch-server-title">
              {t('settings.switchServerTitle')}
            </h3>
            <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]" id="switch-server-message">
              {t('settings.switchServerMessage')}
            </p>
            <div className="mt-5 flex items-center justify-end gap-2">
              <Button disabled={saving} onClick={() => setPendingSettings(null)} variant="secondary">
                {t('common.cancel')}
              </Button>
              <Button disabled={saving} onClick={() => void persistSettings(pendingSettings)} variant="primary">
                {t('common.confirm')}
              </Button>
            </div>
          </>
        )}
      </Dialog>

      <NcmHelpDialog onClose={() => setShowNcmHelp(false)} open={showNcmHelp} />

      <AuthDialog open={showAuthDialog} onClose={() => setShowAuthDialog(false)} />

      <Dialog className="w-[384px] px-5 pb-4 pt-5" dismissible={false} open={showLogoutConfirm}>
        <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">{t('nav.logout')}</h3>
        <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
          {t('auth.logoutConfirmDesc')}
        </p>
        {logoutError && (
          <div className="mt-4 rounded-lg border border-[hsl(var(--danger)/0.15)] bg-[hsl(var(--danger)/0.08)] px-3.5 py-2.5 text-[12px] text-[hsl(var(--danger))]">
            {logoutError}
          </div>
        )}
        <div className="mt-5 flex items-center justify-end gap-2">
          <Button disabled={loggingOut} onClick={() => setShowLogoutConfirm(false)} variant="secondary">
            {t('common.cancel')}
          </Button>
          <Button disabled={loggingOut} onClick={() => void handleConfirmLogout()} variant="danger">
            {loggingOut ? t('nav.logout') : t('common.confirm')}
          </Button>
        </div>
      </Dialog>

      {localDeviceInfo && (
        <DeviceDetailsDialog
          device={localDeviceInfo}
          isLocalDevice
          onClose={() => setShowLocalDetails(false)}
          open={showLocalDetails}
        />
      )}

      <Dialog className="w-[384px] px-5 pb-4 pt-5" dismissible={false} open={showRotateConfirm}>
        <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">
          {t('devices.rotateConfirmTitle')}
        </h3>
        <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
          {t('devices.rotateConfirmDesc', { name: device?.name ?? '' })}
        </p>
        {rotateError && (
          <div className="mt-4 rounded-lg border border-[hsl(var(--danger)/0.15)] bg-[hsl(var(--danger)/0.08)] px-3.5 py-2.5 text-[12px] text-[hsl(var(--danger))]">
            {rotateError}
          </div>
        )}
        <div className="mt-5 flex items-center justify-end gap-2">
          <Button
            disabled={rotatingKey}
            onClick={() => {
              setShowRotateConfirm(false)
              setRotateError(null)
            }}
            variant="secondary"
          >
            {t('common.cancel')}
          </Button>
          <Button disabled={rotatingKey} onClick={() => void handleConfirmRotate()} variant="primary">
            {rotatingKey ? t('devices.rotating') : t('devices.rotateConfirmBtn')}
          </Button>
        </div>
      </Dialog>
    </div>
  )
}

function NcmHelpDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useTranslation()

  return (
    <Dialog
      className="w-[512px] max-w-[calc(100vw-48px)] px-5 pb-4 pt-5"
      onClose={onClose}
      open={open}
    >
      <div className="flex items-center justify-between gap-3">
        <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">
          {t('nowPlaying.ncmHelpTitle')}
        </h3>
        <button
          className="grid h-7 w-7 shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-colors hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))]"
          onClick={onClose}
          title={t('common.close')}
          type="button"
        >
          <X className="h-4 w-4" strokeWidth={1.6} />
        </button>
      </div>
      <p className="mt-3.5 whitespace-pre-line break-words text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
        <Trans
          components={{
            code: <code className="whitespace-nowrap rounded bg-[hsl(var(--panel-2))] px-1.5 py-0.5 font-mono text-[12px] text-[hsl(var(--text))]" />,
          }}
          i18nKey={isMacOS ? 'nowPlaying.ncmHelpMessageMac' : 'nowPlaying.ncmHelpMessage'}
        />
      </p>
      <div className="mt-5 flex items-center justify-end gap-2">
        <Button onClick={onClose} variant="primary">
          {t('common.confirm')}
        </Button>
      </div>
    </Dialog>
  )
}

function ProviderRow({
  isFirst,
  isLast,
  item,
  onShowNcmHelp,
  onToggle,
}: {
  isFirst: boolean
  isLast: boolean
  item: ProviderItem
  onShowNcmHelp: () => void
  onToggle: (id: string, enabled: boolean) => void
}) {
  const { t } = useTranslation()
  const {
    attributes,
    listeners,
    setNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({ id: item.id })

  return (
    <div
      className={cn(
        'flex min-h-[52px] items-center gap-3 px-4 py-2.5 transition-[box-shadow,background-color] duration-200',
        !isFirst && 'border-t border-[hsl(var(--border))]',
        isFirst && !isDragging && 'rounded-t-[10px]',
        isLast && !isDragging && 'rounded-b-[10px]',
        isDragging && 'relative z-[3] rounded-[8px] bg-[hsl(var(--elev))] [box-shadow:var(--shadow-pop)]',
        !item.implemented && 'opacity-60',
      )}
      ref={setNodeRef}
      style={{
        transform: CSS.Transform.toString(transform),
        transition,
      }}
    >
      <button
        {...attributes}
        {...listeners}
        aria-label={item.name}
        className="grid h-7 w-[22px] -ml-1.5 shrink-0 cursor-grab touch-none place-items-center text-[hsl(var(--muted))] hover:text-[hsl(var(--text))] active:cursor-grabbing"
        type="button"
      >
        <GripVertical className="h-4 w-4" strokeWidth={1.6} />
      </button>

      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-2">
          <span className="truncate text-[13.5px] font-medium text-[hsl(var(--text))]">
            {t(providerNameKey(item.id), { defaultValue: item.name })}
          </span>
          {!item.implemented && (
            <span className="shrink-0 rounded-[4px] bg-[hsl(var(--panel-2))] px-1.5 py-0.5 text-[11px] font-medium text-[hsl(var(--muted))]">
              {t('nowPlaying.unsupportedSystem')}
            </span>
          )}
        </div>
        {item.id === 'ncm' && item.implemented && (
          <button
            className="mt-0.5 text-[12px] text-[hsl(var(--text))] underline decoration-[hsl(var(--border-strong))] underline-offset-[3px] transition-colors hover:decoration-[hsl(var(--text-secondary))]"
            onClick={onShowNcmHelp}
            type="button"
          >
            {t('nowPlaying.ncmHelpLink')}
          </button>
        )}
      </div>

      <Switch
        aria-label={item.name}
        checked={item.enabled}
        disabled={!item.implemented}
        onChange={(event) => onToggle(item.id, event.target.checked)}
      />
    </div>
  )
}

function mergeProviders(available: MusicProviderMeta[], configured: MusicProviderConfig[]) {
  const metaById = new Map(available.map((item) => [item.id, item]))
  const configuredById = new Map(configured.map((item) => [item.id, item]))
  const ordered: ProviderItem[] = []

  for (const config of [...configured].sort((a, b) => a.priority - b.priority)) {
    const meta = metaById.get(config.id)
    if (!meta) continue
    ordered.push({
      id: meta.id,
      name: meta.name,
      implemented: meta.implemented,
      enabled: meta.implemented && config.enabled,
      priority: ordered.length,
    })
  }

  for (const meta of available) {
    if (configuredById.has(meta.id)) continue
    ordered.push({
      id: meta.id,
      name: meta.name,
      implemented: meta.implemented,
      enabled: false,
      priority: ordered.length,
    })
  }

  return normalizeProviderPriorities(ordered)
}

function normalizeProviderPriorities<T extends MusicProviderConfig>(items: T[]) {
  return items.map((item, index) => ({ ...item, priority: index }))
}

function serializeProviderItems(items: ProviderItem[]) {
  return JSON.stringify(items.map(({ id, enabled, priority }) => ({ id, enabled, priority })))
}

function providerNameKey(id: string) {
  return `nowPlaying.providers.${id}`
}

function Section({ title, description, children }: { title: string; description?: string; children: ReactNode }) {
  return (
    <section className="mb-6">
      <h2 className="mb-2 ml-0.5 text-[13px] font-semibold text-[hsl(var(--text-secondary))]">{title}</h2>
      {description && (
        <p className="-mt-1 mb-2.5 ml-0.5 max-w-[46em] text-[12.5px] text-[hsl(var(--muted))]">{description}</p>
      )}
      <div className="rounded-[10px] border border-[hsl(var(--border))]">{children}</div>
    </section>
  )
}

function Row({ title, description, action }: { title: string; description?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex min-h-[52px] items-center gap-3.5 border-t border-[hsl(var(--border))] px-4 py-2.5 first:border-t-0">
      <div className="min-w-0 flex-1">
        <div className="truncate text-[13.5px] font-medium text-[hsl(var(--text))]">{title}</div>
        {description && <div className="mt-0.5 text-[12px] text-[hsl(var(--muted))]">{description}</div>}
      </div>
      {action && <div className="shrink-0">{action}</div>}
    </div>
  )
}

function StackRow({ label, tip, children }: { label: string; tip?: string; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-2 border-t border-[hsl(var(--border))] px-4 py-3 first:border-t-0">
      <div>
        <div className="text-[13.5px] font-medium text-[hsl(var(--text))]">{label}</div>
        {tip && <div className="mt-0.5 text-[12px] text-[hsl(var(--muted))]">{tip}</div>}
      </div>
      {children}
    </div>
  )
}

function SwitchRow({
  label,
  tip,
  checked,
  onChange,
}: {
  label: string
  tip?: string
  checked: boolean
  onChange: (v: boolean) => void
}) {
  return (
    <Row
      action={<Switch checked={checked} onChange={(e) => onChange(e.target.checked)} />}
      description={tip}
      title={label}
    />
  )
}
