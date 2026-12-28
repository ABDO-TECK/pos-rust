import { Settings } from 'lucide-react'

interface QZStatusBarProps {
  status: string
  printer: string
  onPickPrinter?: () => void
  remoteError?: { message: string; certUrl: string } | null
  onRetry?: () => void
}

export default function QZStatusBar({ status, printer, onPickPrinter }: QZStatusBarProps) {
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
        ? `الطابعة المباشرة جاهزة — ${printer.length > 30 ? `${printer.slice(0, 30)}…` : printer}`
        : 'الطباعة المباشرة جاهزة — اضغط لاختيار الطابعة',
    },
    error: {
      bg: 'rgba(239, 68, 68, 0.12)',
      border: 'rgba(239, 68, 68, 0.3)',
      text: '#ef4444',
      label: 'تعذر الوصول للطابعة — يمكنك استخدام طباعة المتصفح',
    },
    unavailable: {
      bg: 'rgba(148, 163, 184, 0.12)',
      border: 'rgba(148, 163, 184, 0.3)',
      text: 'var(--text-muted)',
      label: 'استخدام طباعة المتصفح القياسية',
    },
  }
  const { bg, border, text, label } = cfg[status] ?? cfg.idle

  return (
    <div
      onClick={status === 'ready' ? onPickPrinter : undefined}
      title={status === 'ready' ? 'انقر لاختيار أو تغيير الطابعة' : undefined}
      style={{
        marginTop: '0.6rem',
        padding: '0.45rem 0.75rem',
        background: bg,
        border: `1px solid ${border}`,
        color: text,
        borderRadius: 'var(--radius)',
        fontSize: '0.78rem',
        fontWeight: 600,
        cursor: status === 'ready' ? 'pointer' : 'default',
        display: 'flex',
        alignItems: 'center',
        gap: '0.4rem',
      }}
    >
      {status === 'ready' && <Settings size={13} />}
      <span>{label}</span>
    </div>
  )
}
