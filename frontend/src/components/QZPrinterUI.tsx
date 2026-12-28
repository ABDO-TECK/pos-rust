/**
 * Reusable printer UI components wired to the native built-in POS Print Engine.
 * Includes: QZStatusBar, QZPrinterPicker, and QZPrintButton.
 */
import { Printer, Settings, X } from 'lucide-react'
import type { CSSProperties, MouseEvent } from 'react'
import styles from './QZPrinterUI.module.css'

interface QZStatusBarProps {
  status: string
  printer: string
  onPickPrinter?: () => void
  remoteError?: { message: string; certUrl: string } | null
  onRetry?: () => void
}

interface QZPrinterPickerProps {
  printers: readonly string[]
  selectedPrinter: string
  onSelect: (printer: string) => void
  onClose: () => void
}

type PrintHandler = {
  handlePrint(paperSize?: string): void | Promise<void>
}['handlePrint']

interface QZPrintButtonProps {
  qzReady: boolean
  printing: boolean
  onQZPrint: PrintHandler
  onBrowserPrint: PrintHandler
  onPickPrinter?: () => void
  multiSize?: boolean
  label?: string
  size?: string
  style?: CSSProperties
}

/** Theme-aware printer status bar. */
export function QZStatusBar({ status, printer, onPickPrinter }: QZStatusBarProps) {
  const cfg: Record<string, { bg: string; border: string; text: string; label: string }> = {
    idle: {
      bg: 'rgba(148, 163, 184, 0.12)',
      border: 'rgba(148, 163, 184, 0.3)',
      text: 'var(--text-muted)',
      label: 'الطباعة المباشرة: جاري التحضير…',
    },
    connecting: {
      bg: 'rgba(245, 158, 11, 0.12)',
      border: 'rgba(245, 158, 11, 0.3)',
      text: '#f59e0b',
      label: 'الطباعة المباشرة: جاري قراءة الطابعات…',
    },
    ready: {
      bg: 'rgba(34, 197, 94, 0.12)',
      border: 'rgba(34, 197, 94, 0.3)',
      text: '#22c55e',
      label: printer
        ? `الطابعة ✓ — ${printer.length > 28 ? `${printer.slice(0, 28)}…` : printer}`
        : 'الطباعة المباشرة جاهزة — انقر لاختيار الطابعة',
    },
    error: {
      bg: 'rgba(239, 68, 68, 0.12)',
      border: 'rgba(239, 68, 68, 0.3)',
      text: '#ef4444',
      label: 'تعذر الوصول للطابعة',
    },
    unavailable: {
      bg: 'rgba(148, 163, 184, 0.12)',
      border: 'rgba(148, 163, 184, 0.3)',
      text: 'var(--text-muted)',
      label: 'طباعة المتصفح',
    },
  }
  const { bg, border, text, label } = cfg[status] ?? cfg.idle

  return (
    <div
      onClick={status === 'ready' ? onPickPrinter : undefined}
      title={status === 'ready' ? 'انقر لتغيير الطابعة' : undefined}
      style={{
        padding: '0.35rem 0.6rem',
        background: bg,
        border: `1px solid ${border}`,
        color: text,
        borderRadius: 'var(--radius)',
        fontSize: '0.72rem',
        fontWeight: 600,
        cursor: status === 'ready' ? 'pointer' : 'default',
        display: 'flex',
        alignItems: 'center',
        gap: '0.3rem',
      }}
    >
      {status === 'ready' && <Settings size={11} />}
      {label}
    </div>
  )
}

/** Printer picker modal. */
export function QZPrinterPicker({ printers, selectedPrinter, onSelect, onClose }: QZPrinterPickerProps) {
  return (
    <div
      className="modal-overlay"
      style={{ zIndex: 1100 }}
      onClick={(event: MouseEvent<HTMLDivElement>) => event.target === event.currentTarget && onClose()}
    >
      <div className="modal" style={{ maxWidth: '380px' }}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: '1rem' }}>
          <h3 style={{ fontWeight: 700 }}>اختر الطابعة</h3>
          <button className="btn btn-ghost btn-icon" onClick={onClose}><X size={18} /></button>
        </div>
        {printers.length === 0 ? (
          <p style={{ color: 'var(--text-muted)', textAlign: 'center', padding: '1rem' }}>لا توجد طابعات متاحة</p>
        ) : (
          <div style={{ display: 'flex', flexDirection: 'column', gap: '0.4rem' }}>
            {printers.map((p) => (
              <button
                key={p}
                onClick={() => onSelect(p)}
                className={`${styles.qzPrinterItem} ${p === selectedPrinter ? styles.selected : ''}`}
              >
                <Printer size={16} style={{ color: p === selectedPrinter ? 'var(--primary)' : 'var(--text-muted)' }} />
                {p}
              </button>
            ))}
          </div>
        )}
        <button
          className="btn btn-ghost"
          style={{ width: '100%', justifyContent: 'center', marginTop: '0.75rem' }}
          onClick={onClose}
        >
          إغلاق
        </button>
      </div>
    </div>
  )
}

/** Smart print button supporting direct printing (80mm/A4) and browser fallback. */
export function QZPrintButton({
  qzReady,
  printing,
  onQZPrint,
  onBrowserPrint,
  onPickPrinter,
  multiSize = false,
  label = 'طباعة',
  size = 'sm',
  style = {},
}: QZPrintButtonProps) {
  if (qzReady) {
    return (
      <div style={{ display: 'inline-flex', gap: '0.25rem', alignItems: 'center', ...style }}>
        {multiSize ? (
          <>
            <button
              className={`btn btn-primary btn-${size}`}
              onClick={() => onQZPrint('80mm')}
              disabled={printing}
              title="طباعة مباشرة (80mm)"
            >
              {printing ? <span className="spinner" style={{ width: 14, height: 14 }} /> : <Printer size={15} />}
              {printing ? 'جاري…' : 'طباعة (80mm)'}
            </button>
            <button
              className={`btn btn-secondary btn-${size}`}
              onClick={() => onQZPrint('A4')}
              disabled={printing}
              title="طباعة مباشرة (A4)"
            >
              {printing ? <span className="spinner" style={{ width: 14, height: 14 }} /> : <Printer size={15} />}
              طباعة (A4)
            </button>
          </>
        ) : (
          <button
            className={`btn btn-primary btn-${size}`}
            onClick={() => onQZPrint()}
            disabled={printing}
            title="طباعة مباشرة"
          >
            {printing ? <span className="spinner" style={{ width: 14, height: 14 }} /> : <Printer size={15} />}
            {printing ? 'جاري…' : label}
          </button>
        )}
        {onPickPrinter && (
          <button
            className="btn btn-ghost btn-icon"
            onClick={onPickPrinter}
            title="اختيار الطابعة"
          >
            <Settings size={15} />
          </button>
        )}
      </div>
    )
  }

  return multiSize ? (
    <div style={{ display: 'inline-flex', gap: '0.25rem', alignItems: 'center', ...style }}>
      <button
        className={`btn btn-primary btn-${size}`}
        onClick={() => onBrowserPrint('80mm')}
        title="طباعة عبر المتصفح (80mm)"
      >
        <Printer size={15} /> طباعة (80mm)
      </button>
      <button
        className={`btn btn-secondary btn-${size}`}
        onClick={() => onBrowserPrint('A4')}
        title="طباعة عبر المتصفح (A4)"
      >
        <Printer size={15} /> طباعة (A4)
      </button>
    </div>
  ) : (
    <button
      className={`btn btn-primary btn-${size}`}
      onClick={() => onBrowserPrint()}
      title="طباعة عبر المتصفح"
      style={style}
    >
      <Printer size={15} /> {label}
    </button>
  )
}
