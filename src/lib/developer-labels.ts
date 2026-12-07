import type { TFunction } from 'i18next'
import type { DeviceInfo, TunnelRestFault } from './types'

export function filterRemotePeerDevices(devices: DeviceInfo[], localDeviceId: string | null | undefined): DeviceInfo[] {
  return devices.filter((item) => item.deviceId !== localDeviceId && !item.deviceSources.includes('local'))
}

export function restErrorLabel(error: TunnelRestFault['error'], t: TFunction) {
  const code = error.replace('code', '').replace('http', 'HTTP ').replace('bare404', '404')
  if (error === 'code7007') return `7007 · ${t('developerPage.quota')}`
  if (error === 'code2021') return `2021 · ${t('developerPage.keySync')}`
  if (error === 'code2022') return `2022 · ${t('developerPage.clockSync')}`
  return `${error === 'invalidResponse' ? t('developerPage.invalidResponse') : `${code} · ${t(`developerPage.${error}`)}`} → ${t(['code7001', 'code7005', 'code7006', 'http503'].includes(error) ? 'developerPage.retry' : 'developerPage.noRetry')}`
}

export const tunnelOperations: Record<TunnelRestFault['operation'], string> = { availability: 'GET /api/v1/tunnels/availability', allocate: 'POST /api/v1/tunnels', ticket: 'POST /api/v1/tunnels/{id}/tickets', cancel: 'DELETE /api/v1/tunnels/{id}', any: '*' }
