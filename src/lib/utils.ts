import { clsx, type ClassValue } from 'clsx'
import { twMerge } from 'tailwind-merge'

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}

export const isMacOS = typeof navigator !== 'undefined' && /Macintosh|Mac OS X/.test(navigator.userAgent)
export const isWindows = typeof navigator !== 'undefined' && /Windows/.test(navigator.userAgent)

import { resolveLanguage } from '../i18n.ts'

export function formatLastSeen(value: string | null, fallback = 'Never connected', language?: string) {
  if (!value) {
    return fallback
  }

  const timestamp = Date.parse(value)

  if (Number.isNaN(timestamp)) {
    return value
  }

  return new Intl.DateTimeFormat(resolveLanguage(language), {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  }).format(timestamp)
}

export function formatTimestamp(value: number, language?: string) {
  return new Intl.DateTimeFormat(resolveLanguage(language), {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  }).format(value)
}

function isSameLocalDay(a: Date, b: Date) {
  return (
    a.getFullYear() === b.getFullYear()
    && a.getMonth() === b.getMonth()
    && a.getDate() === b.getDate()
  )
}

function capitalizeFirst(text: string, lang: string): string {
  if (!text) return text
  return text[0].toLocaleUpperCase(lang) + text.slice(1)
}

export function formatClockTime(value: number, language?: string): string {
  return new Intl.DateTimeFormat(resolveLanguage(language), {
    hour: '2-digit',
    minute: '2-digit',
  }).format(value)
}

export function formatFullTimestamp(value: number, language?: string): string {
  return new Intl.DateTimeFormat(resolveLanguage(language), {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  }).format(value)
}

export function formatDayLabel(value: number, language?: string, now: number = Date.now()): string {
  const lang = resolveLanguage(language)
  const target = new Date(value)
  const today = new Date(now)
  const yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1)
  const rtf = new Intl.RelativeTimeFormat(lang, { numeric: 'auto' })

  let label: string
  if (isSameLocalDay(target, today)) {
    label = rtf.format(0, 'day')
  } else if (isSameLocalDay(target, yesterday)) {
    label = rtf.format(-1, 'day')
  } else if (target.getFullYear() === today.getFullYear()) {
    label = new Intl.DateTimeFormat(lang, {
      month: 'long',
      day: 'numeric',
    }).format(target)
  } else {
    label = new Intl.DateTimeFormat(lang, {
      year: 'numeric',
      month: 'long',
      day: 'numeric',
    }).format(target)
  }
  return capitalizeFirst(label, lang)
}

export function formatBytes(value: number | null | undefined) {
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0) {
    return '—'
  }

  if (value < 1024) {
    return `${Math.round(value)} B`
  }

  if (value < 1024 * 1024) {
    return `${(value / 1024).toFixed(1)} KB`
  }

  if (value < 1024 * 1024 * 1024) {
    return `${(value / (1024 * 1024)).toFixed(1)} MB`
  }

  return `${(value / (1024 * 1024 * 1024)).toFixed(1)} GB`
}

export function formatPlatformName(platform: string, t?: (key: string) => string) {
  const normalized = platform.toLowerCase()
  if (normalized === 'unknown') {
    return t ? t('devices.platforms.unknown') : 'Unknown'
  }

  const mapping: Record<string, string> = {
    windows: 'Windows',
    macos: 'macOS',
    linux: 'Linux',
    android: 'Android',
    ios: 'iOS',
  }
  return mapping[normalized] ?? platform
}
