import { useState, useEffect, useRef, useCallback } from 'react'
import { AlertTriangle, Warehouse, Search, Pencil, X, Coins, Box, ChevronDown, ChevronUp, PackageX, RefreshCw } from 'lucide-react'
import toast from 'react-hot-toast'
import { getInventory, getLowStock, adjustInventory, type InventorySummary } from '../api/endpoints'
import { formatCurrency, formatNumber } from '../utils/formatters'
import { extractApiError } from '../utils/apiError'
import IconBadge from '../components/common/IconBadge'
import NumericInput from '../components/forms/NumericInput'
import Pagination from '../components/Pagination'
import styles from './Inventory.module.css'

type StockFilter = 'all' | 'low' | 'out' | 'healthy'
type SortOption = 'id_desc' | 'qty_asc' | 'qty_desc' | 'name_asc'
type AdjustType = 'set' | 'add' | 'subtract'

function formatQty(qty: number, unitType?: string): string {
  if (unitType === 'weight') return `${qty.toFixed(3)} كجم`
  if (unitType === 'liter') return `${qty.toFixed(2)} لتر`
  return `${formatNumber(qty)} قطعة`
}

export default function Inventory() {
  const [products, setProducts] = useState<any[]>([])
  const [urgentPreview, setUrgentPreview] = useState<any[]>([])
  const [showPreview, setShowPreview] = useState(false)
  const [summary, setSummary] = useState<InventorySummary>({
    total_products: 0,
    low_stock_count: 0,
    out_of_stock_count: 0,
    negative_stock_count: 0,
    total_units: 0,
    inventory_value: 0,
  })
  const [search, setSearch] = useState('')
  const [stockStatus, setStockStatus] = useState<StockFilter>('all')
  const [sort, setSort] = useState<SortOption>('id_desc')
  const [page, setPage] = useState(1)
  const [perPage, setPerPage] = useState(20)
  const [totalItems, setTotalItems] = useState(0)
  const [lastPage, setLastPage] = useState(1)
  const [loading, setLoading] = useState(false)

  const [editModal, setEditModal] = useState<any>(null)
  const [adjustType, setAdjustType] = useState<AdjustType>('set')
  const [adjustValue, setAdjustValue] = useState(0)
  const [savingAdjust, setSavingAdjust] = useState(false)

  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const queryRef = useRef({ search: '', stockStatus: 'all' as StockFilter, sort: 'id_desc' as SortOption, page: 1, perPage: 20 })

  const load = useCallback(async (showLoader = true, override?: Partial<typeof queryRef.current>) => {
    const q = { ...queryRef.current, ...override }
    queryRef.current = q
    if (showLoader) setLoading(true)
    try {
      const [invRes, lowRes] = await Promise.all([
        getInventory({
          search: q.search || undefined,
          page: q.page,
          limit: q.perPage,
          stock_status: q.stockStatus === 'all' ? undefined : q.stockStatus,
          sort: q.sort,
        }),
        getLowStock({ page: 1, limit: 5 }),
      ])

      const payload = invRes.data
      const rows = Array.isArray(payload.data) ? payload.data : []
      setProducts(rows)
      if (payload.summary) {
        setSummary(payload.summary)
      }
      const pag = payload.pagination
      setTotalItems(pag?.total ?? rows.length)
      setLastPage(Math.max(1, pag?.last_page ?? pag?.pages ?? 1))

      const lowRows = Array.isArray(lowRes.data?.data) ? lowRes.data.data : []
      setUrgentPreview(lowRows.slice(0, 5))
    } catch {
      if (showLoader) toast.error('فشل تحميل المخزون')
    } finally {
      if (showLoader) setLoading(false)
    }
  }, [])

  useEffect(() => {
    void load(true)
    const intervalId = setInterval(() => {
      void load(false)
    }, 15000)
    return () => {
      clearInterval(intervalId)
      if (searchTimer.current) clearTimeout(searchTimer.current)
    }
  }, [load])

  const handleSearch = (val: string) => {
    setSearch(val)
    setPage(1)
    if (searchTimer.current) clearTimeout(searchTimer.current)
    searchTimer.current = setTimeout(() => {
      void load(true, { search: val, page: 1 })
    }, 350)
  }

  const handleStatusChange = (next: StockFilter) => {
    setStockStatus(next)
    setPage(1)
    const nextSort: SortOption = next === 'low' || next === 'out' ? 'qty_asc' : sort
    if (nextSort !== sort) setSort(nextSort)
    void load(true, { stockStatus: next, page: 1, sort: nextSort })
  }

  const handleSortChange = (next: SortOption) => {
    setSort(next)
    setPage(1)
    void load(true, { sort: next, page: 1 })
  }

  const handlePerPageChange = (next: number) => {
    setPerPage(next)
    setPage(1)
    void load(true, { perPage: next, page: 1 })
  }

  const handlePageChange = (nextPage: number) => {
    const safe = Math.max(1, Math.min(lastPage, nextPage))
    setPage(safe)
    void load(true, { page: safe })
  }

  const openAdjustModal = (product: any) => {
    setEditModal(product)
    setAdjustType('set')
    setAdjustValue(Math.max(0, Number(product.quantity) || 0))
  }

  const computedPreviewQty = editModal
    ? (() => {
        const cur = Number(editModal.quantity) || 0
        if (adjustType === 'add') return cur + adjustValue
        if (adjustType === 'subtract') return cur - adjustValue
        return adjustValue
      })()
    : 0

  const handleAdjust = async () => {
    if (!editModal) return
    if (computedPreviewQty < 0) {
      toast.error('الكمية الناتجة لا يمكن أن تكون سالبة')
      return
    }
    setSavingAdjust(true)
    try {
      await adjustInventory(editModal.id, { type: adjustType, quantity: adjustValue })
      toast.success('تم تحديث الكمية بنجاح')
      setEditModal(null)
      void load(true)
    } catch (err) {
      toast.error(extractApiError(err, 'حدث خطأ أثناء تحديث الكمية'))
    } finally {
      setSavingAdjust(false)
    }
  }

  const startIndex = totalItems === 0 ? 0 : (page - 1) * perPage + 1
  const endIndex = Math.min(totalItems, page * perPage)
  const healthyCount = Math.max(0, summary.total_products - summary.low_stock_count)

  return (
    <div className={styles.page}>
      <div className={styles.header}>
        <div>
          <h2 className={styles.title}>إدارة المخزون</h2>
          <p className={styles.subtitle}>متابعة الكميات وتنبيهات النفاد وتعديل الأرصدة بسرعة</p>
        </div>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load(true)} disabled={loading}>
          <RefreshCw size={14} className={loading ? 'spin' : ''} /> تحديث
        </button>
      </div>

      {/* Compact theme-aware low-stock banner (never dumps 50+ chips inline) */}
      {summary.low_stock_count > 0 && (
        <div className={styles.alertBanner}>
          <div className={styles.alertTop}>
            <div className={styles.alertInfo}>
              <span className={styles.alertIcon}>
                <AlertTriangle size={18} />
              </span>
              <div>
                <div className={styles.alertTitle}>
                  يوجد {formatNumber(summary.low_stock_count)} منتج يحتاج إعادة تزويد
                </div>
                <div className={styles.alertMeta}>
                  منها {formatNumber(summary.out_of_stock_count)} منتج نفد أو برصيد سالب
                  {summary.negative_stock_count > 0 ? ` (${formatNumber(summary.negative_stock_count)} برصيد سالب)` : ''}
                </div>
              </div>
            </div>
            <div className={styles.alertActions}>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => handleStatusChange(stockStatus === 'low' ? 'all' : 'low')}
              >
                {stockStatus === 'low' ? 'عرض جميع المنتجات' : 'تصفية المنخفضة'}
              </button>
              {urgentPreview.length > 0 && (
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  onClick={() => setShowPreview((prev) => !prev)}
                >
                  {showPreview ? <ChevronUp size={15} /> : <ChevronDown size={15} />}
                  {showPreview ? 'إخفاء المعاينة' : 'أكثر المنتجات احتياجاً'}
                </button>
              )}
            </div>
          </div>

          {showPreview && urgentPreview.length > 0 && (
            <div className={styles.previewChips}>
              {urgentPreview.map((p) => {
                const qty = Number(p.quantity) || 0
                return (
                  <span
                    key={p.id}
                    className={`${styles.previewChip} ${qty <= 0 ? styles.previewChipDanger : ''}`}
                  >
                    <span>{p.name}</span>
                    <span dir="ltr">({formatNumber(qty)})</span>
                  </span>
                )
              })}
            </div>
          )}
        </div>
      )}

      {/* Branch-wide summary stats */}
      <div className={styles.statsGrid}>
        <StatCard
          icon={<IconBadge icon={Warehouse} color="secondary" shape="circle" size={16} badgeSize={32} />}
          label="إجمالي المنتجات"
          value={formatNumber(summary.total_products)}
        />
        <StatCard
          icon={<IconBadge icon={AlertTriangle} color={summary.low_stock_count > 0 ? 'warning' : 'muted'} shape="circle" size={16} badgeSize={32} />}
          label="مخزون منخفض"
          value={formatNumber(summary.low_stock_count)}
          color={summary.low_stock_count > 0 ? '#f59e0b' : undefined}
        />
        <StatCard
          icon={<IconBadge icon={PackageX} color={summary.out_of_stock_count > 0 ? 'danger' : 'muted'} shape="circle" size={16} badgeSize={32} />}
          label="نفد أو سالب"
          value={formatNumber(summary.out_of_stock_count)}
          color={summary.out_of_stock_count > 0 ? '#ef4444' : undefined}
        />
        <StatCard
          icon={<IconBadge icon={Box} color="primary" shape="circle" size={16} badgeSize={32} />}
          label="إجمالي الوحدات"
          value={formatNumber(summary.total_units)}
        />
        <StatCard
          icon={<IconBadge icon={Coins} color="warning" shape="circle" size={16} badgeSize={32} />}
          label="قيمة المخزون"
          value={formatCurrency(summary.inventory_value)}
        />
      </div>

      {/* Search + filter tabs + sort + page size */}
      <div className={`card ${styles.toolbar}`}>
        <div className={styles.toolbarRow}>
          <div className={styles.searchWrap}>
            <Search size={18} className={styles.searchIcon} />
            <input
              className={`input ${styles.searchInput}`}
              placeholder="بحث باسم المنتج أو الباركود..."
              value={search}
              onChange={(e) => handleSearch(e.target.value)}
            />
            {search && (
              <button
                type="button"
                className={styles.clearSearchBtn}
                onClick={() => handleSearch('')}
                aria-label="مسح البحث"
              >
                <X size={16} />
              </button>
            )}
          </div>

          <div className={styles.controls}>
            <select
              className={`input ${styles.selectCompact}`}
              value={sort}
              onChange={(e) => handleSortChange(e.target.value as SortOption)}
              aria-label="ترتيب المنتجات"
            >
              <option value="id_desc">الأحدث إضافة</option>
              <option value="qty_asc">الأقل كمية أولاً</option>
              <option value="qty_desc">الأعلى كمية أولاً</option>
              <option value="name_asc">الاسم (أ-ي)</option>
            </select>

            <select
              className={`input ${styles.selectCompact}`}
              style={{ minWidth: '115px' }}
              value={perPage}
              onChange={(e) => handlePerPageChange(Number(e.target.value))}
              aria-label="عدد الصفوف"
            >
              <option value={20}>20 / صفحة</option>
              <option value={50}>50 / صفحة</option>
              <option value={100}>100 / صفحة</option>
            </select>
          </div>
        </div>

        <div className={styles.filterTabs} role="tablist" aria-label="تصفية حالة المخزون">
          <button
            type="button"
            role="tab"
            aria-selected={stockStatus === 'all'}
            className={`${styles.filterTab} ${stockStatus === 'all' ? styles.filterTabActive : ''}`}
            onClick={() => handleStatusChange('all')}
          >
            الكل <span className={styles.tabCount}>{formatNumber(summary.total_products)}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={stockStatus === 'low'}
            className={`${styles.filterTab} ${stockStatus === 'low' ? styles.filterTabActive : ''}`}
            onClick={() => handleStatusChange('low')}
          >
            مخزون منخفض <span className={styles.tabCount}>{formatNumber(summary.low_stock_count)}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={stockStatus === 'out'}
            className={`${styles.filterTab} ${stockStatus === 'out' ? styles.filterTabActive : ''}`}
            onClick={() => handleStatusChange('out')}
          >
            نفد / سالب <span className={styles.tabCount}>{formatNumber(summary.out_of_stock_count)}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={stockStatus === 'healthy'}
            className={`${styles.filterTab} ${stockStatus === 'healthy' ? styles.filterTabActive : ''}`}
            onClick={() => handleStatusChange('healthy')}
          >
            جيد <span className={styles.tabCount}>{formatNumber(healthyCount)}</span>
          </button>
        </div>
      </div>

      {/* Table + pagination */}
      <div className="card">
        <div className="table-wrapper">
          <table>
            <thead>
              <tr>
                <th>المنتج</th>
                <th>الباركود</th>
                <th>الكمية الحالية</th>
                <th>حد التنبيه</th>
                <th>الحالة</th>
                <th>قيمة المخزون</th>
                <th>تعديل</th>
              </tr>
            </thead>
            <tbody>
              {loading ? (
                <tr>
                  <td colSpan={7} style={{ textAlign: 'center', padding: '2.5rem' }}>
                    <span className="spinner" />
                  </td>
                </tr>
              ) : products.length === 0 ? (
                <tr>
                  <td colSpan={7}>
                    <div className={styles.emptyState}>
                      <Warehouse size={32} />
                      <strong>لا توجد منتجات مطابقة</strong>
                      <span>جرّب تغيير نص البحث أو اختيار تصفية أخرى</span>
                    </div>
                  </td>
                </tr>
              ) : (
                products.map((p) => {
                  const qty = Number(p.quantity) || 0
                  const threshold = Number(p.low_stock_threshold) || 0
                  const isNeg = qty < 0
                  const isOut = qty === 0
                  const isLow = qty > 0 && qty <= threshold
                  return (
                    <tr key={p.id}>
                      <td style={{ fontWeight: 600 }}>{p.name}</td>
                      <td><code style={{ fontSize: '0.8rem' }}>{p.barcode || '—'}</code></td>
                      <td style={{ fontWeight: 700, fontSize: '0.96rem', color: isNeg || isOut ? '#ef4444' : isLow ? '#f59e0b' : undefined }}>
                        {formatQty(qty, p.unit_type)}
                      </td>
                      <td>{formatQty(threshold, p.unit_type)}</td>
                      <td>
                        {isNeg ? (
                          <span className={`${styles.statusPill} ${styles.statusOut}`}>سالب</span>
                        ) : isOut ? (
                          <span className={`${styles.statusPill} ${styles.statusOut}`}>نفد</span>
                        ) : isLow ? (
                          <span className={`${styles.statusPill} ${styles.statusLow}`}>منخفض</span>
                        ) : (
                          <span className={`${styles.statusPill} ${styles.statusHealthy}`}>جيد</span>
                        )}
                      </td>
                      <td>{formatCurrency(qty * (Number(p.cost) || 0))}</td>
                      <td>
                        <button type="button" className="btn btn-ghost btn-sm" onClick={() => openAdjustModal(p)}>
                          <Pencil size={13} /> تعديل
                        </button>
                      </td>
                    </tr>
                  )
                })
              )}
            </tbody>
          </table>
        </div>

        <div className={styles.tableFooter}>
          <span className={styles.rangeText}>
            عرض {formatNumber(startIndex)} – {formatNumber(endIndex)} من أصل {formatNumber(totalItems)} منتج
          </span>
          <Pagination current={page} total={lastPage} onPage={handlePageChange} />
        </div>
      </div>

      {/* Adjust modal with set / add / subtract */}
      {editModal && (
        <div className="modal-overlay" onClick={(e) => e.target === e.currentTarget && setEditModal(null)}>
          <div className="modal" style={{ maxWidth: '410px' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: '1rem' }}>
              <h3 style={{ fontWeight: 700, margin: 0 }}>تعديل كمية المخزون</h3>
              <button type="button" className="btn btn-ghost btn-icon" onClick={() => setEditModal(null)}>
                <X size={18} />
              </button>
            </div>

            <p style={{ marginBottom: '0.85rem', color: 'var(--text-muted)', fontSize: '0.9rem' }}>
              المنتج: <strong style={{ color: 'var(--text)' }}>{editModal.name}</strong>
              <br />
              الكمية الحالية: <strong style={{ color: 'var(--text)' }}>{formatQty(Number(editModal.quantity) || 0, editModal.unit_type)}</strong>
            </p>

            <div className={styles.adjustTabs}>
              <button
                type="button"
                className={`${styles.adjustTab} ${adjustType === 'set' ? styles.adjustTabActive : ''}`}
                onClick={() => { setAdjustType('set'); setAdjustValue(Math.max(0, Number(editModal.quantity) || 0)) }}
              >
                تعيين مباشر
              </button>
              <button
                type="button"
                className={`${styles.adjustTab} ${adjustType === 'add' ? styles.adjustTabActive : ''}`}
                onClick={() => { setAdjustType('add'); setAdjustValue(0) }}
              >
                إضافة (+)
              </button>
              <button
                type="button"
                className={`${styles.adjustTab} ${adjustType === 'subtract' ? styles.adjustTabActive : ''}`}
                onClick={() => { setAdjustType('subtract'); setAdjustValue(0) }}
              >
                خصم (-)
              </button>
            </div>

            <label style={{ fontSize: '0.85rem', fontWeight: 600, display: 'block', marginBottom: '0.4rem' }}>
              {adjustType === 'set' ? 'الكمية الجديدة' : adjustType === 'add' ? 'الكمية المضافة' : 'الكمية المخصومة'}
            </label>
            <NumericInput
              className="input input-lg"
              step={editModal.unit_type === 'weight' || editModal.unit_type === 'liter' ? '0.001' : '1'}
              value={adjustValue}
              onChange={(e) => setAdjustValue(parseFloat(e.target.value) || 0)}
            />

            <div className={styles.previewResult}>
              <span>الرصيد بعد التعديل:</span>
              <strong style={{ color: computedPreviewQty < 0 ? '#ef4444' : 'var(--primary)' }}>
                {formatQty(computedPreviewQty, editModal.unit_type)}
              </strong>
            </div>

            <div style={{ display: 'flex', gap: '0.5rem', marginTop: '1rem' }}>
              <button
                type="button"
                className="btn btn-primary"
                style={{ flex: 1, justifyContent: 'center' }}
                onClick={() => void handleAdjust()}
                disabled={savingAdjust || computedPreviewQty < 0}
              >
                {savingAdjust ? <span className="spinner" /> : 'حفظ التعديل'}
              </button>
              <button type="button" className="btn btn-ghost" style={{ flex: 1, justifyContent: 'center' }} onClick={() => setEditModal(null)}>
                إلغاء
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}

function StatCard({ icon, label, value, color }: { icon: React.ReactNode; label: React.ReactNode; value: React.ReactNode; color?: string }) {
  return (
    <div className="stat-card">
      <div style={{ display: 'flex', alignItems: 'center', gap: '0.5rem' }}>
        {icon}
        <span className="stat-label">{label}</span>
      </div>
      <div className="stat-value" style={{ color: color || 'var(--text)' }}>{value}</div>
    </div>
  )
}
