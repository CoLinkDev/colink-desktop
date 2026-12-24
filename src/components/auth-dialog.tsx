import type { FormEvent, ReactNode } from 'react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { LoaderCircle, TriangleAlert, X } from 'lucide-react'
import { toast } from 'sonner'
import { z } from 'zod'
import { useTranslation } from 'react-i18next'

import { readErrorMessage, useAppState } from '../hooks/use-app-state'
import { hasProtocolCode, isNetworkError } from '../lib/command-error'
import { getSavedLogin, saveSavedLogin } from '../lib/api'
import { DEFAULT_SERVER_URL, normalizeServerUrl } from '../lib/server-url'
import { Button } from './ui/button'
import { Checkbox } from './ui/checkbox'
import { Dialog } from './ui/dialog'
import { Input } from './ui/input'
import { Segmented } from './ui/segmented'

interface AuthDialogProps {
  open: boolean
  onClose: () => void
}

export function AuthDialog({ open, onClose }: AuthDialogProps) {
  const { t } = useTranslation()
  const { bootstrapError, login, register, session, settings } = useAppState()
  const [mode, setMode] = useState<'login' | 'register'>('login')
  const [serverUrl, setServerUrl] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [submitting, setSubmitting] = useState(false)
  const [deviceLimitOpen, setDeviceLimitOpen] = useState(false)
  // Set once the user types into the form (saved-credential prefill does not count); clicking
  // outside / Escape only dismiss an untouched form so typed input is never lost by accident.
  const [edited, setEdited] = useState(false)
  const [form, setForm] = useState({
    identifier: '',
    password: '',
  })
  const [rememberPassword, setRememberPassword] = useState(true)
  const [credentialsLoading, setCredentialsLoading] = useState(true)
  const [serverExpanded, setServerExpanded] = useState(false)
  const credentialRequest = useRef(0)
  const normalizedServerUrl = normalizeServerUrl(serverUrl)
  const [registerForm, setRegisterForm] = useState({
    email: '',
    username: '',
    password: '',
    confirmPassword: '',
  })

  const loginSchema = useMemo(
    () =>
      z.object({
        identifier: z.string().min(1, t('auth.validation.identifier')),
        password: z.string().min(1, t('auth.validation.password')),
      }),
    [t],
  )

  const registerSchema = useMemo(
    () =>
      z
        .object({
          email: z.email(t('auth.validation.emailFormat')),
          username: z
            .string()
            .min(3, t('auth.validation.usernameLength'))
            .max(32, t('auth.validation.usernameMaxLength')),
          password: z.string().min(8, t('auth.validation.passwordLength')),
          confirmPassword: z.string().min(1, t('auth.validation.confirmPasswordRequired')),
        })
        .refine((value) => value.password === value.confirmPassword, {
          message: t('auth.validation.passwordMismatch'),
          path: ['confirmPassword'],
        }),
    [t],
  )

  useEffect(() => {
    credentialRequest.current += 1
    setServerUrl(settings.serverUrl)
    setForm({ identifier: '', password: '' })
    setRegisterForm({ email: '', username: '', password: '', confirmPassword: '' })
    setRememberPassword(true)
    setMode('login')
    setError(null)
    setDeviceLimitOpen(false)
    setEdited(false)
  }, [open, settings.serverUrl])

  useEffect(() => {
    if (session && open && !submitting) onClose()
  }, [onClose, open, session, submitting])

  useEffect(() => {
    if (!open) return
    const request = ++credentialRequest.current
    let disposed = false
    setForm({ identifier: '', password: '' })
    setRememberPassword(true)
    setCredentialsLoading(Boolean(normalizedServerUrl))
    if (normalizedServerUrl) {
      void getSavedLogin(normalizedServerUrl).then((saved) => {
        if (disposed || request !== credentialRequest.current) return
        setForm({ identifier: saved?.identifier ?? '', password: saved?.password ?? '' })
        setRememberPassword(saved?.rememberPassword ?? true)
      }).catch(() => {
        // Missing or unavailable credentials must never prevent authentication.
      }).finally(() => {
        if (!disposed && request === credentialRequest.current) setCredentialsLoading(false)
      })
    }
    return () => { disposed = true }
  }, [open, normalizedServerUrl])

  function changeServerUrl(value: string) {
    if (normalizeServerUrl(value) !== normalizedServerUrl) {
      credentialRequest.current += 1
      setForm({ identifier: '', password: '' })
      setRegisterForm({ email: '', username: '', password: '', confirmPassword: '' })
      setRememberPassword(true)
      setCredentialsLoading(Boolean(normalizeServerUrl(value)))
    }
    setServerUrl(value)
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (submitting || credentialsLoading) return
    setError(null)

    if (!serverUrl.trim()) {
      setError(t('auth.serverRequired'))
      return
    }
    const normalizedServerUrl = normalizeServerUrl(serverUrl)
    if (!normalizedServerUrl) {
      setError(t('settings.validation.serverUrl'))
      return
    }

    setSubmitting(true)
    try {
      if (mode === 'login') {
        const parsed = loginSchema.safeParse(form)
        if (!parsed.success) {
          setError(parsed.error.issues[0]?.message ?? t('auth.formIncomplete'))
          return
        }
        await login({ ...parsed.data, serverUrl: normalizedServerUrl })
        await saveSavedLogin(normalizedServerUrl, {
          identifier: parsed.data.identifier,
          password: rememberPassword ? parsed.data.password : null,
          rememberPassword,
        })
      } else {
        const parsed = registerSchema.safeParse(registerForm)
        if (!parsed.success) {
          setError(parsed.error.issues[0]?.message ?? t('auth.formIncomplete'))
          return
        }
        await register({
          serverUrl: normalizedServerUrl,
          email: parsed.data.email,
          username: parsed.data.username,
          password: parsed.data.password,
        })
        await saveSavedLogin(normalizedServerUrl, {
          identifier: parsed.data.email,
          password: rememberPassword ? parsed.data.password : null,
          rememberPassword,
        })
      }

      onClose()
    } catch (requestError) {
      if (hasProtocolCode(requestError, 2001)) {
        setDeviceLimitOpen(true)
      } else if (mode === 'login' && hasProtocolCode(requestError, 1010)) {
        toast.error(t('auth.invalidCredentials'))
      } else if (mode === 'register' && hasProtocolCode(requestError, 1001)) {
        toast.error(t('auth.emailRegistered'))
      } else if (mode === 'register' && hasProtocolCode(requestError, 1004)) {
        toast.error(t('auth.usernameTaken'))
      } else if (isNetworkError(requestError)) {
        toast.error(t('auth.serverUnreachable'))
      } else {
        toast.error(readErrorMessage(requestError))
      }
    } finally {
      setSubmitting(false)
    }
  }

  const isOfficialServer = normalizeServerUrl(serverUrl) === normalizeServerUrl(DEFAULT_SERVER_URL)
  const hasServerError = Boolean(error && (error === t('auth.serverRequired') || error === t('settings.validation.serverUrl')))
  const showServerEditor = serverExpanded || !isOfficialServer || hasServerError
  const serverSummary = (() => {
    const candidate = normalizedServerUrl || serverUrl.trim()
    if (!candidate) return '—'
    try {
      return new URL(candidate).host || candidate
    } catch {
      return candidate
    }
  })()

  return (
    <>
      <Dialog className="w-[400px] px-6 pb-5 pt-5" dismissible={!submitting && !edited} onClose={onClose} open={open}>
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <h3 className="font-display text-[16px] font-semibold text-[hsl(var(--text))] select-none">{t('auth.title')}</h3>
            <p className="mt-0.5 text-[12.5px] text-[hsl(var(--muted))]">{t('auth.subtitle')}</p>
          </div>
          <button
            className="grid h-7 w-7 shrink-0 place-items-center rounded-[6px] text-[hsl(var(--muted))] transition-colors duration-150 hover:bg-[hsl(var(--hover))] hover:text-[hsl(var(--text))] disabled:opacity-45"
            disabled={submitting}
            onClick={onClose}
            title={t('common.close')}
            type="button"
          >
            <X className="h-4 w-4" strokeWidth={1.65} />
          </button>
        </div>

        <div className="mt-4">
          <Segmented
            ariaLabel={t('auth.title')}
            className="flex w-full"
            disabled={submitting}
            onChange={(nextMode) => {
              setMode(nextMode)
              setError(null)
            }}
            options={[
              { value: 'login', label: t('auth.login') },
              { value: 'register', label: t('auth.register') },
            ]}
            value={mode}
          />
        </div>

        {(bootstrapError || error) && (
          <div className="mt-4 flex items-start gap-2 rounded-[8px] bg-[hsl(var(--danger)/0.08)] px-3 py-2.5 text-[12.5px] leading-[1.45] text-[hsl(var(--danger))]">
            <TriangleAlert className="mt-[2px] h-3.5 w-3.5 shrink-0" strokeWidth={1.8} />
            <span className="min-w-0 break-words">{error ?? bootstrapError}</span>
          </div>
        )}

        <form className="mt-4" onInput={() => setEdited(true)} onSubmit={handleSubmit}>
          {/* Compact server summary with collapsible inline editor */}
          <div className="rounded-[8px] border border-[hsl(var(--border))] bg-[hsl(var(--panel-2)/0.5)] px-3 py-2">
            <div className="flex items-center justify-between gap-2 text-[12.5px]">
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="shrink-0 text-[hsl(var(--muted))]">{t('auth.server')}</span>
                <span className="min-w-0 truncate text-[hsl(var(--text))]">{serverSummary}</span>
              </span>
              {isOfficialServer && !hasServerError ? (
                <button
                  className="shrink-0 whitespace-nowrap text-[12px] font-medium text-[hsl(var(--text-secondary))] transition-colors duration-150 hover:text-[hsl(var(--text))] disabled:opacity-45"
                  disabled={submitting}
                  onClick={() => setServerExpanded((current) => !current)}
                  type="button"
                >
                  {serverExpanded ? t('auth.hideServer') : t('auth.changeServer')}
                </button>
              ) : !isOfficialServer ? (
                <button
                  className="shrink-0 whitespace-nowrap text-[12px] font-medium text-[hsl(var(--text-secondary))] transition-colors duration-150 hover:text-[hsl(var(--text))] disabled:opacity-45"
                  disabled={submitting}
                  onClick={() => changeServerUrl(DEFAULT_SERVER_URL)}
                  type="button"
                >
                  {t('settings.useOfficialServer')}
                </button>
              ) : null}
            </div>
            <div
              className={
                showServerEditor
                  ? 'grid grid-rows-[1fr] opacity-100 transition-[grid-template-rows,opacity] duration-200 ease-[var(--ease-out)]'
                  : 'grid grid-rows-[0fr] opacity-0 transition-[grid-template-rows,opacity] duration-200 ease-[var(--ease-out)]'
              }
              inert={!showServerEditor}
            >
              <div className="overflow-hidden">
                <div className="pt-2">
                  <Input
                    className="h-[34px] w-full"
                    disabled={submitting}
                    onChange={(event) => changeServerUrl(event.target.value)}
                    placeholder={DEFAULT_SERVER_URL}
                    value={serverUrl}
                  />
                </div>
              </div>
            </div>
          </div>

          <fieldset className="mt-4 space-y-[14px]" disabled={submitting || credentialsLoading}>
          {mode === 'login' ? (
            <>
              <Field label={t('auth.account')}>
                <Input
                  autoComplete="username"
                  className="h-[34px]"
                  onChange={(event) =>
                    setForm((current) => ({
                      ...current,
                      identifier: event.target.value,
                    }))
                  }
                  placeholder={t('auth.accountPlaceholder')}
                  value={form.identifier}
                />
              </Field>

              <Field label={t('auth.password')}>
                <Input
                  autoComplete="current-password"
                  className="h-[34px]"
                  onChange={(event) =>
                    setForm((current) => ({
                      ...current,
                      password: event.target.value,
                    }))
                  }
                  placeholder={t('auth.passwordPlaceholder')}
                  type="password"
                  value={form.password}
                />
              </Field>
            </>
          ) : (
            <>
              <Field label={t('auth.email')}>
                <Input
                  autoComplete="email"
                  className="h-[34px]"
                  onChange={(event) =>
                    setRegisterForm((current) => ({
                      ...current,
                      email: event.target.value,
                    }))
                  }
                  placeholder={t('auth.emailPlaceholder')}
                  type="email"
                  value={registerForm.email}
                />
              </Field>

              <Field label={t('auth.username')}>
                <Input
                  autoComplete="username"
                  className="h-[34px]"
                  onChange={(event) =>
                    setRegisterForm((current) => ({
                      ...current,
                      username: event.target.value,
                    }))
                  }
                  placeholder={t('auth.usernamePlaceholder')}
                  value={registerForm.username}
                />
              </Field>

              <Field label={t('auth.password')}>
                <Input
                  autoComplete="new-password"
                  className="h-[34px]"
                  onChange={(event) =>
                    setRegisterForm((current) => ({
                      ...current,
                      password: event.target.value,
                    }))
                  }
                  placeholder={t('auth.passwordPlaceholder')}
                  type="password"
                  value={registerForm.password}
                />
              </Field>

              <Field label={t('auth.confirmPassword')}>
                <Input
                  autoComplete="new-password"
                  className="h-[34px]"
                  onChange={(event) =>
                    setRegisterForm((current) => ({
                      ...current,
                      confirmPassword: event.target.value,
                    }))
                  }
                  placeholder={t('auth.confirmPasswordPlaceholder')}
                  type="password"
                  value={registerForm.confirmPassword}
                />
              </Field>
            </>
          )}

            <label className="flex w-fit cursor-pointer items-center gap-2 text-[12.5px] text-[hsl(var(--text-secondary))] select-none">
              <Checkbox
                checked={rememberPassword}
                disabled={submitting}
                onChange={(event) => setRememberPassword(event.target.checked)}
              />
              <span>{t('auth.rememberPassword')}</span>
            </label>
          </fieldset>

          <Button
            className="mt-5 h-9 w-full"
            disabled={submitting || credentialsLoading}
            type="submit"
            variant="primary"
          >
            {submitting && <LoaderCircle className="h-3.5 w-3.5 animate-spin" />}
            {submitting
              ? mode === 'login'
                ? t('auth.loggingIn')
                : t('auth.registering')
              : mode === 'login'
                ? t('auth.login')
                : t('auth.register')}
          </Button>
        </form>
      </Dialog>
      <Dialog
        backdropClassName="z-[60]"
        className="w-[384px] px-5 pb-4 pt-5"
        onClose={() => setDeviceLimitOpen(false)}
        open={open && deviceLimitOpen}
      >
        <h3 className="font-display text-[15px] font-semibold text-[hsl(var(--text))] select-none">
          {t('auth.deviceLimitReached')}
        </h3>
        <p className="mt-1.5 text-[13px] leading-relaxed text-[hsl(var(--text-secondary))]">
          {t('auth.deviceLimitDesc')}
        </p>
        <div className="mt-5 flex items-center justify-end gap-2">
          <Button onClick={() => setDeviceLimitOpen(false)} variant="primary">
            {t('common.confirm')}
          </Button>
        </div>
      </Dialog>
    </>
  )
}

interface FieldProps {
  label: string
  children: ReactNode
}

function Field({ label, children }: FieldProps) {
  return (
    <label className="block space-y-1.5">
      <span className="text-[12px] font-medium text-[hsl(var(--text-secondary))]">{label}</span>
      {children}
    </label>
  )
}
