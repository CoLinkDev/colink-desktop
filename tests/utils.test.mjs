import assert from 'node:assert/strict'
import test from 'node:test'

import { formatBytes } from '../src/lib/utils.ts'

test('byte values round to integers without long fractional speeds', () => {
  for (const [value, expected] of [
    [0, '0 B'], [0.49, '0 B'], [0.5, '1 B'],
    [221.45328719723184, '221 B'], [221.5, '222 B'],
    [1023, '1023 B'], [1023.9, '1024 B'],
  ]) {
    assert.equal(formatBytes(value), expected)
  }
  assert.equal(`${formatBytes(221.45328719723184)}/s`, '221 B/s')
})

test('KB MB and GB retain exactly one decimal place', () => {
  for (const [value, expected] of [
    [1024, '1.0 KB'], [1536, '1.5 KB'],
    [1024 * 1024, '1.0 MB'], [1024 * 1024 * 1.2345, '1.2 MB'],
    [1024 ** 3, '1.0 GB'], [1024 ** 3 * 1.267, '1.3 GB'],
  ]) {
    assert.equal(formatBytes(value), expected)
  }
})

test('invalid byte values retain the unavailable placeholder', () => {
  for (const value of [null, undefined, NaN, Infinity, -Infinity, -1]) {
    assert.equal(formatBytes(value), '—')
  }
})
