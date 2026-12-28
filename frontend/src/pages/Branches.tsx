import { useCallback, useEffect, useRef, useState } from 'react'
import {
  Building2,
  CheckCircle2,
  MapPin,
  Package,
  Pencil,
  Phone,
  Plus,
  Power,
  Search,
  Users,
  X,
  XCircle,
} from 'lucide-react'
import toast from 'react-hot-toast'
import {
  createBranch,
  getBranches,
  updateBranch,
  type BranchRecord,
  type BranchSummary,
} from '../api/endpoints'
import IconBadge from '../components/common/IconBadge'
import Pagination from '../components/Pagination'
import { extractApiError } from '../utils/apiError'
import { formatDate, formatNumber } from '../utils/formatters'
import styles from './Branches.module.css'

type StatusFilter = 'all' | 'active' | 'inactive'

interface BranchFormState {
  id: number | null
  name: string
  address: string
  phone: string
  is_active: boolean
}

const EMPTY_FORM: BranchFormState = {
  id: null,
  name: '',
  address: '',
  phone: '',
  is_active: true,
}

const PAGE_SIZE = 15

export default function Branches() {
  const [branches, setBranches] = useState<BranchRecord[]>([])
  const [summary, setSummary] = useState<BranchSummary>({ total: 0, active: 0, inactive: 0 })
  const [loading, setLoading] = useState(true)
  const [search, setSearch] = useState('')
  const [serverSearch, setServerSearch] = useState('')
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all')
  const [page, setPage] = useState(1)
  const [totalPages, setTotalPages] = useState(1)

  const [modal, setModal] = useState<'create' | 'edit' | null>(null)
  const [form, setForm] = useState<BranchFormState>(EMPTY_FORM)
  const [saving, setSaving] = useState(false)
  const [togglingId, setTogglingId] = useState<number | null>(null)
  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null)

  const loadBranches = useCallback(async (targetPage: number, query: string, status: StatusFilter) => {
    setLoading(true)
    try {
      const res = await getBranches({
        page: targetPage,
        limit: PAGE_SIZE,
        search: query || undefined,
        status: status === 'all' ? undefined : status,
      })
      const rows = Array.isArray(res.data.data) ? res.data.data : []
      setBranches(rows)
      if (res.data.summary) {
        setSummary(res.data.summary)
      } else {
        setSummary({
          total: rows.length,
          active: rows.filter((b) => b.is_active).length,
          inactive: rows.filter((b) => !b.is_active).length,
        })
      }
      const pag = res.data.pagination
      setPage(pag?.page ?? targetPage)
      setTotalPages(Math.max(1, pag?.pages ?? pag?.last_page ?? 1))
    } catch (err) {
      toast.error(extractApiError(err, 'فشل تحميل الفروع'))
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void loadBranches(page, serverSearch, statusFilter)
  }, [loadBranches, page, serverSearch, statusFilter])

  useEffect(() => () => {
    if (searchTimer.current) clearTimeout(searchTimer.current)
  }, [])

  useEffect(() => {
    if (!modal) return
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setModal(null)
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [modal])

  const handleSearchChange = (value: string) => {
    setSearch(value)
    if (searchTimer.current) clearTimeout(searchTimer.current)
    searchTimer.current = setTimeout(() => {
      setPage(1)
      setServerSearch(value.trim())
    }, 300)
  }

  const openCreate = () => {
    setForm(EMPTY_FORM)
    setModal('create')
  }

  const openEdit = (branch: BranchRecord) => {
    setForm({
      id: branch.id,
      name: branch.name,
      address: branch.address ?? '',
      phone: branch.phone ?? '',
      is_active: branch.is_active,
    })
    setModal('edit')
  }

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault()
    const trimmedName = form.name.trim()
    if (!trimmedName) {
      toast.error('اسم الفرع مطلوب')
      return
    }
    setSaving(true)
    try {
      const payload = {
        name: trimmedName,
        address: form.address.trim() || undefined,
        phone: form.phone.trim() || undefined,
        is_active: form.id === 1 ? true : form.is_active,
      }
      if (modal === 'create') {
        await createBranch(payload)
        toast.success('تم إنشاء الفرع بنجاح')
      } else if (form.id !== null) {
        await updateBranch(form.id, payload)
        toast.success('تم تحديث بيانات الفرع بنجاح')
      }
      setModal(null)
      void loadBranches(page, serverSearch, statusFilter)
    } catch (err) {
      toast.error(extractApiError(err, 'فشل حفظ بيانات الفرع'))
    } finally {
      setSaving(false)
    }
  }

  const handleToggleActive = async (branch: BranchRecord) => {
    if (branch.id === 1 && branch.is_active) {
      toast.error('لا يمكن إيقاف الفرع الرئيسي')
      return
    }
    setTogglingId(branch.id)
    try {
      await updateBranch(branch.id, {
        name: branch.name,
        address: branch.address ?? undefined,
        phone: branch.phone ?? undefined,
        is_active: !branch.is_active,
      })
      toast.success(branch.is_active ? 'تم إيقاف الفرع' : 'تم تفعيل الفرع')
      void loadBranches(page, serverSearch, statusFilter)
    } catch (err) {
      toast.error(extractApiError(err, 'فشل تحديث حالة الفرع'))
    } finally {
      setTogglingId(null)
    }
  }

  return (
    <div className={styles.container}>
      <div className="page-header" style={{ flexWrap: 'wrap', gap: '0.75rem' }}>
        <div>
          <h2 style={{ margin: 0, display: 'flex', alignItems: 'center', gap: '0.5rem' }}>
            <IconBadge icon={Building2} color="primary" shape="rounded" size={18} badgeSize={34} />
            إدارة الفروع
          </h2>
          <p style={{ margin: '0.2rem 0 0', fontSize: '0.82rem', color: 'var(--text-muted)' }}>
            إضافة وتعديل الفروع ومتابعة المستخدمين والأصناف المرتبطة بكل فرع.
          </p>
        </div>
        <button type="button" className="btn btn-primary" onClick={openCreate}>
          <Plus size={16} /> إضافة فرع جديد
        </button>
      </div>

      {/* Summary Stats */}
      <div className={styles.statsGrid}>
        <div className="stat-card">
          <div style={{ display: 'flex', alignItems: 'center', gap: '0.5rem' }}>
            <IconBadge icon={Building2} color="secondary" shape="circle" size={16} badgeSize={32} />
            <span className="stat-label">إجمالي الفروع</span>
          </div>
          <div className="stat-value">{formatNumber(summary.total)}</div>
        </div>
        <div className="stat-card">
          <div style={{ display: 'flex', alignItems: 'center', gap: '0.5rem' }}>
            <IconBadge icon={CheckCircle2} color="primary" shape="circle" size={16} badgeSize={32} />
            <span className="stat-label">الفروع النشطة</span>
          </div>
          <div className="stat-value" style={{ color: 'var(--primary)' }}>{formatNumber(summary.active)}</div>
        </div>
        <div className="stat-card">
          <div style={{ display: 'flex', alignItems: 'center', gap: '0.5rem' }}>
            <IconBadge icon={XCircle} color={summary.inactive > 0 ? 'danger' : 'muted'} shape="circle" size={16} badgeSize={32} />
            <span className="stat-label">الفروع الموقوفة</span>
          </div>
          <div className="stat-value" style={{ color: summary.inactive > 0 ? 'var(--danger)' : undefined }}>
            {formatNumber(summary.inactive)}
          </div>
        </div>
      </div>

      {/* Search & Filter Toolbar */}
      <div className="card" style={{ padding: '0.75rem' }}>
        <div className={styles.toolbar}>
          <div className={styles.searchWrap}>
            <Search size={17} className={styles.searchIcon} />
            <input
              type="text"
              className={`input ${styles.searchInput}`}
              placeholder="بحث باسم الفرع، العنوان، أو رقم الهاتف..."
              value={search}
              onChange={(e) => handleSearchChange(e.target.value)}
            />
          </div>
          <div className={styles.filterGroup}>
            {([
              { id: 'all', label: 'الكل' },
              { id: 'active', label: 'نشط' },
              { id: 'inactive', label: 'موقوف' },
            ] as const).map((item) => (
              <button
                key={item.id}
                type="button"
                className={`btn btn-sm ${statusFilter === item.id ? 'btn-primary' : 'btn-ghost'}`}
                onClick={() => {
                  setStatusFilter(item.id)
                  setPage(1)
                }}
              >
                {item.label}
              </button>
            ))}
          </div>
        </div>
      </div>

      {/* Branches Table */}
      <div className="card">
        <div className="table-wrapper">
          <table>
            <thead>
              <tr>
                <th style={{ width: '56px' }}>#</th>
                <th>الفرع</th>
                <th className="hide-mobile">العنوان</th>
                <th className="hide-mobile">الهاتف</th>
                <th>المرتبطات</th>
                <th>الحالة</th>
                <th className="hide-mobile">تاريخ الإنشاء</th>
                <th>الإجراءات</th>
              </tr>
            </thead>
            <tbody>
              {loading ? (
                <tr>
                  <td colSpan={8} style={{ textAlign: 'center', padding: '2.5rem' }}>
                    <span className="spinner" />
                  </td>
                </tr>
              ) : branches.length === 0 ? (
                <tr>
                  <td colSpan={8} style={{ textAlign: 'center', padding: '2.5rem', color: 'var(--text-muted)' }}>
                    لا توجد فروع مطابقة للبحث
                  </td>
                </tr>
              ) : branches.map((b) => (
                <tr key={b.id} style={{ opacity: b.is_active ? 1 : 0.72 }}>
                  <td style={{ color: 'var(--text-muted)', fontVariantNumeric: 'tabular-nums' }}>
                    {formatNumber(b.id)}
                  </td>
                  <td>
                    <div className={styles.branchName}>
                      <IconBadge
                        icon={Building2}
                        color={b.is_active ? 'primary' : 'muted'}
                        shape="rounded"
                        size={14}
                        badgeSize={28}
                      />
                      <div>
                        <div style={{ display: 'flex', alignItems: 'center', gap: '0.35rem', flexWrap: 'wrap' }}>
                          <span>{b.name}</span>
                          {b.id === 1 && <span className="badge badge-blue" style={{ fontSize: '0.68rem' }}>رئيسي</span>}
                        </div>
                        <div className={`show-mobile ${styles.branchMeta}`}>
                          {b.address || 'بدون عنوان'} {b.phone ? `· ${b.phone}` : ''}
                        </div>
                      </div>
                    </div>
                  </td>
                  <td className="hide-mobile" style={{ color: b.address ? 'var(--text)' : 'var(--text-muted)' }}>
                    {b.address ? (
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: '0.3rem' }}>
                        <MapPin size={13} color="var(--text-muted)" />
                        {b.address}
                      </span>
                    ) : '—'}
                  </td>
                  <td className="hide-mobile" dir="ltr" style={{ textAlign: 'right', color: b.phone ? 'var(--text)' : 'var(--text-muted)' }}>
                    {b.phone ? (
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: '0.3rem' }}>
                        <Phone size={13} color="var(--text-muted)" />
                        {b.phone}
                      </span>
                    ) : '—'}
                  </td>
                  <td>
                    <div style={{ display: 'flex', gap: '0.35rem', flexWrap: 'wrap' }}>
                      <span className="badge badge-gray" style={{ display: 'inline-flex', alignItems: 'center', gap: '0.25rem', fontSize: '0.72rem' }} title="عدد المستخدمين">
                        <Users size={12} /> {formatNumber(b.users_count)}
                      </span>
                      <span className="badge badge-blue" style={{ display: 'inline-flex', alignItems: 'center', gap: '0.25rem', fontSize: '0.72rem' }} title="عدد المنتجات">
                        <Package size={12} /> {formatNumber(b.products_count)}
                      </span>
                    </div>
                  </td>
                  <td>
                    <span className={`badge ${b.is_active ? 'badge-green' : 'badge-red'}`}>
                      {b.is_active ? 'نشط' : 'موقوف'}
                    </span>
                  </td>
                  <td className="hide-mobile" style={{ fontSize: '0.82rem', color: 'var(--text-muted)' }}>
                    {formatDate(b.created_at)}
                  </td>
                  <td>
                    <div className={styles.actions}>
                      <button
                        type="button"
                        className="btn btn-ghost btn-sm"
                        onClick={() => openEdit(b)}
                        title="تعديل بيانات الفرع"
                      >
                        <Pencil size={13} /> تعديل
                      </button>
                      {b.id !== 1 && (
                        <button
                          type="button"
                          className={`btn btn-sm ${b.is_active ? 'btn-danger' : 'btn-secondary'}`}
                          disabled={togglingId === b.id}
                          onClick={() => void handleToggleActive(b)}
                          title={b.is_active ? 'إيقاف الفرع' : 'تفعيل الفرع'}
                        >
                          <Power size={13} /> {b.is_active ? 'إيقاف' : 'تفعيل'}
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>

      <Pagination current={page} total={totalPages} onPage={setPage} />

      {/* Create / Edit Modal */}
      {modal && (
        <div
          className="modal-overlay"
          role="dialog"
          aria-modal="true"
          onClick={(e) => e.target === e.currentTarget && setModal(null)}
        >
          <div className="modal" style={{ maxWidth: '460px', width: '92%' }}>
            <div className={styles.modalHeader}>
              <h2 style={{ margin: 0, fontSize: '1.15rem', fontWeight: 700 }}>
                {modal === 'create' ? 'إضافة فرع جديد' : 'تعديل بيانات الفرع'}
              </h2>
              <button type="button" className="btn btn-ghost btn-icon" onClick={() => setModal(null)} aria-label="إغلاق">
                <X size={18} />
              </button>
            </div>

            <form onSubmit={handleSave} className={styles.modalForm}>
              <div>
                <label className={styles.fieldLabel}>اسم الفرع *</label>
                <input
                  className="input"
                  placeholder="مثال: فرع وسط المدينة"
                  maxLength={100}
                  value={form.name}
                  onChange={(e) => setForm((prev) => ({ ...prev, name: e.target.value }))}
                  autoFocus
                  required
                />
              </div>

              <div>
                <label className={styles.fieldLabel}>العنوان</label>
                <input
                  className="input"
                  placeholder="العنوان التفصيلي للفرع"
                  maxLength={255}
                  value={form.address}
                  onChange={(e) => setForm((prev) => ({ ...prev, address: e.target.value }))}
                />
              </div>

              <div>
                <label className={styles.fieldLabel}>رقم الهاتف</label>
                <input
                  className="input"
                  dir="ltr"
                  style={{ textAlign: 'right' }}
                  placeholder="01XXXXXXXXX"
                  maxLength={20}
                  value={form.phone}
                  onChange={(e) => setForm((prev) => ({ ...prev, phone: e.target.value }))}
                />
              </div>

              {form.id !== 1 && (
                <label className={styles.checkboxRow}>
                  <input
                    type="checkbox"
                    checked={form.is_active}
                    onChange={(e) => setForm((prev) => ({ ...prev, is_active: e.target.checked }))}
                  />
                  <span>الفرع نشط ومتاح للعمل</span>
                </label>
              )}

              <div className={styles.modalActions}>
                <button type="submit" className="btn btn-primary" style={{ flex: 1, justifyContent: 'center' }} disabled={saving}>
                  {saving ? <span className="spinner" /> : null}
                  {saving ? 'جاري الحفظ…' : 'حفظ'}
                </button>
                <button type="button" className="btn btn-ghost" style={{ flex: 1, justifyContent: 'center' }} onClick={() => setModal(null)}>
                  إلغاء
                </button>
              </div>
            </form>
          </div>
        </div>
      )}
    </div>
  )
}
