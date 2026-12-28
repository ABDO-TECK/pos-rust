interface ElectronAPI {
  getVersion: () => Promise<string>;
  getQZCert: () => Promise<string | null>;
  signQZMessage: (data: string) => Promise<string | null>;
  backup?: {
    save?: () => Promise<{
      saved: boolean;
      cancelled?: boolean;
      path?: string | null;
      filename?: string | null;
      error?: string;
    }>;
    pickFile?: () => Promise<{
      cancelled: boolean;
      path?: string | null;
      filename?: string | null;
      size_bytes?: number;
      error?: string;
    }>;
    restoreFromPath?: (path: string) => Promise<{
      success: boolean;
      safetyBackup?: string;
      error?: string;
    }>;
    restore: () => Promise<{
      success: boolean;
      cancelled?: boolean;
      error?: string;
    }>;
  };
  auth?: {
    clearSession: () => Promise<{ success: boolean; error?: string }>;
    recoverPassword: (payload: { email: string; password: string }) => Promise<{
      success: boolean;
      error?: string;
    }>;
  };
  setup?: {
    getInitialAdmin: () => Promise<{
      email: string;
      name: string;
      password: string;
      forcePasswordChange: boolean;
    } | null>;
    acknowledgeInitialAdmin: () => Promise<{ success: boolean }>;
    factoryReset: (options: { confirmationToken: string }) => Promise<{
      success: boolean;
      cancelled?: boolean;
      adminSetupRequired?: boolean;
      error?: string;
    }>;
  };
  updater?: {
    download: () => Promise<UpdaterStatus>;
    install: () => Promise<UpdaterStatus>;
    getStatus: () => Promise<UpdaterStatus>;
    onStatus: (callback: (status: UpdaterStatus) => void) => () => void;
  };
}

interface SystemPrinterInfo {
  name: string;
  is_default: boolean;
  status: string;
  driver_name?: string | null;
  port_name?: string | null;
}

interface PrintBitmapPayload {
  printer_name?: string | null;
  width: number;
  height: number;
  format: 'mono1' | 'rgba';
  pixels_base64: string;
  paper_width_mm?: number;
  mode?: 'auto' | 'gdi' | 'escpos';
  cut_paper?: boolean;
  open_drawer?: boolean;
  job_name?: string;
}

interface PrintJobResult {
  ok: boolean;
  printer: string;
  mode: string;
  bytes_written: number;
  message: string;
}

interface PickedUpdateFile {
  cancelled: boolean;
  path?: string | null;
  filename?: string | null;
  size_bytes?: number;
  kind?: 'xdelta' | 'tar_zst' | 'exe' | 'unknown' | null;
  sha256?: string | null;
  detected_version?: string | null;
  error?: string;
}

interface UpdateApplyOutcome {
  ok: boolean;
  mode?: 'staged_swap' | 'installer_launched' | 'up_to_date';
  version?: string | null;
  safety_backup?: string | null;
  requires_restart?: boolean;
  message?: string;
  error?: string;
}

interface Window {
  electronAPI?: ElectronAPI;
  posRuntime?: {
    getApiBaseUrl: () => Promise<string | null>;
    setDesktopSession?: (accessToken: string, refreshToken: string) => Promise<boolean>;
    getDesktopSession?: () => Promise<{ access_token: string; refresh_token: string } | null>;
    getDeltaCapability: () => Promise<{ capable: boolean; protocol: number }>;
    enableLanAccess: () => Promise<{
      enabled: boolean;
      port: number;
      protocol: 'https';
      firewallConfigured?: boolean;
      firewallRequired?: boolean;
      error?: string;
    }>;
    disableLanAccess: () => Promise<{
      enabled: boolean;
      port: number;
      protocol: 'https';
      firewallConfigured?: boolean;
      firewallRequired?: boolean;
      error?: string;
    }>;
    applyStagedDelta: (version: string) => Promise<{ ok: boolean; error?: string }>;
    pickUpdateFile?: () => Promise<PickedUpdateFile>;
    applyLocalUpdateFile?: (path: string) => Promise<UpdateApplyOutcome>;
    applyOnlineUpdate?: (channel: 'stable' | 'beta') => Promise<UpdateApplyOutcome>;
    setZoom?: (factor: number) => Promise<number>;
    printer?: {
      listPrinters: () => Promise<SystemPrinterInfo[]>;
      printBitmap: (payload: PrintBitmapPayload) => Promise<PrintJobResult>;
      printPdf: (payload: {
        printer_name?: string | null;
        pdf_base64: string;
        job_name?: string;
      }) => Promise<PrintJobResult>;
      openCashDrawer: (printerName?: string | null) => Promise<PrintJobResult>;
      printTestPage: (printerName?: string | null, mode?: string | null) => Promise<PrintJobResult>;
    };
  };
  API_BASE_URL?: string;
}

interface UpdaterStatus {
  state:
    | 'idle'
    | 'checking'
    | 'update_available'
    | 'update_not_available'
    | 'downloading'
    | 'ready_to_install'
    | 'restarting'
    | 'developer_only'
    | 'error';
  isPackaged: boolean;
  updateInfo?: { version?: string; [key: string]: unknown } | null;
  progress?: { percent?: number; transferred?: number; total?: number } | null;
  error?: string | null;
  canInstall?: boolean;
}
