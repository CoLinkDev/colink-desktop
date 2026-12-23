import assert from 'node:assert/strict'
import test from 'node:test'

import { localizeReleaseNotes } from '../src/lib/release-notes.ts'

const sectioned = `### Fixes

- Fixed a crash.

<details>
<summary>简体中文/日本語/한국어/繁體中文/Deutsch/Español/Русский</summary>

## 简体中文

### 修复

- 修复了崩溃。

## 日本語

### 修正

- クラッシュを修正しました。

## 繁體中文

### 修復

- 修復了當機。

</details>`

test('picks the section for the UI language', () => {
  assert.equal(localizeReleaseNotes(sectioned, 'zh-CN'), '### 修复\n\n- 修复了崩溃。')
  assert.equal(localizeReleaseNotes(sectioned, 'ja'), '### 修正\n\n- クラッシュを修正しました。')
  assert.equal(localizeReleaseNotes(sectioned, 'zh-TW'), '### 修復\n\n- 修復了當機。')
})

test('falls back to English', () => {
  for (const language of ['en', 'ko', 'fr']) {
    assert.equal(localizeReleaseNotes(sectioned, language), '### Fixes\n\n- Fixed a crash.')
  }
})

test('supports one language per details block', () => {
  const notes = '- English item.\n\n<details>\n<summary>简体中文</summary>\n\n- 中文条目。\n\n</details>'
  assert.equal(localizeReleaseNotes(notes, 'zh-CN'), '- 中文条目。')
  assert.equal(localizeReleaseNotes(notes, 'de'), '- English item.')
})

test('keeps notes without translations', () => {
  const notes = '**Full Changelog**: https://example.com/compare/v1.0.0...v1.0.1'
  assert.equal(localizeReleaseNotes(notes, 'zh-CN'), notes)
})
