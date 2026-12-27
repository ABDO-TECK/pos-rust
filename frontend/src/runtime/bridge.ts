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

export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (isTauriRuntime()) {
    return invoke<RuntimeInfo>('get_runtime_info');
  }
  return {
    api_base_url: '',
    version: '0.1.0-alpha.1',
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
