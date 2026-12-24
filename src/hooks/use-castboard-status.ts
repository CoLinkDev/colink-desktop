import { useEffect, useRef, useSyncExternalStore } from 'react'
import { listen } from '@tauri-apps/api/event'

import { getCastBoardStatus } from '../lib/api'
import type { CastBoardStatus } from '../lib/types'

const initialCastBoardStatus: CastBoardStatus = {
  state: 'closed',
  monitor: null,
  message: null,
}

type StatusListener = () => void
type ErrorListener = (error: unknown) => void

let sharedStatus: CastBoardStatus = initialCastBoardStatus
let activeGeneration = 0
let unlistenFn: (() => void) | null = null
const statusListeners = new Set<StatusListener>()
const errorListeners = new Set<ErrorListener>()

function getSnapshot(): CastBoardStatus {
  return sharedStatus
}

function setSharedStatus(next: CastBoardStatus) {
  sharedStatus = next
  for (const listener of statusListeners) {
    listener()
  }
}

function startSubscription() {
  const generation = ++activeGeneration
  void (async () => {
    try {
      const current = await getCastBoardStatus()
      if (generation !== activeGeneration) return
      setSharedStatus(current)
      const unlisten = await listen<CastBoardStatus>('castboard-status', (event) => {
        if (generation !== activeGeneration) return
        setSharedStatus(event.payload)
      })
      if (generation !== activeGeneration) {
        unlisten()
        return
      }
      unlistenFn = unlisten
    } catch (error) {
      if (generation !== activeGeneration) return
      for (const listener of errorListeners) {
        listener(error)
      }
    }
  })()
}

function stopSubscription() {
  activeGeneration += 1
  unlistenFn?.()
  unlistenFn = null
}

function subscribe(listener: StatusListener): () => void {
  statusListeners.add(listener)
  if (statusListeners.size === 1) {
    startSubscription()
  }
  return () => {
    statusListeners.delete(listener)
    if (statusListeners.size === 0) {
      stopSubscription()
    }
  }
}

export function useCastBoardStatus(onError?: ErrorListener): CastBoardStatus {
  const onErrorRef = useRef(onError)
  const hasOnError = Boolean(onError)

  useEffect(() => {
    onErrorRef.current = onError
  }, [onError])

  useEffect(() => {
    if (!hasOnError) return
    const handler: ErrorListener = (error) => {
      onErrorRef.current?.(error)
    }
    errorListeners.add(handler)
    return () => {
      errorListeners.delete(handler)
    }
  }, [hasOnError])

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}
