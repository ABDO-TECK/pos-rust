import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import { login as loginApi, logout as logoutApi, getCsrfCookie, getMe } from '../api/endpoints'
import {
  clearDesktopAuthState,
  getDesktopAccessToken,
  getDesktopRefreshToken,
  registerForcePasswordChangeHandler,
  setCsrfPair,
  setDesktopTokens,
} from '../api/axios'
import { isDesktopRuntime } from '../runtime/bridge'

interface User {
  id: number
  name: string
  email: string
  role: string
  branch_id: number
  force_password_change?: number
}

interface AuthState {
  user: User | null
  token: string | null
  isAuthenticated: boolean
  _hasHydrated: boolean
  sessionRefreshRequired: boolean
  setHasHydrated: (val: boolean) => void
  setSessionRefreshRequired: (val: boolean) => void
  login: (email: string, password: string) => Promise<User>
  refreshSession: () => Promise<void>
  logout: () => Promise<void>
  requireReauthentication: () => Promise<void>
  setUser: (user: User | null) => void
}

async function clearOfflineCache(): Promise<void> {
  try {
    const { clearAllCache } = await import('../utils/idb')
    await clearAllCache()
  } catch (error) {
    console.error('Failed to clear IDB cache on logout', error)
  }
}

const useAuthStore = create<AuthState>()(
  persist(
    (set) => ({
      user: null,
      token: null,
      isAuthenticated: false,
      _hasHydrated: false,
      sessionRefreshRequired: false,

      setHasHydrated: (val) => set({ _hasHydrated: val }),
      setSessionRefreshRequired: (val) => set({ sessionRefreshRequired: val }),

      login: async (email, password) => {
        try {
          const csrfRes = await getCsrfCookie()
          const csrfData = csrfRes?.data?.data as
            | { csrf_token?: string; csrf_nonce?: string }
            | undefined
          setCsrfPair(csrfData?.csrf_token ?? null, csrfData?.csrf_nonce ?? null)
        } catch {
          // Request interceptor will retry fetching CSRF before mutating requests.
        }
        const res = await loginApi({ email, password })
        const payload = res.data.data as unknown as {
          user: User
          access_token?: string
          refresh_token?: string
        }
        if (payload.access_token && payload.refresh_token) {
          setDesktopTokens(payload.access_token, payload.refresh_token)
          try {
            await window.posRuntime?.setDesktopSession?.(payload.access_token, payload.refresh_token)
          } catch (error) {
            console.warn('Failed to persist desktop session in Rust memory', error)
          }
        }
        set({
          user: payload.user,
          token: null,
          isAuthenticated: true,
          sessionRefreshRequired: false,
        })
        return payload.user
      },

      refreshSession: async () => {
        if (isDesktopRuntime() && !getDesktopAccessToken() && !getDesktopRefreshToken()) {
          await clearOfflineCache()
          set({ user: null, token: null, isAuthenticated: false, sessionRefreshRequired: false })
          return
        }
        try {
          const res = await getMe()
          const user = res.data.data as unknown as User
          if (user) set({ user, isAuthenticated: true, sessionRefreshRequired: false })
        } catch (error: unknown) {
          const response = (
            error as {
              response?: {
                status?: number
                data?: { errors?: Record<string, unknown> }
              }
            }
          ).response
          const forcePasswordChange = response?.data?.errors?.force_password_change

          if (response?.status === 403 && forcePasswordChange) {
            set((state) => ({
              user: state.user ? { ...state.user, force_password_change: 1 } : null,
              sessionRefreshRequired: false,
            }))
            return
          }

          if (response?.status === 401) {
            clearDesktopAuthState()
            try {
              await window.electronAPI?.auth?.clearSession?.()
            } catch {
              // Best-effort clear.
            }
            await clearOfflineCache()
            set({ user: null, token: null, isAuthenticated: false, sessionRefreshRequired: false })
            return
          }

          console.warn('Failed to refresh authenticated session', error)
          set({ sessionRefreshRequired: false })
        }
      },

      logout: async () => {
        try {
          await logoutApi()
        } catch {
          // Proceed with local cleanup even if backend session was already revoked.
        }
        clearDesktopAuthState()
        try {
          await window.electronAPI?.auth?.clearSession?.()
        } catch (error) {
          console.warn('Failed to clear desktop session after logout', error)
        }
        await clearOfflineCache()
        set({ user: null, token: null, isAuthenticated: false, sessionRefreshRequired: false })
      },

      requireReauthentication: async () => {
        clearDesktopAuthState()
        try {
          await window.electronAPI?.auth?.clearSession?.()
        } catch {
          // Best-effort clear.
        }
        await clearOfflineCache()
        set({ user: null, token: null, isAuthenticated: false, sessionRefreshRequired: false })
        if (window.location.pathname !== '/login') {
          window.location.assign('/login')
        }
      },

      setUser: (user) => set({ user }),
    }),
    {
      name: 'pos_auth',
      partialize: (s) => ({ user: s.user, isAuthenticated: s.isAuthenticated }),
      onRehydrateStorage: () => (state) => {
        state?.setHasHydrated(true)
        state?.setSessionRefreshRequired(state.isAuthenticated)
      },
    },
  ),
)

registerForcePasswordChangeHandler(() => {
  const current = useAuthStore.getState()
  if (current.user && current.user.force_password_change !== 1) {
    current.setUser({ ...current.user, force_password_change: 1 })
  }
})

export default useAuthStore
