import { useCallback, useEffect, useState } from 'react'
import { CheckCircle2, FolderOpen, Printer, RefreshCw, Scissors, TestTube2 } from 'lucide-react'
import toast from 'react-hot-toast'
import SectionTitle from '../../components/common/SectionTitle'
import {
  getPrinterConfig,
  listSystemPrinters,
  openCashDrawer,
  printTestPage,
  savePrinterConfig,
  type NativePrinterConfig,
} from '../../utils/qzPrint'

export default function PrinterSettingsSection() {
  const [printers, setPrinters] = useState<SystemPrinterInfo[]>([])
  const [config, setConfig] = useState<NativePrinterConfig>(() => getPrinterConfig())
  const [loading, setLoading] = useState(true)
  const [testing, setTesting] = useState(false)
  const [openingDrawer, setOpeningDrawer] = useState(false)

  const refreshPrinters = useCallback(async () => {
    setLoading(true)
    try {
      const list = await listSystemPrinters()
      setPrinters(list)
      setConfig((prev) => {
        if (prev.printerName && list.some((p) => p.name === prev.printerName)) {
          return prev
        }
        const preferred = list.find((p) => p.is_default)?.name ?? list[0]?.name ?? null
        if (preferred) {
          return savePrinterConfig({ printerName: preferred })
        }
        return prev
      })
    } catch {
      toast.error('تعذر قراءة قائمة الطابعات المتاحة')
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void refreshPrinters()
  }, [refreshPrinters])

  const updateConfig = (partial: Partial<NativePrinterConfig>) => {
    const next = savePrinterConfig(partial)
    setConfig(next)
  }

  const handleTestPrint = async () => {
    if (!config.printerName) {
      toast.error('يرجى اختيار طابعة أولاً')
      return
    }
    setTesting(true)
    try {
      const res = await printTestPage(config.printerName, config.mode)
      toast.success(res.message || 'تم إرسال صفحة الاختبار إلى الطابعة')
    } catch (err) {
      toast.error(err instanceof Error ? err.message : 'فشلت طباعة صفحة الاختبار')
    } finally {
      setTesting(false)
    }
  }

  const handleOpenDrawer = async () => {
    if (!config.printerName) {
      toast.error('يرجى اختيار طابعة متصلة بالدرج أولاً')
      return
    }
    setOpeningDrawer(true)
    try {
      const res = await openCashDrawer(config.printerName)
      toast.success(res.message || 'تم إرسال أمر فتح درج النقدية')
    } catch (err) {
      toast.error(err instanceof Error ? err.message : 'تعذر فتح درج النقدية')
    } finally {
      setOpeningDrawer(false)
    }
  }

  return (
    <section className="card" style={{ padding: '1.5rem', display: 'flex', flexDirection: 'column', gap: '1.25rem' }}>
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: '0.75rem' }}>
        <div>
          <SectionTitle icon={<Printer size={18} />} label="الطابعات والطباعة المباشرة" />
          <p style={{ margin: '0.25rem 0 0 0', fontSize: '0.85rem', color: 'var(--text-muted)' }}>
            محرك طباعة مدمج بالكامل يعمل مباشرة مع طابعات الفواتير الحرارية والباركود والطابعات المكتبية دون الحاجة لأي برامج خارجية.
          </p>
        </div>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void refreshPrinters()} disabled={loading}>
          <RefreshCw size={14} className={loading ? 'spin' : ''} /> تحديث الطابعات
        </button>
      </div>

      {/* Installed printers list */}
      <div style={{ display: 'flex', flexDirection: 'column', gap: '0.5rem' }}>
        <label style={{ fontWeight: 600, fontSize: '0.88rem' }}>الطابعة الافتراضية للفواتير</label>
        {loading ? (
          <div style={{ padding: '1rem', color: 'var(--text-muted)', fontSize: '0.85rem' }}>
            <span className="spinner" /> جاري البحث عن الطابعات المثبتة…
          </div>
        ) : printers.length === 0 ? (
          <div style={{
            padding: '1rem',
            borderRadius: 'var(--radius)',
            background: 'rgba(245, 158, 11, 0.1)',
            border: '1px solid rgba(245, 158, 11, 0.3)',
            color: '#f59e0b',
            fontSize: '0.85rem',
          }}>
            لم يتم العثور على طابعات مثبتة على هذا الجهاز. قم بتثبيت تعريف الطابعة ثم اضغط «تحديث الطابعات».
          </div>
        ) : (
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(240px, 1fr))', gap: '0.6rem' }}>
            {printers.map((p) => {
              const selected = config.printerName === p.name
              return (
                <button
                  key={p.name}
                  type="button"
                  onClick={() => {
                    updateConfig({ printerName: p.name })
                    toast.success(`تم اعتماد الطابعة: ${p.name}`)
                  }}
                  style={{
                    textAlign: 'right',
                    padding: '0.85rem 1rem',
                    borderRadius: '10px',
                    border: selected ? '1.5px solid var(--primary)' : '1px solid var(--border)',
                    background: selected ? 'rgba(34, 197, 94, 0.1)' : 'var(--bg)',
                    color: 'var(--text)',
                    cursor: 'pointer',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: '0.25rem',
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', gap: '0.45rem', fontWeight: 700, fontSize: '0.9rem' }}>
                    {selected ? <CheckCircle2 size={16} style={{ color: 'var(--primary)' }} /> : <Printer size={16} style={{ color: 'var(--text-muted)' }} />}
                    <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{p.name}</span>
                  </div>
                  <div style={{ fontSize: '0.75rem', color: 'var(--text-muted)', display: 'flex', gap: '0.5rem', flexWrap: 'wrap' }}>
                    {p.is_default && <span style={{ color: 'var(--primary)', fontWeight: 600 }}>الافتراضية بالنظام</span>}
                    <span>الحالة: {p.status === 'ready' ? 'جاهزة' : p.status === 'offline' ? 'غير متصلة' : p.status === 'paper_out' ? 'نفد الورق' : p.status}</span>
                  </div>
                </button>
              )
            })}
          </div>
        )}
      </div>

      {/* Print options */}
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))', gap: '1rem' }}>
        <div>
          <label style={{ fontSize: '0.85rem', fontWeight: 600, display: 'block', marginBottom: '0.4rem' }}>
            مقاس الورق الافتراضي
          </label>
          <select
            className="input"
            value={config.paperSize}
            onChange={(e) => updateConfig({ paperSize: e.target.value as NativePrinterConfig['paperSize'] })}
          >
            <option value="80mm">حراري 80 مم (قياسي)</option>
            <option value="58mm">حراري 58 مم (صغير)</option>
            <option value="A4">ورق مكتبي A4</option>
          </select>
        </div>

        <div>
          <label style={{ fontSize: '0.85rem', fontWeight: 600, display: 'block', marginBottom: '0.4rem' }}>
            طريقة الإرسال للطابعة
          </label>
          <select
            className="input"
            value={config.mode}
            onChange={(e) => updateConfig({ mode: e.target.value as NativePrinterConfig['mode'] })}
          >
            <option value="auto">تلقائي — متوافق مع جميع الطابعات (موصى به)</option>
            <option value="gdi">تعريف النظام (A4 / حراري / PDF)</option>
            <option value="escpos">طباعة حرارية مباشرة (ESC/POS)</option>
          </select>
        </div>
      </div>

      <div style={{ display: 'flex', flexWrap: 'wrap', gap: '1.25rem' }}>
        <label style={{ display: 'flex', alignItems: 'center', gap: '0.5rem', cursor: 'pointer', fontSize: '0.88rem', fontWeight: 600 }}>
          <input
            type="checkbox"
            checked={config.cutPaper}
            onChange={(e) => updateConfig({ cutPaper: e.target.checked })}
          />
          <Scissors size={15} /> قص الورق تلقائياً بعد الفاتورة
        </label>

        <label style={{ display: 'flex', alignItems: 'center', gap: '0.5rem', cursor: 'pointer', fontSize: '0.88rem', fontWeight: 600 }}>
          <input
            type="checkbox"
            checked={config.openDrawerOnCash}
            onChange={(e) => updateConfig({ openDrawerOnCash: e.target.checked })}
          />
          <FolderOpen size={15} /> فتح درج النقدية تلقائياً عند الدفع النقدي
        </label>
      </div>

      {/* Actions */}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: '0.6rem', paddingTop: '0.5rem', borderTop: '1px solid var(--border)' }}>
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => void handleTestPrint()}
          disabled={testing || !config.printerName}
        >
          {testing ? <span className="spinner" /> : <TestTube2 size={16} />}
          طباعة صفحة اختبار
        </button>

        <button
          type="button"
          className="btn btn-secondary"
          onClick={() => void handleOpenDrawer()}
          disabled={openingDrawer || !config.printerName}
        >
          {openingDrawer ? <span className="spinner" /> : <FolderOpen size={16} />}
          اختبار فتح درج النقدية
        </button>
      </div>
    </section>
  )
}
