export const GROUP_GAP_MS = 5 * 60 * 1000

export interface GroupableItem {
  kind: 'message' | 'transfer' | 'offer'
  timestamp: number
  direction: 'inbound' | 'outbound'
}

export interface GroupFlags {
  showDate: boolean
  showHeader: boolean
  isContinuation: boolean
}

function isSameLocalDay(a: number, b: number): boolean {
  const da = new Date(a)
  const db = new Date(b)
  return (
    da.getFullYear() === db.getFullYear()
    && da.getMonth() === db.getMonth()
    && da.getDate() === db.getDate()
  )
}

export function computeGroupFlags(items: GroupableItem[]): GroupFlags[] {
  const result: GroupFlags[] = []
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i]
    const prev = i > 0 ? items[i - 1] : null
    const showDate = !prev || !isSameLocalDay(prev.timestamp, item.timestamp)
    const isPlain = item.kind !== 'offer'
    const prevIsPlain = prev !== null && prev.kind !== 'offer'
    const showHeader = isPlain && (
      !prevIsPlain
      || prev.direction !== item.direction
      || item.timestamp - prev.timestamp > GROUP_GAP_MS
      || showDate
    )
    const isContinuation = isPlain && !showHeader
    result.push({ showDate, showHeader, isContinuation })
  }
  return result
}
