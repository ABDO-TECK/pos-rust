import { useState } from 'react'
import { Database, Download, Upload } from 'lucide-react'
import toast from 'react-hot-toast'
import { downloadBackup, restoreBackup } from '../../api/endpoints'
import useProductStore from '../../store/productStore'
import useSettingsStore from '../../store/settingsStore'
import useCartStore from '../../store/cartStore'
import { clearAllCache } from '../../utils/idb'
import { useConfirmStore } from '../../store/confirmStore'
import SectionTitle from '../../components/common/SectionTitle'
import { extractApiError } from '../../utils/apiError'

export default function BackupSection() {
  const { fetchSettings } = useSettingsStore()
  const { confirm } = useConfirmStore()

  const [backing, setBacking] = useState(false)
  const [restoring, setRestoring] = useState(false)

  const handleBackup = async () => {
    setBacking(true)
    try {
      const desktopSave = window.electronAPI?.backup?.save
      if (typeof desktopSave === 'function') {
        const result = await desktopSave()
        if (result.cancelled) return
        if (!result.saved) {
          throw new Error(result.error || 'فشل حفظ النسخة الاحتياطية')
        }
        toast.success(`تم حفظ النسخة الاحتياطية بنجاح: ${result.filename ?? ''}`)
        return
      }

      const res = await downloadBackup()
      const url = window.URL.createObjectURL(new Blob([res.data]))
      const link = document.createElement('a')
      link.href = url
      link.download = `pos_backup_${new Date().toISOString().slice(0, 10)}.sql`
      link.click()
      window.URL.revokeObjectURL(url)
      toast.success('تم تحميل النسخة الاحتياطية')
    } catch (err: unknown) {
      toast.error(extractApiError(err, 'فشل تحميل النسخة الاحتياطية'))
    } finally {
      setBacking(false)
    }
  }

  const handleRestorePick = async () => {
    const backupApi = window.electronAPI?.backup
    if (!backupApi) {
      toast.error('استعادة قاعدة البيانات متاحة فقط من تطبيق سطح المكتب.')
      return
    }

    if (typeof backupApi.pickFile === 'function' && typeof backupApi.restoreFromPath === 'function') {
      const picked = await backupApi.pickFile()
      if (picked.error) {
        toast.error(picked.error)
        return
      }
      if (picked.cancelled || !picked.path) return

      const displayName = picked.filename || picked.path
      const ok = await confirm(
        `سيتم استبدال قاعدة البيانات الحالية بمحتوى الملف «${displayName}».\n\nسيُحفظ أولاً نسخة أمان تلقائية للبيانات الحالية. هل تريد المتابعة؟`,
      )
      if (!ok) return

      setRestoring(true)
      try {
        const result = await backupApi.restoreFromPath(picked.path)
        if (!result.success) {
          throw new Error(result.error || 'فشل استعادة قاعدة البيانات')
        }
        toast.success('تمت استعادة قاعدة البيانات بنجاح')
        await clearAllCache().catch(() => undefined)
        useCartStore.getState().clearCart()
        useProductStore.getState().invalidateCache()
        await fetchSettings()
      } catch (err: unknown) {
        toast.error(extractApiError(err, 'فشل استعادة قاعدة البيانات'))
      } finally {
        setRestoring(false)
      }
      return
    }

    if (!(await confirm('سيتم استبدال قاعدة البيانات الحالية بمحتوى ملف النسخة الاحتياطية. هل تريد المتابعة؟'))) {
      return
    }
    setRestoring(true)
    try {
      const result = await restoreBackup()
      if (result.cancelled) return
      toast.success('تمت استعادة قاعدة البيانات بنجاح')
      await clearAllCache().catch(() => undefined)
      useCartStore.getState().clearCart()
      useProductStore.getState().invalidateCache()
      await fetchSettings()
    } catch (err: unknown) {
      toast.error(extractApiError(err, 'فشل استعادة قاعدة البيانات'))
    } finally {
      setRestoring(false)
    }
  }

  return (
    <section className="card" style={{ padding: '1.5rem', display: 'flex', flexDirection: 'column', gap: '1rem' }}>
      <SectionTitle icon={<Database size={16} />} label="النسخ الاحتياطي" />
      <p style={{ fontSize: '0.9rem', color: 'var(--text-muted)', margin: 0 }}>
        احفظ نسخة احتياطية كاملة من بيانات متجرك في المكان الذي تختاره، أو استعد نسخة سابقة من هذا النظام أو من الإصدارات القديمة.
      </p>
      <p style={{ fontSize: '0.82rem', color: 'var(--text-muted)', margin: 0 }}>
        تتم عملية الاستعادة محلياً عبر تطبيق سطح المكتب فقط بعد حفظ نسخة أمان تلقائية من البيانات الحالية.
      </p>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: '0.5rem' }}>
        <button
          type="button"
          onClick={() => void handleBackup()}
          disabled={backing || restoring}
          className="btn btn-secondary"
        >
          {backing ? <span className="spinner" /> : <Download size={16} />}
          {backing ? 'جاري الحفظ…' : 'تحميل نسخة احتياطية'}
        </button>
        <button
          type="button"
          onClick={() => void handleRestorePick()}
          disabled={backing || restoring}
          className="btn btn-danger"
        >
          {restoring ? <span className="spinner" /> : <Upload size={16} />}
          {restoring ? 'جاري الاستعادة…' : 'استعادة من ملف SQL'}
        </button>
      </div>
      <p style={{ fontSize: '0.78rem', color: 'var(--danger)', margin: 0 }}>
        تحذير: الاستعادة تمسح البيانات الحالية وتستبدلها بمحتوى الملف. استخدم نسخاً احتياطية موثوقة فقط.
      </p>
    </section>
  )
}
