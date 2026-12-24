import assert from 'node:assert/strict'
import test from 'node:test'

import { dragPopup, isPopupDrag, popupPosition } from '../src/lib/developer-popup-position.ts'
import i18n, { supportedLanguages } from '../src/i18n.ts'

const viewport = { width: 1280, height: 800 }
const bubble = { width: 40, height: 40 }
const panel = { width: 384, height: 320 }
const bottomRight = { x: 1, y: 1 }

test('default bottom-right placement keeps a 20px margin for bubble and panel', () => {
  assert.deepEqual(popupPosition(bottomRight, viewport, bubble), { x: 1220, y: 740 })
  assert.deepEqual(popupPosition(bottomRight, viewport, panel), { x: 876, y: 460 })
})

test('expanding and collapsing preserve the fraction and keep every edge in bounds', () => {
  for (const fraction of [bottomRight, { x: 0, y: 0 }, { x: 0.4, y: 0.7 }]) {
    for (const size of [bubble, panel, bubble]) {
      const point = popupPosition(fraction, viewport, size)
      assert.ok(point.x >= 20 && point.x + size.width <= viewport.width - 20)
      assert.ok(point.y >= 20 && point.y + size.height <= viewport.height - 20)
    }
  }
  assert.deepEqual(bottomRight, { x: 1, y: 1 })
})

test('resizing the window recalculates placement without losing the normalized anchor', () => {
  const smaller = { width: 600, height: 400 }
  assert.deepEqual(popupPosition(bottomRight, smaller, panel), { x: 196, y: 60 })
  assert.deepEqual(popupPosition({ x: 0.5, y: 0.5 }, smaller, panel), { x: 108, y: 40 })
  assert.deepEqual(popupPosition(bottomRight, viewport, panel), { x: 876, y: 460 })
})

test('tiny and zero-sized viewports pin oversized content to the margin without NaN or negative coordinates', () => {
  for (const tiny of [{ width: 100, height: 80 }, { width: 0, height: 0 }, { width: 424, height: 360 }]) {
    assert.deepEqual(popupPosition(bottomRight, tiny, panel), { x: 20, y: 20 })
    assert.deepEqual(dragPopup(bottomRight, { x: -100, y: 100 }, tiny, panel), bottomRight)
  }
  assert.deepEqual(dragPopup({ x: 0.25, y: 0.75 }, { x: 100, y: -100 }, { width: 0, height: 0 }, panel), { x: 0.25, y: 0.75 })
})

test('positions clamp out-of-range fractions, round pixels, and honor custom margins', () => {
  assert.deepEqual(popupPosition({ x: -5, y: 3 }, viewport, bubble), { x: 20, y: 740 })
  assert.deepEqual(popupPosition({ x: 0.333, y: 0.333 }, viewport, bubble), { x: 420, y: 260 })
  assert.deepEqual(popupPosition(bottomRight, viewport, panel, 16), { x: 880, y: 464 })
})

test('drag deltas convert to fractions using the current popup size', () => {
  assert.deepEqual(dragPopup(bottomRight, { x: -600, y: -360 }, viewport, bubble), { x: 0.5, y: 0.5 })
  assert.deepEqual(dragPopup(bottomRight, { x: -428, y: -220 }, viewport, panel), { x: 0.5, y: 0.5 })
  const next = dragPopup({ x: 0.5, y: 0.5 }, { x: 120, y: -72 }, viewport, bubble)
  assert.deepEqual(next, { x: 0.6, y: 0.4 })
  assert.deepEqual(popupPosition(next, viewport, bubble), { x: 740, y: 308 })
})

test('dragging clamps both axes at the edges and immediately allows movement back inward', () => {
  const atEdge = dragPopup({ x: 0.5, y: 0.5 }, { x: 10000, y: -10000 }, viewport, bubble)
  assert.deepEqual(atEdge, { x: 1, y: 0 })
  assert.deepEqual(dragPopup(atEdge, { x: -120, y: 72 }, viewport, bubble), { x: 0.9, y: 0.1 })
  assert.deepEqual(dragPopup(atEdge, { x: 0, y: 0 }, viewport, bubble), atEdge)
})

test('an axis without travel retains its fraction while the other axis can still move', () => {
  assert.deepEqual(dragPopup({ x: 0.5, y: 0.5 }, { x: 100, y: 220 }, { width: 100, height: 800 }, panel), { x: 0.5, y: 1 })
  assert.deepEqual(dragPopup({ x: 0.5, y: 0.5 }, { x: 428, y: 100 }, { width: 1280, height: 100 }, panel), { x: 1, y: 0.5 })
})

test('drag threshold ignores clicks and jitter but detects movement beyond 4px in any direction', () => {
  for (const delta of [{ x: 0, y: 0 }, { x: 2, y: 2 }, { x: 4, y: 0 }, { x: 0, y: -4 }]) {
    assert.equal(isPopupDrag(delta), false)
  }
  for (const delta of [{ x: 4.01, y: 0 }, { x: 3, y: 3 }, { x: -3, y: -3 }, { x: 0, y: -5 }]) {
    assert.equal(isPopupDrag(delta), true)
  }
})

test('bottomMargin raises the resting bottom edge and keeps dragging clamped above it', () => {
  assert.deepEqual(popupPosition(bottomRight, viewport, bubble, 20, 88), { x: 1220, y: 672 })
  assert.deepEqual(popupPosition(bottomRight, viewport, panel, 20, 88), { x: 876, y: 392 })
  const dragged = dragPopup(bottomRight, { x: 0, y: 200 }, viewport, bubble, 20, 88)
  assert.deepEqual(dragged, { x: 1, y: 1 })
  const movedUp = dragPopup(bottomRight, { x: 0, y: -326 }, viewport, bubble, 20, 88)
  assert.deepEqual(movedUp, { x: 1, y: 0.5 })
  assert.deepEqual(popupPosition(movedUp, viewport, bubble, 20, 88), { x: 1220, y: 346 })
})

test('popup accessibility and recording labels exist in every supported locale without fallback', () => {
  assert.equal(supportedLanguages.length, 8)
  for (const locale of supportedLanguages) {
    for (const key of ['expand', 'recording']) {
      const label = i18n.getResource(locale, 'translation', `developer.${key}`)
      assert.equal(typeof label, 'string', `${locale}: ${key}`)
      assert.ok(label.length > 0)
    }
  }
})
