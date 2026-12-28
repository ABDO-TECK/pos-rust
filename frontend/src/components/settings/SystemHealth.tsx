import { useState, useEffect } from 'react'
import { Activity, Database, Layers, ShieldCheck, Cpu, RefreshCw, CheckCircle2, AlertTriangle, XCircle } from 'lucide-react'
import { getHealthDiagnostics, type HealthDiagnostics } from '../../api/endpoints'
import styles from './SystemHealth.module.css'

type HealthData = HealthDiagnostics & { timestamp: string }

function statusLabel(status?: string): string {
  if (status === 'ok' || status === 'connected') return 'سليم'
  if (status === 'warning') return 'تنبيه'
  return 'يحتاج مراجعة'
}

function StatusIcon({ status }: { status: string }) {
  if (status === 'ok' || status === 'connected') return <CheckCircle2 size={16} style={{ color: 'var(--primary)' }} />
  if (status === 'warning') return <AlertTriangle size={16} style={{ color: '#f59e0b' }} />
  return <XCircle size={16} style={{ color: 'var(--danger)' }} />
}

export default function SystemHealth() {
  const [data, setData] = useState<HealthData | null>(null)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')

  const fetchHealth = async () => {
    setLoading(true)
    setError('')
    try {
      const res = await getHealthDiagnostics()
      setData({
        ...res.data,
        timestamp: new Date().toISOString(),
      })
    } catch {
      setError('فشل الاتصال بالخادم')
    } finally {
      setLoading(false)
    }
  }

  useEffect(() => {
    void fetchHealth()
  }, [])

  const missingTables = data?.checks?.core_tables?.missing_tables ?? []
  const missingTriggers = data?.checks?.schema_integrity?.missing_triggers ?? []

  return (
    <div className={styles.container}>
      <div className={styles.header}>
        <h3 className={styles.title}>
          <Activity size={18} /> حالة النظام
        </h3>
        <button className="btn btn-ghost btn-sm" onClick={() => void fetchHealth()} disabled={loading}>
          <RefreshCw size={14} className={loading ? 'spinning' : ''} /> تحديث
        </button>
      </div>

      {error && <div style={{ color: 'var(--danger)', fontSize: '0.85rem' }}>{error}</div>}

      {data && (
        <div className={styles.grid}>
          {/* Database */}
          <div className={styles.card}>
            <div className={styles.cardTitle}>
              <Database size={16} /> قاعدة البيانات <StatusIcon status={data.checks?.database?.status ?? 'unknown'} />
            </div>
            <div className={styles.row}><span>النوع</span><span>محلي مدمج</span></div>
            <div className={styles.row}><span>الحالة</span><span>{statusLabel(data.checks?.database?.status)}</span></div>
            {data.checks?.database?.latency_ms != null && (
              <div className={styles.row}><span>زمن الاستجابة</span><span>{data.checks.database.latency_ms} مللي ثانية</span></div>
            )}
          </div>

          {/* Core Tables */}
          <div className={styles.card}>
            <div className={styles.cardTitle}>
              <Layers size={16} /> سجلات النظام <StatusIcon status={data.checks?.core_tables?.status ?? 'unknown'} />
            </div>
            <div className={styles.row}><span>الحالة</span><span>{statusLabel(data.checks?.core_tables?.status)}</span></div>
            <div className={styles.row}>
              <span>الجداول المفقودة</span>
              <span style={{ color: missingTables.length === 0 ? 'var(--primary)' : 'var(--danger)' }}>
                {missingTables.length}
              </span>
            </div>
          </div>

          {/* Schema Integrity */}
          <div className={styles.card}>
            <div className={styles.cardTitle}>
              <ShieldCheck size={16} /> سلامة البيانات والصلاحيات <StatusIcon status={data.checks?.schema_integrity?.status ?? 'unknown'} />
            </div>
            <div className={styles.row}><span>صلاحيات المستخدمين</span><span>{data.checks?.schema_integrity?.permissions_count ?? 0}</span></div>
            <div className={styles.row}>
              <span>عناصر الحماية المفقودة</span>
              <span style={{ color: missingTriggers.length === 0 ? 'var(--primary)' : 'var(--danger)' }}>
                {missingTriggers.length}
              </span>
            </div>
          </div>

          {/* Runtime Engine */}
          <div className={styles.card}>
            <div className={styles.cardTitle}>
              <Cpu size={16} /> بيئة التشغيل <StatusIcon status={data.checks?.runtime?.status ?? 'unknown'} />
            </div>
            <div className={styles.row}><span>النوع</span><span>تطبيق سطح المكتب</span></div>
            <div className={styles.row}><span>الإصدار</span><span dir="ltr">{data.version}</span></div>
          </div>
        </div>
      )}

      {data && (
        <div className={styles.footer}>
          آخر فحص: {data.timestamp ? new Date(data.timestamp).toLocaleString('ar-EG') : 'غير معروف'}
          {' — '}
          الحالة العامة:{' '}
          <strong style={{ color: data.status === 'ok' ? 'var(--primary)' : 'var(--danger)' }}>
            {data.status === 'ok' ? '✓ سليم' : '⚠ يحتاج انتباه'}
          </strong>
        </div>
      )}
    </div>
  )
}
