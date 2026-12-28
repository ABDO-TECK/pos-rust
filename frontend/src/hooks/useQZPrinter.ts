/**
 * useQZPrinter — React hook wired directly to the built-in native POS Rust Print Engine.
 * Keeps existing hook API intact for zero regression across all modals and pages.
 */
import { useState, useEffect, useCallback } from 'react'
import {
  listPrinters,
  getSavedPrinter,
  savePrinter,
  printHTML,
  printPDFBase64,
  openCashDrawer,
} from '../utils/qzPrint'
import type { QZPrintResult, QZRemoteErrorDetails, QZStatus } from '../utils/qzPrint'

import { extractApiError } from '../utils/apiError'

function getErrorMessage(error: unknown): string {
  if (typeof error === 'string' && error.trim()) return error.trim()
  if (error instanceof Error && error.message.trim()) return error.message.trim()
  return extractApiError(error, 'فشلت عملية الطباعة')
}

export default function useQZPrinter() {
  const [qzStatus, setQzStatus] = useState<QZStatus>('connecting')
  const [printers, setPrinters] = useState<string[]>([])
  const [selectedPrinter, setSelectedPrinter] = useState(getSavedPrinter() ?? '')
  const [showPrinterPicker, setShowPrinterPicker] = useState(false)
  const [printing, setPrinting] = useState(false)
  const [remoteError, setRemoteError] = useState<QZRemoteErrorDetails | null>(null)

  const loadPrinters = useCallback(async () => {
    try {
      const list = await listPrinters()
      setPrinters(list)
      setRemoteError(null)
      setQzStatus('ready')
      const saved = getSavedPrinter()
      if (saved && list.includes(saved)) {
        setSelectedPrinter(saved)
      } else if (list.length > 0 && !saved) {
        savePrinter(list[0])
        setSelectedPrinter(list[0])
      }
    } catch {
      setQzStatus('ready')
    }
  }, [])

  useEffect(() => {
    void loadPrinters()
  }, [loadPrinters])

  const handlePrinterSelect = useCallback((name: string) => {
    savePrinter(name)
    setSelectedPrinter(name)
    setShowPrinterPicker(false)
  }, [])

  const retryConnect = useCallback(() => {
    setQzStatus('connecting')
    void loadPrinters()
  }, [loadPrinters])

  const qzPrint = useCallback(async (html: string): Promise<QZPrintResult> => {
    if (!selectedPrinter) {
      setShowPrinterPicker(true)
      return { ok: false, error: 'لم يتم اختيار طابعة' }
    }
    setPrinting(true)
    try {
      await printHTML(html, selectedPrinter)
      return { ok: true }
    } catch (error) {
      return { ok: false, error: getErrorMessage(error) }
    } finally {
      setPrinting(false)
    }
  }, [selectedPrinter])

  const qzPrintPDF = useCallback(async (base64: string): Promise<QZPrintResult> => {
    if (!selectedPrinter) {
      setShowPrinterPicker(true)
      return { ok: false, error: 'لم يتم اختيار طابعة' }
    }
    setPrinting(true)
    try {
      await printPDFBase64(base64, selectedPrinter)
      return { ok: true }
    } catch (error) {
      return { ok: false, error: getErrorMessage(error) }
    } finally {
      setPrinting(false)
    }
  }, [selectedPrinter])

  const kickDrawer = useCallback(async (): Promise<QZPrintResult> => {
    try {
      await openCashDrawer(selectedPrinter || null)
      return { ok: true }
    } catch (error) {
      return { ok: false, error: getErrorMessage(error) }
    }
  }, [selectedPrinter])

  return {
    qzStatus,
    qzReady: qzStatus === 'ready',
    printers,
    selectedPrinter,
    showPrinterPicker,
    setShowPrinterPicker,
    handlePrinterSelect,
    printing,
    qzPrint,
    qzPrintPDF,
    kickDrawer,
    remoteError,
    retryConnect,
  }
}
