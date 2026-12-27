import { invoke } from '@tauri-apps/api/core';

export interface RuntimeInfo {
  api_base_url: string;
  version: string;
  channel: string;
  runtime_mode: string;
}

export interface HealthData {
  status: string;
  critical_failed: boolean;
  version: string;
  channel: string;
  database: string;
  db_connected: boolean;
}

interface ApiEnvelope<TData> {
  status: 'success' | 'error';
  message: string;
  data?: TData;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function isDesktopRuntime(): boolean {
  if (typeof window === 'undefined') return false;
  return (
    isTauriRuntime()
    || window.location.protocol === 'app:'
    || window.location.hostname === 'tauri.localhost'
  );
}

export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (isTauriRuntime()) {
    return invoke<RuntimeInfo>('get_runtime_info');
  }
  return {
    api_base_url: '',
    version: '0.1.0-alpha.7',
    channel: 'alpha',
    runtime_mode: 'web',
  };
}

export async function fetchHealth(apiBaseUrl: string): Promise<HealthData> {
  const endpoint = `${apiBaseUrl}/api/v1/health`;
  const response = await fetch(endpoint);
  if (!response.ok) {
    throw new Error(`HTTP ${response.status}`);
  }
  const payload = (await response.json()) as ApiEnvelope<HealthData>;
  if (!payload.data) {
    throw new Error('Missing health payload');
  }
  return payload.data;
}

export async function initRuntimeBridge(): Promise<RuntimeInfo> {
  const info = await getRuntimeInfo();
  if (typeof window === 'undefined') return info;

  if (info.api_base_url) {
    window.API_BASE_URL = info.api_base_url;
  }

  if (isTauriRuntime()) {
    if (!window.posRuntime) {
      window.posRuntime = {
        getApiBaseUrl: async () => info.api_base_url || null,
        getDeltaCapability: async () => ({ capable: false, protocol: 1 }),
        enableLanAccess: async () => ({
          enabled: false,
          port: 8443,
          protocol: 'https',
          error: 'خدمة الوصول عبر الشبكة المحلية قيد التفعيل في المرحلة 8 (Tauri Desktop).',
        }),
        disableLanAccess: async () => ({
          enabled: false,
          port: 8443,
          protocol: 'https',
        }),
        applyStagedDelta: async () => ({
          ok: false,
          error: 'تحديثات سطح المكتب الأصلية قيد التفعيل في المرحلة 8.',
        }),
      };
    }

    if (!window.electronAPI) {
      window.electronAPI = {
        getVersion: async () => info.version,
        getQZCert: async () => null,
        signQZMessage: async () => null,
        backup: {
          restore: async () => ({
            success: false,
            error: 'استعادة النسخة الاحتياطية الأصلية قيد التفعيل في المرحلة 8 (Tauri Desktop).',
          }),
        },
        auth: {
          clearSession: async () => ({ success: true }),
          recoverPassword: async () => ({
            success: false,
            error: 'استعادة كلمة المرور المحلية عبر سطح المكتب قيد التفعيل في المرحلة 8.',
          }),
        },
        setup: {
          getInitialAdmin: async () => null,
          acknowledgeInitialAdmin: async () => ({ success: true }),
          factoryReset: async () => ({
            success: false,
            error: 'إعادة ضبط المصنع الأصلية قيد التفعيل في المرحلة 8 (Tauri Desktop).',
          }),
        },
      };
    }
  }

  return info;
}
