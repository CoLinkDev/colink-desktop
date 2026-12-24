import { useSyncExternalStore } from 'react'
import { listen } from '@tauri-apps/api/event'

import { getCastBoardStatus } from '../lib/api'
import type { CastBoardStatus } from '../lib/types'

const initialCastBoardStatus: CastBoardStatus = {
  state: 'closed',
  monitor: null,
  message: null,
}

type StatusListener = () => void

let sharedStatus: CastBoardStatus = initialCastBoardStatus
let activeGeneration = 0
let eventSeq = 0
let unlistenFn: (() => void) | null = null
const statusListeners = new Set<StatusListener>()

function getSnapshot(): CastBoardStatus {
  return sharedStatus
}

function setSharedStatus(next: CastBoardStatus) {
  sharedStatus = next
  for (const listener of statusListeners) {
    listener()
  }
}

export async function refreshCastBoardStatus(generation = activeGeneration): Promise<void> {
  const seq = eventSeq
  const current = await getCastBoardStatus()
  if (generation !== activeGeneration || eventSeq !== seq) return
  setSharedStatus(current)
}

function startSubscription() {
  const generation = ++activeGeneration
  void (async () => {
    try {
      const unlisten = await listen<CastBoardStatus>('castboard-status', (event) => {
        if (generation !== activeGeneration) return
        eventSeq += 1
        setSharedStatus(event.payload)
      })
      if (generation !== activeGeneration) {
        unlisten()
        return
      }
      unlistenFn = unlisten
    } catch {
      // Listener registration failure must not block fetching the current status.
    }

    if (generation !== activeGeneration) return
    try {
      await refreshCastBoardStatus(generation)
    } catch {
      // Silent on startup subscription; CastBoardPage surfaces fetch errors via refreshCastBoardStatus().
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

export function useCastBoardStatus(): CastBoardStatus {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}
