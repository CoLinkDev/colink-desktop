import assert from 'node:assert/strict'
import test from 'node:test'

import { computeGroupFlags } from '../src/lib/timeline-grouping.ts'
import { formatClockTime, formatDayLabel } from '../src/lib/utils.ts'

test('formatDayLabel formats today, yesterday, same-year, and cross-year dates', () => {
  const now = new Date(2026, 11, 10, 14, 30, 0).getTime()
  const todayEarlier = new Date(2026, 11, 10, 0, 5, 0).getTime()
  const yesterdayLate = new Date(2026, 11, 9, 23, 55, 0).getTime()
  const sameYear = new Date(2026, 11, 5, 10, 0, 0).getTime()
  const prevYear = new Date(2025, 11, 5, 10, 0, 0).getTime()

  assert.equal(formatDayLabel(todayEarlier, 'zh-CN', now), '今天')
  assert.equal(formatDayLabel(yesterdayLate, 'zh-CN', now), '昨天')
  assert.equal(formatDayLabel(sameYear, 'zh-CN', now), '12月5日')
  assert.match(formatDayLabel(prevYear, 'zh-CN', now), /2025.*12.*5/)
  assert.equal(formatDayLabel(todayEarlier, 'en', now), 'Today')
})

test('formatClockTime omits date and seconds for zh-CN', () => {
  const ts = new Date(2026, 11, 5, 9, 7, 45).getTime()
  const out = formatClockTime(ts, 'zh-CN')
  assert.equal(out, '09:07')
})

test('computeGroupFlags keeps same-direction items within 5 minutes grouped', () => {
  const base = new Date(2026, 11, 5, 10, 0, 0).getTime()
  const items = [
    { kind: 'message', direction: 'outbound', timestamp: base },
    { kind: 'message', direction: 'outbound', timestamp: base + 3 * 60_000 },
    { kind: 'transfer', direction: 'outbound', timestamp: base + 6 * 60_000 },
  ]
  const flags = computeGroupFlags(items)
  assert.deepEqual(flags, [
    { showDate: true, showHeader: true, isContinuation: false },
    { showDate: false, showHeader: false, isContinuation: true },
    { showDate: false, showHeader: false, isContinuation: true },
  ])
})

test('computeGroupFlags starts a new group when gap exceeds 5 minutes or direction changes', () => {
  const base = new Date(2026, 11, 5, 10, 0, 0).getTime()
  const items = [
    { kind: 'message', direction: 'outbound', timestamp: base },
    { kind: 'message', direction: 'outbound', timestamp: base + 6 * 60_000 },
    { kind: 'message', direction: 'inbound', timestamp: base + 7 * 60_000 },
  ]
  const flags = computeGroupFlags(items)
  assert.deepEqual(flags, [
    { showDate: true, showHeader: true, isContinuation: false },
    { showDate: false, showHeader: true, isContinuation: false },
    { showDate: false, showHeader: true, isContinuation: false },
  ])
})

test('computeGroupFlags shows date divider and header when crossing midnight', () => {
  const day1 = new Date(2026, 11, 5, 23, 59, 0).getTime()
  const day2 = new Date(2026, 11, 6, 0, 1, 0).getTime()
  const flags = computeGroupFlags([
    { kind: 'message', direction: 'outbound', timestamp: day1 },
    { kind: 'message', direction: 'outbound', timestamp: day2 },
  ])
  assert.deepEqual(flags, [
    { showDate: true, showHeader: true, isContinuation: false },
    { showDate: true, showHeader: true, isContinuation: false },
  ])
})

test('computeGroupFlags never gives offer a header and breaks continuation runs', () => {
  const base = new Date(2026, 11, 5, 10, 0, 0).getTime()
  const flags = computeGroupFlags([
    { kind: 'message', direction: 'inbound', timestamp: base },
    { kind: 'offer', direction: 'inbound', timestamp: base + 60_000 },
    { kind: 'message', direction: 'inbound', timestamp: base + 120_000 },
  ])
  assert.deepEqual(flags, [
    { showDate: true, showHeader: true, isContinuation: false },
    { showDate: false, showHeader: false, isContinuation: false },
    { showDate: false, showHeader: true, isContinuation: false },
  ])
})
