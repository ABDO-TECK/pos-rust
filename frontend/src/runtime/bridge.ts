import { invoke } from '@tauri-apps/api/core';
import { clearDesktopAuthState, setDesktopTokens } from '../api/axios';

export interface RuntimeInfo {
  api_base_url: string;
  version: string;
  channel: string;
  runtime_mode: string;
}

interface DesktopSession {
  access_token: string;
  refresh_token: string;
}

export interface HealthData {
  status: string;
  critical_failed: boolean;
  version: string;
  channel: string;
  database: string;
  db_connected: boolean;
}

interface SaveBackupDialogResult {
  saved: boolean;
  cancelled: boolean;
  path: string | null;
  filename: string | null;
}

interface PickedBackupFile {
  cancelled: boolean;
  path: string | null;
  filename: string | null;
  size_bytes: number;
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
    version: '0.1.0-beta.6',
    channel: 'beta',
    runtime_mode: 'web',
  };
}

async function waitForDesktopApiBaseUrl(initial: RuntimeInfo): Promise<RuntimeInfo> {
  if (initial.api_base_url) return initial;
  const deadline = Date.now() + 60_000;
  let latest = initial;
  while (Date.now() < deadline) {
    try {
      const recovery = await invoke<unknown>('get_recovery_state');
      if (recovery) {
        return latest;
      }
      latest = await invoke<RuntimeInfo>('get_runtime_info');
      if (latest.api_base_url) {
        return latest;
      }
    } catch {
      // Keep polling briefly while the Tauri runtime finishes bootstrap.
    }
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
  return latest;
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
  let info = await getRuntimeInfo();
  if (typeof window === 'undefined') return info;

  if (isTauriRuntime() && !info.api_base_url) {
    info = await waitForDesktopApiBaseUrl(info);
  }

  if (info.api_base_url) {
    window.API_BASE_URL = info.api_base_url;
  }

  if (isTauriRuntime()) {
    try {
      const session = await invoke<DesktopSession | null>('get_desktop_session');
      if (session?.access_token) {
        setDesktopTokens(session.access_token, session.refresh_token);
      }
    } catch {
      // No active desktop session yet.
    }

    if (!window.posRuntime) {
      window.posRuntime = {
        getApiBaseUrl: async () => {
          const latest = await invoke<RuntimeInfo>('get_runtime_info');
          return latest.api_base_url || null;
        },
        setDesktopSession: async (accessToken: string, refreshToken: string) =>
          invoke<boolean>('set_desktop_session', { accessToken, refreshToken }),
        getDesktopSession: async () =>
          invoke<DesktopSession | null>('get_desktop_session'),
        getDeltaCapability: async () => ({ capable: true, protocol: 2 }),
        enableLanAccess: async () => invoke('enable_lan_access'),
        disableLanAccess: async () => invoke('disable_lan_access'),
        applyStagedDelta: async () => {
          try {
            return await invoke<UpdateApplyOutcome>('apply_online_update', {});
          } catch (err) {
            return { ok: false, error: String(err) };
          }
        },
        pickUpdateFile: async () => {
          try {
            return await invoke<PickedUpdateFile>('pick_update_file');
          } catch (err) {
            return { cancelled: true, error: String(err) };
          }
        },
        applyLocalUpdateFile: async (path: string) => {
          try {
            return await invoke<UpdateApplyOutcome>('apply_local_update_file', { path });
          } catch (err) {
            return { ok: false, error: String(err) };
          }
        },
        applyOnlineUpdate: async (channel: 'stable' | 'beta') => {
          try {
            return await invoke<UpdateApplyOutcome>('apply_online_update', { channel });
          } catch (err) {
            return { ok: false, error: String(err) };
          }
        },
        setZoom: async (factor: number) => invoke<number>('set_window_zoom', { factor }),
        printer: {
          listPrinters: async () => invoke<SystemPrinterInfo[]>('list_system_printers'),
          printBitmap: async (payload: PrintBitmapPayload) =>
            invoke<PrintJobResult>('print_bitmap_job', { payload }),
          printPdf: async (payload: {
            printer_name?: string | null;
            pdf_base64: string;
            job_name?: string;
          }) => invoke<PrintJobResult>('print_pdf_job', { payload }),
          openCashDrawer: async (printerName?: string | null) =>
            invoke<PrintJobResult>('kick_cash_drawer', { printerName: printerName ?? null }),
          printTestPage: async (printerName?: string | null, mode?: string | null) =>
            invoke<PrintJobResult>('print_test_page_cmd', {
              printerName: printerName ?? null,
              mode: mode ?? null,
            }),
        },
      };
    }

    if (!window.electronAPI) {
      window.electronAPI = {
        getVersion: async () => invoke<string>('get_app_version'),
        getQZCert: async () => invoke<string | null>('get_qz_cert'),
        signQZMessage: async (data: string) => invoke<string | null>('sign_qz_message', { toSign: data }),
        backup: {
          save: async () => {
            try {
              return await invoke<SaveBackupDialogResult>('save_backup_dialog');
            } catch (err) {
              return { saved: false, cancelled: false, error: String(err) };
            }
          },
          pickFile: async () => {
            try {
              return await invoke<PickedBackupFile>('pick_backup_file');
            } catch (err) {
              return { cancelled: true, error: String(err) };
            }
          },
          restoreFromPath: async (path: string) => {
            try {
              const safetyBackup = await invoke<string>('restore_backup_from_path', { path });
              return { success: true, safetyBackup };
            } catch (err) {
              return { success: false, error: String(err) };
            }
          },
          restore: async () => {
            try {
              const picked = await invoke<PickedBackupFile>('pick_backup_file');
              if (picked.cancelled || !picked.path) {
                return { success: false, cancelled: true };
              }
              await invoke<string>('restore_backup_from_path', { path: picked.path });
              return { success: true };
            } catch (err) {
              return { success: false, error: String(err) };
            }
          },
        },
        auth: {
          clearSession: async () => {
            clearDesktopAuthState();
            try {
              await invoke<boolean>('clear_desktop_session');
              return { success: true };
            } catch (err) {
              return { success: false, error: String(err) };
            }
          },
          recoverPassword: async (payload: { email: string; password: string }) => {
            try {
              await invoke<boolean>('recover_password', { payload });
              return { success: true };
            } catch (err) {
              return { success: false, error: String(err) };
            }
          },
        },
        setup: {
          getInitialAdmin: async () => invoke('get_initial_admin'),
          acknowledgeInitialAdmin: async () => {
            await invoke<boolean>('acknowledge_initial_admin');
            return { success: true };
          },
          factoryReset: async (options: { confirmationToken: string }) => {
            try {
              await invoke<boolean>('factory_reset', { payload: options });
              return { success: true, adminSetupRequired: true };
            } catch (err) {
              return { success: false, error: String(err) };
            }
          },
        },
      };
    }
  }

  return info;
}
