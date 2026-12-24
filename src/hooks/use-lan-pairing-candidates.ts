import { useSyncExternalStore } from 'react'
import { listen } from '@tauri-apps/api/event'

import { listLanPairingCandidates } from '../lib/api'
import type { LanPairingCandidate } from '../lib/types'

type CandidatesListener = () => void

let sharedCandidates: LanPairingCandidate[] = []
let activeGeneration = 0
let eventSeq = 0
let unlistenFn: (() => void) | null = null
const listeners = new Set<CandidatesListener>()

function getSnapshot(): LanPairingCandidate[] {
  return sharedCandidates
}

function setSharedCandidates(next: LanPairingCandidate[]) {
  sharedCandidates = next
  for (const listener of listeners) {
    listener()
  }
}

export async function refreshLanPairingCandidates(generation = activeGeneration): Promise<void> {
  const seq = eventSeq
  try {
    const initial = await listLanPairingCandidates()
    if (generation !== activeGeneration || eventSeq !== seq) return
    setSharedCandidates(initial)
  } catch {
    // Desktop runtime only.
  }
}

function startSubscription() {
  const generation = ++activeGeneration
  void (async () => {
    try {
      const unlisten = await listen<LanPairingCandidate[]>('lan-pairing-candidates-updated', (event) => {
        if (generation !== activeGeneration) return
        eventSeq += 1
        setSharedCandidates(event.payload)
      })
      if (generation !== activeGeneration) {
        unlisten()
        return
      }
      unlistenFn = unlisten
    } catch {
      // Desktop runtime only.
    }

    if (generation !== activeGeneration) return
    await refreshLanPairingCandidates(generation)
  })()
}

function stopSubscription() {
  activeGeneration += 1
  unlistenFn?.()
  unlistenFn = null
}

function subscribe(listener: CandidatesListener): () => void {
  listeners.add(listener)
  if (listeners.size === 1) {
    startSubscription()
  }
  return () => {
    listeners.delete(listener)
    if (listeners.size === 0) {
      stopSubscription()
    }
  }
}

export function useLanPairingCandidates(): LanPairingCandidate[] {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}
