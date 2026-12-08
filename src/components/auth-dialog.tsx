import type { FormEvent, ReactNode } from 'react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { X } from 'lucide-react'
import { toast } from 'sonner'
import { z } from 'zod'
import { useTranslation } from 'react-i18next'

import { readErrorMessage, useAppState } from '../hooks/use-app-state'
import { hasProtocolCode, isNetworkError } from '../lib/command-error'
import { getSavedLogin, saveSavedLogin } from '../lib/api'
import { DEFAULT_SERVER_URL, normalizeServerUrl } from '../lib/server-url'
import { Button } from './ui/button'
import { Input } from './ui/input'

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
  const [form, setForm] = useState({
    identifier: '',
    password: '',
  })
  const [rememberPassword, setRememberPassword] = useState(true)
  const [credentialsLoading, setCredentialsLoading] = useState(true)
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

  if (!open) {
    return null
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

  return createPortal(
    <>
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 backdrop-blur-sm animate-fade-in">
      <div className="w-full max-w-sm rounded-xl border bg-[hsl(var(--panel))] p-6 shadow-xl animate-scale-in">
        <div className="flex items-start justify-between gap-4">
          <div>
            <div className="text-[16px] font-semibold text-[hsl(var(--text))] select-none">{t('auth.title')}</div>
            <p className="mt-1 text-[12px] text-[hsl(var(--muted))]">{t('auth.subtitle')}</p>
          </div>
          <button
            className="flex h-8 w-8 items-center justify-center rounded-lg text-[hsl(var(--muted))] hover:bg-[hsl(var(--panel-2))] hover:text-[hsl(var(--text))]"
            disabled={submitting}
            onClick={onClose}
            title={t('common.close')}
            type="button"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-5 grid grid-cols-2 rounded-lg border bg-[hsl(var(--panel-2))] p-1">
          <button
            className={mode === 'login'
              ? 'rounded-md bg-[hsl(var(--panel))] px-3 py-1.5 text-[12px] font-medium text-[hsl(var(--text))] shadow-sm'
              : 'rounded-md px-3 py-1.5 text-[12px] font-medium text-[hsl(var(--muted))] hover:text-[hsl(var(--text))]'}
            disabled={submitting}
            onClick={() => {
              setMode('login')
              setError(null)
            }}
            type="button"
          >
            {t('auth.login')}
          </button>
          <button
            className={mode === 'register'
              ? 'rounded-md bg-[hsl(var(--panel))] px-3 py-1.5 text-[12px] font-medium text-[hsl(var(--text))] shadow-sm'
              : 'rounded-md px-3 py-1.5 text-[12px] font-medium text-[hsl(var(--muted))] hover:text-[hsl(var(--text))]'}
            disabled={submitting}
            onClick={() => {
              setMode('register')
              setError(null)
            }}
            type="button"
          >
            {t('auth.register')}
          </button>
        </div>

        {(bootstrapError || error) && (
          <div className="mt-5 rounded-lg bg-[hsl(var(--danger)/0.08)] px-4 py-2.5 text-[13px] text-[hsl(var(--danger))]">
            {error ?? bootstrapError}
          </div>
        )}

        <form className="mt-5 space-y-4" onSubmit={handleSubmit}>
          <Field label={t('auth.server')}>
            <Input
              disabled={submitting}
              onChange={(event) => changeServerUrl(event.target.value)}
              placeholder={DEFAULT_SERVER_URL}
              value={serverUrl}
            />
            <Button type="button" variant="secondary" disabled={submitting} onClick={() => changeServerUrl(DEFAULT_SERVER_URL)}>
              {t('settings.useOfficialServer')}
            </Button>
          </Field>

          <fieldset className="space-y-4" disabled={submitting || credentialsLoading}>
          {mode === 'login' ? (
            <>
              <Field label={t('auth.account')}>
                <Input
                  autoComplete="username"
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

              <label className="flex items-center gap-2 text-[12px] font-medium text-[hsl(var(--text-secondary))]">
                <input
                  checked={rememberPassword}
                  className="h-3.5 w-3.5 rounded border border-[hsl(var(--border))] accent-[hsl(var(--accent))]"
                  disabled={submitting}
                  onChange={(event) => setRememberPassword(event.target.checked)}
                  type="checkbox"
                />
                <span>{t('auth.rememberPassword')}</span>
              </label>
          </fieldset>

          <div className="flex justify-end gap-2 pt-2">
            <Button disabled={submitting} onClick={onClose} type="button" variant="secondary">
              {t('common.cancel')}
            </Button>
            <Button disabled={submitting || credentialsLoading} type="submit" variant="primary">
              {submitting
                ? mode === 'login'
                  ? t('auth.loggingIn')
                  : t('auth.registering')
                : mode === 'login'
                  ? t('auth.login')
                  : t('auth.register')}
            </Button>
          </div>
        </form>
      </div>
    </div>
    {deviceLimitOpen && (
      <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50 backdrop-blur-sm animate-fade-in">
        <div className="w-full max-w-sm rounded-xl border bg-[hsl(var(--panel))] p-6 shadow-xl animate-scale-in">
          <div className="text-[16px] font-semibold text-[hsl(var(--text))] select-none">
            {t('auth.deviceLimitReached')}
          </div>
          <div className="mt-6 flex justify-end">
            <Button onClick={() => setDeviceLimitOpen(false)} variant="primary">
              {t('common.confirm')}
            </Button>
          </div>
        </div>
      </div>
    )}
    </>,
    document.body,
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
