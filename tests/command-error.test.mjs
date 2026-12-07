import assert from 'node:assert/strict'
import test from 'node:test'

import { localizedErrorMessage } from '../src/lib/command-error.ts'

test('operation errors preserve localized messages', () => {
  const message = '所选内容无法传输到此设备'
  assert.equal(localizedErrorMessage({ kind: 'localized', code: null, status: null, message }, '请求失败'), message)
})

test('raw backend, HTTP and network errors use the localized fallback', () => {
  const fallback = '请求失败，请稍后重试'
  for (const error of [
    'connection refused', new Error('raw error'), null,
    ...['application', 'http', 'network', 'protocol'].map((kind) => ({ kind, code: 500, status: 404, message: 'raw backend error' })),
  ]) {
    assert.equal(localizedErrorMessage(error, fallback), fallback)
  }
})
