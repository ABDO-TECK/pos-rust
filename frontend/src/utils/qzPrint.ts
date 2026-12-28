/**
 * Native built-in POS Print Engine client.
 * Routes all receipt, purchase invoice, barcode label, PDF, and cash-drawer
 * operations directly to the embedded Rust print engine (Desktop IPC or LAN API)
 * with zero external QZ Tray software required.
 *
 * Preserves legacy `qzPrint.ts` export names for 100% compatibility across the app.
 */

import api from '../api/axios'
import type { LabelProduct } from './barcodeLabelBuilder'
import { buildReceiptHTML, buildPurchaseReceiptHTML } from './receiptBuilder'
import {
  renderBarcodeLabelsToMono1,
  renderHtmlToMono1Fallback,
  renderLedgerStatementToMono1,
  renderPurchaseReceiptToMono1,
  renderReceiptToMono1,
  type LedgerStatementPrintData,
} from './printRenderer'

export type QZStatus = 'idle' | 'connecting' | 'ready' | 'error' | 'unavailable'

export interface QZRemoteErrorDetails {
  message: string
  certUrl: string
}

export type QZPrintResult =
  | { ok: true; error?: undefined }
  | { ok: false; error: string }

export interface NativePrinterConfig {
  printerName: string | null
  paperSize: '80mm' | '58mm' | 'A4'
  mode: 'auto' | 'gdi' | 'escpos'
  cutPaper: boolean
  openDrawerOnCash: boolean
}

type ReceiptSettings = Parameters<typeof buildReceiptHTML>[2]
type ReceiptPrintOptions = Parameters<typeof buildReceiptHTML>[4]

const STORAGE_KEY = 'pos_qz_printer'
const CONFIG_STORAGE_KEY = 'pos_printer_config'

const DEFAULT_CONFIG: NativePrinterConfig = {
  printerName: null,
  paperSize: '80mm',
  mode: 'auto',
  cutPaper: true,
  openDrawerOnCash: false,
}

export function getPrinterConfig(): NativePrinterConfig {
  try {
    const raw = localStorage.getItem(CONFIG_STORAGE_KEY)
    const parsed = raw ? (JSON.parse(raw) as Partial<NativePrinterConfig>) : {}
    const legacyName = localStorage.getItem(STORAGE_KEY) || null
    return {
      ...DEFAULT_CONFIG,
      ...parsed,
      printerName: parsed.printerName ?? legacyName,
    }
  } catch {
    return { ...DEFAULT_CONFIG, printerName: getSavedPrinter() }
  }
}

export function savePrinterConfig(partial: Partial<NativePrinterConfig>): NativePrinterConfig {
  const next: NativePrinterConfig = { ...getPrinterConfig(), ...partial }
  try {
    localStorage.setItem(CONFIG_STORAGE_KEY, JSON.stringify(next))
    if (next.printerName) {
      localStorage.setItem(STORAGE_KEY, next.printerName)
    }
  } catch {
    // Ignore storage errors.
  }
  return next
}

export function getSavedPrinter(): string | null {
  try {
    return localStorage.getItem(STORAGE_KEY) || null
  } catch {
    return null
  }
}

export function savePrinter(name: string): void {
  try {
    localStorage.setItem(STORAGE_KEY, name)
    savePrinterConfig({ printerName: name })
  } catch {
    // Ignore storage errors.
  }
}

function getNativePrinterBridge() {
  return typeof window !== 'undefined' ? window.posRuntime?.printer : undefined
}

export function isQZRemoteError(_error: unknown): _error is Error & QZRemoteErrorDetails {
  return false
}

export function isQZAvailable(): boolean {
  return typeof window !== 'undefined'
}

export function isQZConnected(): boolean {
  return typeof window !== 'undefined'
}

export async function connectQZ(): Promise<true> {
  return true
}

export function disconnectQZ(): void {
  // No persistent socket to close with the native Rust print engine.
}

export async function listSystemPrinters(): Promise<SystemPrinterInfo[]> {
  const bridge = getNativePrinterBridge()
  if (bridge?.listPrinters) {
    return bridge.listPrinters()
  }
  const res = await api.get<ApiResponse<{ printers: SystemPrinterInfo[] }>>('/printers')
  return Array.isArray(res.data?.data?.printers) ? res.data.data.printers : []
}

export async function listPrinters(): Promise<string[]> {
  const detailed = await listSystemPrinters()
  return detailed.map((p) => p.name)
}

async function sendBitmapJob(payload: PrintBitmapPayload): Promise<PrintJobResult> {
  const bridge = getNativePrinterBridge()
  if (bridge?.printBitmap) {
    return bridge.printBitmap(payload)
  }
  const res = await api.post<ApiResponse<PrintJobResult>>('/printers/print-bitmap', payload)
  return res.data.data
}

/** Prints a POS receipt using the crisp native Canvas2D -> Rust spooler pipeline. */
export async function printInvoice(
  invoice: Sale & { cashier_name?: string; amount_paid?: number; change_due?: number; items_count?: number },
  change = 0,
  settings: ReceiptSettings = {},
  printerName: string | null = null,
  paperSize?: string,
  options: ReceiptPrintOptions = {},
): Promise<void> {
  const cfg = getPrinterConfig()
  const targetPrinter = printerName ?? cfg.printerName
  if (!targetPrinter) throw new Error('لم يتم اختيار طابعة')
  const effectivePaper = paperSize ?? cfg.paperSize
  const bitmap = await renderReceiptToMono1(invoice, change, settings, effectivePaper, options)
  const openDrawer = cfg.openDrawerOnCash && invoice.payment_method === 'cash'
  await sendBitmapJob({
    printer_name: targetPrinter,
    ...bitmap,
    mode: cfg.mode,
    cut_paper: cfg.cutPaper,
    open_drawer: openDrawer,
    job_name: `Receipt #${invoice.id}`,
  })
}

/** Prints a purchase invoice via the native Rust print engine. */
export async function printPurchaseInvoice(
  invoice: PurchaseInvoice & { items_count?: number },
  settings: ReceiptSettings = {},
  printerName: string | null = null,
  paperSize?: string,
  options: ReceiptPrintOptions = {},
): Promise<void> {
  const cfg = getPrinterConfig()
  const targetPrinter = printerName ?? cfg.printerName
  if (!targetPrinter) throw new Error('لم يتم اختيار طابعة')
  const effectivePaper = paperSize ?? cfg.paperSize
  const bitmap = await renderPurchaseReceiptToMono1(invoice, settings, effectivePaper, options)
  await sendBitmapJob({
    printer_name: targetPrinter,
    ...bitmap,
    mode: cfg.mode,
    cut_paper: cfg.cutPaper,
    open_drawer: false,
    job_name: `Purchase #${invoice.id}`,
  })
}

/** Prints barcode labels directly with crisp pixel-aligned Code 128B bars. */
export async function printBarcodeLabels(
  products: LabelProduct[],
  copies = 1,
  printerName: string | null = null,
): Promise<void> {
  const cfg = getPrinterConfig()
  const targetPrinter = printerName ?? cfg.printerName
  if (!targetPrinter) throw new Error('لم يتم اختيار طابعة')
  const bitmap = renderBarcodeLabelsToMono1(products, copies)
  await sendBitmapJob({
    printer_name: targetPrinter,
    ...bitmap,
    mode: cfg.mode,
    cut_paper: cfg.cutPaper,
    open_drawer: false,
    job_name: 'POS Barcode Labels',
  })
}

/** Prints a customer or supplier ledger statement directly via the native Rust print engine. */
export async function printLedgerStatement(
  data: LedgerStatementPrintData,
  settings: ReceiptSettings = {},
  printerName: string | null = null,
  paperSize = 'A4',
): Promise<void> {
  const cfg = getPrinterConfig()
  const targetPrinter = printerName ?? cfg.printerName
  if (!targetPrinter) throw new Error('لم يتم اختيار طابعة')
  const bitmap = await renderLedgerStatementToMono1(data, settings, paperSize)
  await sendBitmapJob({
    printer_name: targetPrinter,
    ...bitmap,
    mode: cfg.mode,
    cut_paper: paperSize !== 'A4' && cfg.cutPaper,
    open_drawer: false,
    job_name: data.title,
  })
}

/** Generic HTML printing fallback routed through the native Rust print engine. */
export async function printHTML(
  html: string,
  printerName: string | null = null,
  paperSize?: string,
): Promise<void> {
  const cfg = getPrinterConfig()
  const targetPrinter = printerName ?? cfg.printerName
  if (!targetPrinter) throw new Error('لم يتم اختيار طابعة')
  const bitmap = await renderHtmlToMono1Fallback(html, paperSize ?? cfg.paperSize)
  await sendBitmapJob({
    printer_name: targetPrinter,
    ...bitmap,
    mode: cfg.mode,
    cut_paper: cfg.cutPaper,
    open_drawer: false,
    job_name: 'POS Document',
  })
}

/** Prints a base64 PDF document directly via the native Rust print engine. */
export async function printPDFBase64(
  base64Data: string,
  printerName: string | null = null,
): Promise<void> {
  const cfg = getPrinterConfig()
  const targetPrinter = printerName ?? cfg.printerName
  if (!targetPrinter) throw new Error('لم يتم اختيار طابعة')
  const bridge = getNativePrinterBridge()
  if (bridge?.printPdf) {
    await bridge.printPdf({
      printer_name: targetPrinter,
      pdf_base64: base64Data,
      job_name: 'POS PDF',
    })
    return
  }
  await api.post<ApiResponse<PrintJobResult>>('/printers/print-pdf', {
    printer_name: targetPrinter,
    pdf_base64: base64Data,
    job_name: 'POS PDF',
  })
}

/** Opens the RJ11 cash drawer connected to the selected printer. */
export async function openCashDrawer(printerName: string | null = null): Promise<PrintJobResult> {
  const targetPrinter = printerName ?? getPrinterConfig().printerName
  const bridge = getNativePrinterBridge()
  if (bridge?.openCashDrawer) {
    return bridge.openCashDrawer(targetPrinter)
  }
  const res = await api.post<ApiResponse<PrintJobResult>>('/printers/cash-drawer', {
    printer_name: targetPrinter,
  })
  return res.data.data
}

/** Prints a diagnostic test slip directly from the Rust engine. */
export async function printTestPage(
  printerName: string | null = null,
  mode?: 'auto' | 'gdi' | 'escpos',
): Promise<PrintJobResult> {
  const cfg = getPrinterConfig()
  const targetPrinter = printerName ?? cfg.printerName
  const effectiveMode = mode ?? cfg.mode
  const bridge = getNativePrinterBridge()
  if (bridge?.printTestPage) {
    return bridge.printTestPage(targetPrinter, effectiveMode)
  }
  const res = await api.post<ApiResponse<PrintJobResult>>('/printers/test', {
    printer_name: targetPrinter,
    mode: effectiveMode,
  })
  return res.data.data
}

// Keep unused import check satisfied for buildReceiptHTML/buildPurchaseReceiptHTML consumers.
export { buildReceiptHTML, buildPurchaseReceiptHTML }
