import type { LucideIcon } from 'lucide-react'
import { Computer, Laptop, Monitor, Smartphone, Tablet } from 'lucide-react'
import type { TFunction } from 'i18next'

import type { DeviceInfo, DevicePlatform } from './types'

const platformIconMap: Record<DevicePlatform, LucideIcon> = {
  windows: Monitor,
  macos: Laptop,
  linux: Laptop,
  android: Smartphone,
  ios: Tablet,
  unknown: Computer,
}

export function isDesktopPlatform(platform: DevicePlatform): boolean {
  return platform === 'windows' || platform === 'macos' || platform === 'linux'
}

export function devicePlatformIcon(platform: DevicePlatform): LucideIcon {
  return platformIconMap[platform] ?? Computer
}

export interface DeviceStatusSummary {
  label: string
  longLabel: string
  tone: 'success' | 'warning' | 'muted'
  online: boolean
}

export function getDeviceStatusSummary(
  device: DeviceInfo,
  isLocalDevice: boolean,
  t: TFunction,
): DeviceStatusSummary {
  if (isLocalDevice) {
    const label = t('devices.localDevice')
    return { label, longLabel: label, tone: 'success', online: true }
  }
  if (device.lanAvailable) {
    const suspect = device.lanState === 'suspect'
    const label = suspect ? t('devices.lanSuspect') : t('devices.lan')
    const longLabel = device.localIp ? `${label} · ${device.localIp}` : label
    return { label, longLabel, tone: suspect ? 'warning' : 'success', online: true }
  }
  if (device.cloudAvailable) {
    const label = t('devices.cloud')
    return { label, longLabel: label, tone: 'success', online: true }
  }
  const label = t('devices.offline')
  return { label, longLabel: label, tone: 'muted', online: false }
}

export function formatDeviceSecurityState(securityState: string, t: TFunction): string {
  switch (securityState) {
    case 'verified':
    case 'unverified':
    case 'trusted':
    case 'unknown':
    case 'keyChanged':
      return t(`devices.securityStates.${securityState}`)
    default:
      return securityState || '-'
  }
}

export function canForgetDeviceTrust(device: DeviceInfo): boolean {
  return device.deviceSources.includes('trusted_peer_key')
}

export function canUnbindCloudDevice(device: DeviceInfo, isLocalDevice: boolean): boolean {
  return !isLocalDevice && device.deviceSources.includes('cloud')
}

export function getCloudLabel(state: string, attempt: number, t: TFunction): string {
  if (state === 'connected') {
    return t('cloud.connected')
  }
  if (state === 'connecting') {
    return t('cloud.connecting')
  }
  if (state === 'reconnecting') {
    return t('cloud.reconnecting', { attempt })
  }
  return t('cloud.disconnected')
}
