import { create } from 'zustand'
import { persist } from 'zustand/middleware'

const MIN_ZOOM = 0.75
const MAX_ZOOM = 1.5
const ZOOM_STEP = 0.1

function clampZoom(value: number): number {
  const rounded = Math.round(value * 100) / 100
  return Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, rounded))
}

async function applyZoomToRuntime(factor: number): Promise<void> {
  if (typeof window === 'undefined') return
  const nativeSetZoom = window.posRuntime?.setZoom
  if (typeof nativeSetZoom === 'function') {
    try {
      await nativeSetZoom(factor)
      // Ensure root font-size is clean when native WebView2 zoom is active.
      document.documentElement.style.fontSize = ''
      return
    } catch {
      // Fall back to CSS root font-size scaling if native zoom fails.
    }
  }
  document.documentElement.style.fontSize = `${Math.round(factor * 100)}%`
}

interface ZoomState {
  zoom: number
  setZoom: (factor: number) => void
  zoomIn: () => void
  zoomOut: () => void
  resetZoom: () => void
  applyZoom: () => void
}

const useZoomStore = create<ZoomState>()(
  persist(
    (set, get) => ({
      zoom: 1,
      setZoom: (factor) => {
        const next = clampZoom(factor)
        set({ zoom: next })
        void applyZoomToRuntime(next)
      },
      zoomIn: () => {
        const next = clampZoom(get().zoom + ZOOM_STEP)
        set({ zoom: next })
        void applyZoomToRuntime(next)
      },
      zoomOut: () => {
        const next = clampZoom(get().zoom - ZOOM_STEP)
        set({ zoom: next })
        void applyZoomToRuntime(next)
      },
      resetZoom: () => {
        set({ zoom: 1 })
        void applyZoomToRuntime(1)
      },
      applyZoom: () => {
        void applyZoomToRuntime(clampZoom(get().zoom))
      },
    }),
    {
      name: 'pos_ui_zoom',
      partialize: (state) => ({ zoom: state.zoom }),
    },
  ),
)

export default useZoomStore
