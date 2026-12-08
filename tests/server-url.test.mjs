import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { DEFAULT_SERVER_URL, normalizeServerUrl } from '../src/lib/server-url.ts'

const cases = JSON.parse(readFileSync(new URL('./fixtures/server-urls.json', import.meta.url), 'utf8'))

test('server URL normalization matches the shared Rust fixtures', () => {
  for (const [input, expected] of cases) {
    assert.equal(normalizeServerUrl(input), expected, input)
    if (expected) assert.equal(normalizeServerUrl(expected), expected)
  }
  assert.equal(DEFAULT_SERVER_URL, 'https://sync.colink.evative7.host')
})
