import React, { useEffect } from 'react';
import ReactDOM from 'react-dom/client';
import './store/themeStore';
import App from './App';
import './i18n';
import './styles/_index.css';
import { initOfflineSync } from './utils/offlineSync';
import { logError, flushNow } from './utils/clientLogger';
import useAuthStore from './store/authStore';
import { initRuntimeBridge, isDesktopRuntime } from './runtime/bridge';

export function OfflineSyncManager() {
  const hasHydrated = useAuthStore((state) => state._hasHydrated);
  const isAuthenticated = useAuthStore((state) => state.isAuthenticated);
  const sessionRefreshRequired = useAuthStore((state) => state.sessionRefreshRequired);
  const user = useAuthStore((state) => state.user);

  useEffect(() => {
    if (
      !hasHydrated
      || !isAuthenticated
      || sessionRefreshRequired
      || !user
      || user.force_password_change === 1
      || user.id <= 0
      || !Number.isInteger(user.branch_id)
      || user.branch_id <= 0
    ) {
      return;
    }

    const owner = { ownerUserId: user.id, branchId: user.branch_id };
    return initOfflineSync(owner, () => {
      const current = useAuthStore.getState();
      return (
        current.isAuthenticated
        && current.user?.id === owner.ownerUserId
        && current.user.branch_id === owner.branchId
      );
    });
  }, [hasHydrated, isAuthenticated, user]);

  return null;
}

window.addEventListener('error', (event) => {
  const msg = event.message || '';
  if (isDesktopRuntime() && (msg.includes('ServiceWorker') || msg.includes('registerSW.js'))) {
    return;
  }
  logError(msg || 'Unhandled error', {
    stack: event.error?.stack,
    url: event.filename,
    extra: `line: ${event.lineno}, col: ${event.colno}`,
  });
});

window.addEventListener('unhandledrejection', (event) => {
  const reason = event.reason;
  const msg = reason?.message || '';
  if (isDesktopRuntime() && (msg.includes('ServiceWorker') || msg.includes('registerSW.js'))) {
    return;
  }
  logError(msg || 'Unhandled promise rejection', {
    stack: reason?.stack,
  });
});

window.addEventListener('beforeunload', () => {
  flushNow();
});

if (!isDesktopRuntime() && 'serviceWorker' in navigator) {
  import('virtual:pwa-register')
    .then(({ registerSW }) => {
      registerSW({
        immediate: true,
        onOfflineReady() {
          console.log('[SW] App ready to work offline');
        },
        onRegisterError(error: unknown) {
          console.error('[SW] Service Worker registration failed:', error);
        },
      });
    })
    .catch((err) => {
      console.error('[SW] Failed to load PWA register module:', err);
    });
}

document.addEventListener(
  'wheel',
  (event) => {
    const activeElement = document.activeElement as HTMLInputElement | null;
    if (activeElement?.type === 'number') {
      event.preventDefault();
    }
  },
  { passive: false },
);

async function initApp() {
  try {
    const info = await initRuntimeBridge();
    if (info.api_base_url) {
      console.log('[Init] Dynamic API base URL resolved:', info.api_base_url);
    }
  } catch (err) {
    console.warn('[Init] Failed to initialize runtime bridge:', err);
  }

  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <OfflineSyncManager />
      <App />
    </React.StrictMode>,
  );
}

void initApp();
