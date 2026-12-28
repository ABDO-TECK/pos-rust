/// <reference types="vite/client" />
import { useEffect, useRef } from 'react'
import { getDesktopAccessToken } from '../api/axios'
import { isDesktopRuntime } from '../runtime/bridge'
import useProductStore from '../store/productStore'

/** بيانات حدث تحديث المخزون القادمة من SSE */
interface InventoryUpdateEvent {
  product_id: number
  action: string
  quantity: number
  delta: number
  timestamp: string
}

function applyInventoryEvent(rawData: string, lastEventId?: string, lastIdRef?: React.MutableRefObject<number>) {
  try {
    const data: InventoryUpdateEvent = JSON.parse(rawData)
    const { products, setProducts } = useProductStore.getState()
    const updated = products.map((p) =>
      p.id === data.product_id ? { ...p, quantity: data.quantity } : p,
    )
    setProducts(updated)

    if (lastEventId && lastIdRef) {
      const parsedId = parseInt(lastEventId, 10)
      if (Number.isFinite(parsedId) && parsedId > 0) {
        lastIdRef.current = parsedId
      }
    }
  } catch {
    // Ignore malformed event payloads.
  }
}

/**
 * Hook يفتح اتصال SSE لاستقبال تحديثات المخزون اللحظية.
 * يستخدم fetch + Bearer على تطبيق سطح المكتب Tauri (لتجنب إسقاط كوكيز Cross-Origin)
 * وEventSource القياسي على متصفحات الويب/LAN.
 */
export function useInventorySSE(enabled: boolean = true) {
  const lastIdRef = useRef<number>(0)

  useEffect(() => {
    if (!enabled) return

    const configuredBase =
      window.API_BASE_URL || import.meta.env.VITE_API_ORIGIN || window.location.origin
    const apiOrigin = new URL(configuredBase, window.location.origin).origin
    const bearerToken = getDesktopAccessToken()

    if (bearerToken) {
      let cancelled = false
      let retryTimer: ReturnType<typeof setTimeout> | null = null
      let controller: AbortController | null = null
      let backoffMs = 2000

      const connect = async () => {
        if (cancelled) return
        controller = new AbortController()
        const url = new URL('/api/sse/inventory', apiOrigin)
        url.searchParams.set('last_id', String(lastIdRef.current))

        try {
          const response = await fetch(url.toString(), {
            headers: {
              Accept: 'text/event-stream',
              Authorization: `Bearer ${bearerToken}`,
            },
            signal: controller.signal,
          })

          if (!response.ok || !response.body) {
            if (response.status === 401 || response.status === 403) {
              return
            }
            throw new Error(`SSE HTTP ${response.status}`)
          }

          backoffMs = 2000
          const reader = response.body.getReader()
          const decoder = new TextDecoder()
          let buffer = ''

          while (!cancelled) {
            const { value, done } = await reader.read()
            if (done) break
            buffer += decoder.decode(value, { stream: true })
            const frames = buffer.split(/\r?\n\r?\n/)
            buffer = frames.pop() ?? ''

            for (const frame of frames) {
              let eventName = ''
              let eventId = ''
              const dataLines: string[] = []
              for (const line of frame.split(/\r?\n/)) {
                if (line.startsWith('event:')) {
                  eventName = line.slice(6).trim()
                } else if (line.startsWith('id:')) {
                  eventId = line.slice(3).trim()
                } else if (line.startsWith('data:')) {
                  dataLines.push(line.slice(5).trim())
                }
              }
              if (eventName === 'inventory_update' && dataLines.length > 0) {
                applyInventoryEvent(dataLines.join('\n'), eventId, lastIdRef)
              }
            }
          }
        } catch {
          if (cancelled) return
        }

        if (!cancelled) {
          retryTimer = setTimeout(() => {
            void connect()
          }, backoffMs)
          backoffMs = Math.min(backoffMs * 2, 30_000)
        }
      }

      void connect()
      return () => {
        cancelled = true
        if (retryTimer) clearTimeout(retryTimer)
        controller?.abort()
      }
    }

    if (isDesktopRuntime() && !bearerToken) {
      return
    }

    if (typeof EventSource === 'undefined') {
      console.warn('[SSE] EventSource not supported in this browser. Real-time updates disabled.')
      return
    }

    const url = new URL('/api/sse/inventory', apiOrigin)
    url.searchParams.set('last_id', String(lastIdRef.current))
    const source = new EventSource(url.toString(), { withCredentials: true })

    source.addEventListener('inventory_update', (e: MessageEvent) => {
      applyInventoryEvent(e.data as string, e.lastEventId, lastIdRef)
    })

    source.onerror = () => {
      console.warn('[SSE] Connection lost, will reconnect...')
    }

    return () => {
      source.close()
    }
  }, [enabled])
}
