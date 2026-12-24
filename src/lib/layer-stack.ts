import { useLayoutEffect, useRef } from 'react'

/**
 * Stack of open dismissable layers (dialogs, drawers). Only the topmost layer reacts to
 * Escape and outside clicks, so a stacked dialog never closes the one beneath it.
 *
 * The top layer is snapshotted when a key or pointer press starts (window capture phase, before
 * any other handler), and that whole gesture belongs to it. Checking the live stack instead would
 * let one Escape / click close two layers: React commits the first layer's close (and unregisters
 * it) in a microtask that runs between event listeners, before the next layer's handler sees it.
 */
const stack: number[] = []
let nextId = 1
let topAtGestureStart: number | undefined

if (typeof window !== 'undefined') {
  const snapshot = () => {
    topAtGestureStart = stack[stack.length - 1]
  }
  window.addEventListener('pointerdown', snapshot, true)
  window.addEventListener('keydown', snapshot, true)
}

/** True if layer `id` was the top layer when the current key / pointer gesture started. */
export function ownsCurrentGesture(id: number | null) {
  return id !== null && topAtGestureStart === id
}

/** Registers a layer while `active` is true; returns a ref holding its id (null when inactive). */
export function useLayer(active: boolean) {
  const idRef = useRef<number | null>(null)
  useLayoutEffect(() => {
    if (!active) return
    const id = nextId++
    stack.push(id)
    idRef.current = id
    return () => {
      const index = stack.lastIndexOf(id)
      if (index >= 0) stack.splice(index, 1)
      if (idRef.current === id) idRef.current = null
    }
  }, [active])
  return idRef
}
