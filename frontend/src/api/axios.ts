import axios, { InternalAxiosRequestConfig, AxiosResponse, AxiosError } from 'axios'
import toast from 'react-hot-toast'
import { shouldSuppressUpdateConnectionError } from '../utils/updateRestart'

function isDesktopEnv(): boolean {
  if (typeof window === 'undefined') return false
  return (
    '__TAURI_INTERNALS__' in window
    || window.location.protocol === 'app:'
    || window.location.hostname === 'tauri.localhost'
  )
}

const api = axios.create({
  baseURL: '/api/v1',
  headers: { 'Content-Type': 'application/json' },
  withCredentials: true,
})

// In-memory CSRF HMAC pair & desktop session tokens (NEVER persisted to localStorage).
let csrfSignature: string | null = null
let csrfNonce: string | null = null
let csrfRequest: Promise<string> | null = null
let desktopAccessToken: string | null = null
let desktopRefreshToken: string | null = null
let forcePasswordChangeHandler: (() => void) | null = null

export function setCsrfSignature(sig: string | null) {
  csrfSignature = sig
}

export function setCsrfPair(sig: string | null, nonce: string | null) {
  csrfSignature = sig
  csrfNonce = nonce
}

export function getCsrfSignature(): string | null {
  return csrfSignature
}

export function getCsrfNonce(): string | null {
  return csrfNonce
}

export function setDesktopTokens(accessToken: string | null, refreshToken: string | null) {
  desktopAccessToken = accessToken
  desktopRefreshToken = refreshToken
}

export function getDesktopAccessToken(): string | null {
  return desktopAccessToken
}

export function getDesktopRefreshToken(): string | null {
  return desktopRefreshToken
}

export function clearDesktopAuthState() {
  desktopAccessToken = null
  desktopRefreshToken = null
  csrfSignature = null
  csrfNonce = null
}

export function registerForcePasswordChangeHandler(handler: () => void) {
  forcePasswordChangeHandler = handler
}

async function resolveApiBaseUrl(): Promise<string | undefined> {
  let dynamicBase = window.API_BASE_URL
  if (!dynamicBase && window.posRuntime?.getApiBaseUrl) {
    try {
      const resolved = await window.posRuntime.getApiBaseUrl()
      if (resolved) {
        window.API_BASE_URL = resolved
        dynamicBase = resolved
      }
    } catch {
      // Ignore bridge lookup errors and let the request proceed with default baseURL.
    }
  }
  return dynamicBase
}

async function ensureCsrfSignature(): Promise<string> {
  if (csrfSignature) return csrfSignature
  if (!csrfRequest) {
    csrfRequest = api
      .get('/csrf-cookie')
      .then((response) => {
        const data = response.data?.data as { csrf_token?: unknown; csrf_nonce?: unknown } | undefined
        const signature = data?.csrf_token
        const nonce = data?.csrf_nonce
        if (typeof signature !== 'string' || !/^[a-f0-9]{64}$/i.test(signature)) {
          throw new Error('Unable to initialize request protection')
        }
        csrfSignature = signature
        if (typeof nonce === 'string' && nonce.length > 0) {
          csrfNonce = nonce
        }
        return signature
      })
      .finally(() => {
        csrfRequest = null
      })
  }
  return csrfRequest
}

api.interceptors.request.use(async (config: InternalAxiosRequestConfig) => {
  const dynamicBase = await resolveApiBaseUrl()
  if (dynamicBase) {
    config.baseURL = dynamicBase.replace(/\/+$/, '') + '/api/v1'
  }

  const method = (config.method ?? 'get').toLowerCase()
  const isLogin = config.url === '/login' || config.url?.endsWith('/login')
  const isRefresh = config.url === '/refresh' || config.url?.endsWith('/refresh')

  if (!['get', 'head', 'options'].includes(method) && !isLogin) {
    await ensureCsrfSignature()
  }

  if (config.headers) {
    if (csrfSignature) {
      config.headers['X-XSRF-TOKEN'] = csrfSignature
    }
    if (csrfNonce) {
      config.headers['X-XSRF-NONCE'] = csrfNonce
    }
    if (desktopAccessToken) {
      config.headers['Authorization'] = `Bearer ${desktopAccessToken}`
    }
    if (isRefresh && desktopRefreshToken) {
      config.headers['X-POS-REFRESH-TOKEN'] = desktopRefreshToken
    }
  }

  return config
})

let isRefreshing = false
let failedQueue: Array<{ resolve: (v: unknown) => void; reject: (e: unknown) => void }> = []

function processQueue(error: unknown) {
  failedQueue.forEach((p) => (error ? p.reject(error) : p.resolve(undefined)))
  failedQueue = []
}

api.interceptors.response.use(
  (res: AxiosResponse) => res,
  async (err: AxiosError) => {
    const originalRequest = err.config as (InternalAxiosRequestConfig & { _retry?: boolean }) | undefined

    if (shouldSuppressUpdateConnectionError(err)) return Promise.reject(err)

    const isUpdateCheck =
      originalRequest?.url?.includes('/update/check') || err.config?.url?.includes('/update/check')

    // Try refresh on 401 (except login, refresh, client-log, and update-check endpoints)
    if (
      err.response?.status === 401
      && !isUpdateCheck
      && originalRequest
      && !originalRequest.url?.includes('/login')
      && !originalRequest.url?.includes('/refresh')
      && !originalRequest.url?.includes('/client-log')
      && !originalRequest._retry
    ) {
      if (isRefreshing) {
        return new Promise((resolve, reject) => {
          failedQueue.push({ resolve, reject })
        }).then(() => api(originalRequest))
      }

      // On desktop runtime, avoid sending a doomed POST /refresh with no refresh token
      // (prevents spurious 401 warnings in the error log when logged out or on fresh install).
      if (isDesktopEnv() && !desktopRefreshToken) {
        clearDesktopAuthState()
        try {
          await window.electronAPI?.auth?.clearSession?.()
        } catch {
          // Best-effort clear.
        }
        localStorage.removeItem('pos_auth')
        if (window.location.pathname !== '/login') {
          window.location.assign('/login')
        }
        return Promise.reject(err)
      }

      originalRequest._retry = true
      isRefreshing = true

      try {
        const refreshRes = await api.post('/refresh')
        const rotated = refreshRes.data?.data as
          | { access_token?: string; refresh_token?: string }
          | undefined
        if (rotated?.access_token && rotated?.refresh_token) {
          setDesktopTokens(rotated.access_token, rotated.refresh_token)
          await window.posRuntime?.setDesktopSession?.(rotated.access_token, rotated.refresh_token)
        }
        processQueue(null)
        return api(originalRequest)
      } catch (refreshErr) {
        processQueue(refreshErr)
        clearDesktopAuthState()
        try {
          await window.electronAPI?.auth?.clearSession?.()
        } catch {
          // Best-effort clear.
        }
        localStorage.removeItem('pos_auth')
        if (window.location.pathname !== '/login') {
          window.location.assign('/login')
        }
        return Promise.reject(refreshErr)
      } finally {
        isRefreshing = false
      }
    }

    // Handle 403 force_password_change cleanly in-state (no page reload flicker loop).
    const data = err.response?.data as Record<string, unknown> | undefined
    const errors = data?.errors as Record<string, unknown> | undefined
    if (err.response?.status === 403 && errors?.force_password_change && !isUpdateCheck) {
      if (forcePasswordChangeHandler) {
        forcePasswordChangeHandler()
      }
      return Promise.reject(err)
    }

    const isGlobalErrorHidden =
      err.config && (err.config as unknown as Record<string, unknown>).hideGlobalError
    if (isGlobalErrorHidden || isUpdateCheck) {
      return Promise.reject(err)
    }

    const errData = err.response?.data as Record<string, unknown> | undefined
    const message =
      (errData?.message as string) || (errData?.error as string) || 'حدث خطأ في الاتصال بالخادم'

    if (err.response?.status === 422 && data?.errors) {
      const firstError = Object.values(data.errors)[0] as string[] | undefined
      toast.error(firstError?.[0] || 'بيانات غير صحيحة')
    } else if (err.response?.status !== 401 && err.code !== 'ERR_CANCELED') {
      toast.error(message)
    }

    return Promise.reject(err)
  },
)

export default api
