import assert from 'node:assert/strict'
import test from 'node:test'

import { showTransferRoute, transferDisplayName, transferKind, transferProgress } from '../src/lib/transfer-display.ts'
import i18n, { supportedLanguages } from '../src/i18n.ts'

const summary = (fileName, itemCount, fileCount, dirCount, topLevelNames = []) => ({ fileName, itemCount, fileCount, dirCount, topLevelNames })

test('single files retain their names and file icons', () => {
  const transfer = summary('photo.png', 1, 1, 0)
  assert.equal(transferDisplayName(transfer, i18n.getFixedT('en')), 'photo.png')
  assert.equal(transferKind(transfer), 'file')
})

test('single top-level folders show their name and recursive file count, including empty folders', () => {
  const t = i18n.getFixedT('en')
  const folder = summary('photos.png', 1, 3, 2)
  assert.equal(transferDisplayName(folder, t), 'photos.png · 3 files')
  assert.equal(transferKind(folder), 'folder')
  assert.equal(transferDisplayName(summary('empty', 1, 0, 1), t), 'empty · 0 files')
})

test('multiple top-level items use collection icons and omit zero counts', () => {
  const t = i18n.getFixedT('en')
  assert.equal(transferKind(summary('', 2, 1, 1)), 'collection')
  assert.equal(transferDisplayName(summary('', 2, 1, 1), t), '1 file · 1 folder')
  assert.equal(transferDisplayName(summary('', 3, 3, 0), t), '3 files')
  assert.equal(transferDisplayName(summary('', 2, 0, 2), t), '2 folders')
})

test('multiple selections append at most two names using localized punctuation', () => {
  const en = i18n.getFixedT('en')
  const zh = i18n.getFixedT('zh-CN')
  const pair = summary('', 2, 2, 0, ['a.txt', 'b.png'])
  assert.equal(transferDisplayName(pair, en), '2 files (a.txt, b.png)')
  assert.equal(transferDisplayName(pair, zh), '2 个文件（a.txt、b.png）')
  const many = summary('', 5, 5, 0, ['a.txt', 'b.png', 'hidden.txt', 'd', 'e'])
  assert.equal(transferDisplayName(many, en), '5 files (a.txt, b.png, …)')
  assert.equal(transferDisplayName(many, zh), '5 个文件（a.txt、b.png 等）')
  assert.equal(transferDisplayName(summary('', 2, 3, 1, ['a.txt', 'photos']), en), '3 files · 1 folder (a.txt, photos)')
  assert.equal(transferDisplayName(summary('', 5, 5, 0), en), '5 files')
  assert.equal(transferDisplayName(summary('file.txt', 1, 1, 0, ['file.txt']), en), 'file.txt')
  assert.equal(transferDisplayName(summary('photos', 1, 2, 1, ['photos']), en), 'photos · 2 files')
})

test('name templates exist and render naturally in all eight locales', () => {
  const expected = {
    en: '2 files (a.txt, b.png)',
    'zh-CN': '2 个文件（a.txt、b.png）',
    ja: '2 個のファイル（a.txt、b.png）',
    ko: '파일 2개 (a.txt, b.png)',
    'zh-TW': '2 個檔案（a.txt、b.png）',
    de: '2 Dateien (a.txt, b.png)',
    es: '2 archivos (a.txt, b.png)',
    ru: '2 файла (a.txt, b.png)',
  }
  for (const language of supportedLanguages) {
    for (const key of ['nameSeparator', 'summaryWithNames', 'summaryWithMoreNames']) {
      assert.equal(typeof i18n.getResource(language, 'translation', `transfers.${key}`), 'string')
    }
    assert.equal(transferDisplayName(summary('', 2, 2, 0, ['a.txt', 'b.png']), i18n.getFixedT(language)), expected[language])
  }
})

test('all eight locales provide the plural forms used for file and folder counts', () => {
  assert.deepEqual(supportedLanguages, ['en', 'zh-CN', 'ja', 'ko', 'zh-TW', 'de', 'es', 'ru'])
  for (const language of supportedLanguages) {
    const t = i18n.getFixedT(language)
    for (const count of [0, 1, 2, 5, 21]) {
      for (const key of ['fileCount', 'folderCount']) {
        const plural = new Intl.PluralRules(language).select(count)
        assert.equal(typeof i18n.getResource(language, 'translation', `transfers.${key}_${plural}`), 'string')
        assert.match(t(`transfers.${key}`, { count }), new RegExp(String(count)))
      }
    }
  }
  const ru = i18n.getFixedT('ru')
  assert.equal(ru('transfers.fileCount', { count: 1 }), '1 файл')
  assert.equal(ru('transfers.fileCount', { count: 2 }), '2 файла')
  assert.equal(ru('transfers.fileCount', { count: 5 }), '5 файлов')
  assert.equal(ru('transfers.folderCount', { count: 21 }), '21 папка')
})

test('completed empty files reach 100% while partial and active empty transfers do not', () => {
  assert.equal(transferProgress({ fileSize: 0, transferredBytes: 0, status: 'completed' }), 1)
  for (const status of ['partial', 'sending', 'receiving', 'failed', 'cancelled']) {
    assert.equal(transferProgress({ fileSize: 0, transferredBytes: 0, status }), 0)
  }
})

test('pending routes are hidden for every terminal status and retained while active', () => {
  for (const status of ['completed', 'partial', 'failed', 'cancelled', 'rejected']) {
    assert.equal(showTransferRoute({ route: 'pending', status }), false, status)
  }
  for (const status of ['offered', 'pending', 'waiting', 'connectingLan', 'connectingTunnel', 'transferring', 'serving', 'publishing', 'finalizing', 'sending', 'receiving']) {
    assert.equal(showTransferRoute({ route: 'pending', status }), true, status)
  }
})

test('selected routes remain visible before and after termination', () => {
  for (const route of ['lan', 'tunnel', 'cloud']) {
    for (const status of ['sending', 'completed', 'partial', 'failed', 'cancelled', 'rejected']) {
      assert.equal(showTransferRoute({ route, status }), true, route + ' ' + status)
    }
  }
})

test('nonempty transfers retain byte progress and clamping', () => {
  for (const [transferredBytes, expected] of [[-1, 0], [25, 0.25], [100, 1], [200, 1]]) {
    assert.equal(transferProgress({ fileSize: 100, transferredBytes, status: 'sending' }), expected)
  }
})
