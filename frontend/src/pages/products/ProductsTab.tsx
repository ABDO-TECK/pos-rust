import { useState, useMemo, useEffect } from 'react'
import type { ComponentType } from 'react'
import {
  Pencil,
  Trash2,
  Search,
  X,
  SlidersHorizontal,
  Camera,
  Printer,
  Scale,
  Droplet,
  Layers,
  Box,
  Tag,
  TrendingUp,
  Barcode,
  Package,
} from 'lucide-react'
import { formatCurrency, formatNumber, formatPercent } from '../../utils/formatters'
import Pagination from '../../components/Pagination'
import toast from 'react-hot-toast'
import PrintLabelsModal from '../../components/products/PrintLabelsModal'
import { extractApiError } from '../../utils/apiError'
import IconBadge from '../../components/common/IconBadge'

const UNIT_FILTERS = [
  { id: 'all', label: 'الكل' },
  { id: 'piece', label: 'بالقطعة' },
  { id: 'weight', label: 'بالوزن' },
  { id: 'liter', label: 'باللتر' },
]

const SORT_OPTIONS = [
  { id: 'name_asc', label: 'الاسم (أ ← ي)' },
  { id: 'name_desc', label: 'الاسم (ي ← أ)' },
  { id: 'newest', label: 'الأحدث إضافة' },
  { id: 'oldest', label: 'الأقدم إضافة' },
  { id: 'price_desc', label: 'سعر البيع (الأعلى أولاً)' },
  { id: 'price_asc', label: 'سعر البيع (الأدنى أولاً)' },
  { id: 'cost_desc', label: 'التكلفة (الأعلى أولاً)' },
  { id: 'margin_desc', label: 'هامش الربح (الأعلى أولاً)' },
  { id: 'margin_asc', label: 'هامش الربح (الأدنى أولاً)' },
]

const ARABIC_COLLATOR = new Intl.Collator('ar', { sensitivity: 'base' })

function getUnitType(p: Product): 'piece' | 'weight' | 'liter' {
  if (p.unit_type === 'weight' || p.unit_type === 'liter' || p.unit_type === 'piece') {
    return p.unit_type
  }
  return Number(p.sell_by_weight) === 1 ? 'weight' : 'piece'
}

function getMarginPct(p: Product): number {
  const price = Number(p.price) || 0
  const cost = Number(p.cost) || 0
  if (price <= 0) return 0
  return ((price - cost) / price) * 100
}

function StatCard({
  icon,
  label,
  value,
  color,
}: {
  icon: React.ReactNode
  label: React.ReactNode
  value: React.ReactNode
  color?: string
}) {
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

interface ProductsTabProps {
  allProducts: Product[]
  loadingProducts: boolean
  categories: Category[]
  onEditProduct: (product: Product) => void
  onDeleteProduct: (id: number, name: string) => void
}

export default function ProductsTab({
  allProducts,
  loadingProducts,
  categories,
  onEditProduct,
  onDeleteProduct,
}: ProductsTabProps) {
  const [search, setSearch] = useState('')
  const [categoryFilter, setCategoryFilter] = useState('')
  const [unitFilter, setUnitFilter] = useState('all')
  const [sortKey, setSortKey] = useState('name_asc')
  const [searchCameraOpen, setSearchCameraOpen] = useState(false)
  const [SearchScannerLazy, setSearchScannerLazy] = useState<ComponentType<{
    onResult: (text: string) => void
    onClose: () => void
  }> | null>(null)
  const [selectedProductIds, setSelectedProductIds] = useState<number[]>([])
  const [printModalOpen, setPrintModalOpen] = useState(false)
  const [currentPage, setCurrentPage] = useState(1)

  const q = search.trim().toLowerCase()

  useEffect(() => {
    setCurrentPage(1)
  }, [q, categoryFilter, unitFilter, sortKey])

  const displayProducts = useMemo(() => {
    let list = allProducts

    if (categoryFilter) {
      list = list.filter((p) => String(p.category_id ?? '') === categoryFilter)
    }

    if (unitFilter !== 'all') {
      list = list.filter((p) => getUnitType(p) === unitFilter)
    }

    if (q) {
      list = list.filter((p) => {
        const extra = (p.additional_barcodes || []).some((b) => String(b).toLowerCase().includes(q))
        return (
          p.name.toLowerCase().includes(q)
          || (p.barcode && p.barcode.toLowerCase().includes(q))
          || (p.box_barcode && p.box_barcode.toLowerCase().includes(q))
          || extra
        )
      })
    }

    const sorted = [...list]
    const nameCmp = (a: Product, b: Product) => ARABIC_COLLATOR.compare(String(a.name || ''), String(b.name || ''))

    switch (sortKey) {
      case 'name_desc':
        sorted.sort((a, b) => nameCmp(b, a))
        break
      case 'newest':
        sorted.sort((a, b) => Number(b.id) - Number(a.id))
        break
      case 'oldest':
        sorted.sort((a, b) => Number(a.id) - Number(b.id))
        break
      case 'price_desc':
        sorted.sort((a, b) => Number(b.price) - Number(a.price) || nameCmp(a, b))
        break
      case 'price_asc':
        sorted.sort((a, b) => Number(a.price) - Number(b.price) || nameCmp(a, b))
        break
      case 'cost_desc':
        sorted.sort((a, b) => Number(b.cost) - Number(a.cost) || nameCmp(a, b))
        break
      case 'margin_desc':
        sorted.sort((a, b) => getMarginPct(b) - getMarginPct(a) || nameCmp(a, b))
        break
      case 'margin_asc':
        sorted.sort((a, b) => getMarginPct(a) - getMarginPct(b) || nameCmp(a, b))
        break
      case 'name_asc':
      default:
        sorted.sort(nameCmp)
        break
    }

    return sorted
  }, [allProducts, q, categoryFilter, unitFilter, sortKey])

  // ── Catalog-only KPIs (stock counts/values live exclusively in Inventory) ──
  const { avgMargin, sizedCount, multiBarcodeCount } = useMemo(() => {
    let marginSum = 0
    let pricedCount = 0
    let sized = 0
    let multi = 0
    for (const p of allProducts) {
      if (Number(p.price) > 0) {
        marginSum += getMarginPct(p)
        pricedCount += 1
      }
      if ((p.sizes || []).length > 0) sized += 1
      if ((p.additional_barcodes || []).length > 0 || (p.units_per_box ?? 1) > 1 || p.box_barcode) {
        multi += 1
      }
    }
    return {
      avgMargin: pricedCount > 0 ? marginSum / pricedCount : 0,
      sizedCount: sized,
      multiBarcodeCount: multi,
    }
  }, [allProducts])

  const filtersActive =
    unitFilter !== 'all'
    || sortKey !== 'name_asc'
    || Boolean(categoryFilter)
    || Boolean(search.trim())

  const PAGE_SIZE = 15
  const totalPages = Math.max(1, Math.ceil(displayProducts.length / PAGE_SIZE))
  const paginatedProducts = displayProducts.slice((currentPage - 1) * PAGE_SIZE, currentPage * PAGE_SIZE)

  const clearProductFilters = () => {
    setUnitFilter('all')
    setSortKey('name_asc')
    setCategoryFilter('')
    setSearch('')
  }

  const toggleProductSelection = (id: number) => {
    setSelectedProductIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    )
  }

  const toggleAllSelection = (e: React.ChangeEvent<HTMLInputElement>) => {
    if (e.target.checked) {
      const newIds = new Set([...selectedProductIds, ...paginatedProducts.map((p) => p.id)])
      setSelectedProductIds(Array.from(newIds))
    } else {
      const visibleIds = paginatedProducts.map((p) => p.id)
      setSelectedProductIds(selectedProductIds.filter((id) => !visibleIds.includes(id)))
    }
  }

  const selectedProductsData = useMemo(() => {
    return allProducts
      .filter((p) => selectedProductIds.includes(p.id))
      .map((p) => ({ name: p.name, barcode: p.barcode, price: Number(p.price) }))
  }, [allProducts, selectedProductIds])

  return (
    <>
      {/* Catalog KPIs */}
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(150px, 1fr))', gap: '0.75rem' }}>
        <StatCard
          icon={<IconBadge icon={Package} color="secondary" shape="circle" size={16} badgeSize={32} />}
          label="إجمالي الأصناف"
          value={formatNumber(allProducts.length)}
        />
        <StatCard
          icon={<IconBadge icon={Tag} color="primary" shape="circle" size={16} badgeSize={32} />}
          label="الفئات"
          value={formatNumber(categories.length)}
        />
        <StatCard
          icon={<IconBadge icon={TrendingUp} color={avgMargin >= 15 ? 'primary' : 'warning'} shape="circle" size={16} badgeSize={32} />}
          label="متوسط هامش الربح"
          value={formatPercent(Math.round(avgMargin * 10) / 10)}
          color={avgMargin >= 0 ? 'var(--primary)' : 'var(--danger)'}
        />
        <StatCard
          icon={<IconBadge icon={Layers} color="secondary" shape="circle" size={16} badgeSize={32} />}
          label="منتجات بمقاسات"
          value={formatNumber(sizedCount)}
        />
        <StatCard
          icon={<IconBadge icon={Barcode} color="muted" shape="circle" size={16} badgeSize={32} />}
          label="باركود إضافي / صندوق"
          value={formatNumber(multiBarcodeCount)}
        />
      </div>

      {/* Search + catalog filters */}
      <div className="card" style={{ padding: '0.75rem', display: 'flex', flexDirection: 'column', gap: '0.75rem' }}>
        <div style={{ display: 'flex', gap: '0.4rem', alignItems: 'center', flexWrap: 'wrap' }}>
          <div style={{ position: 'relative', flex: '1 1 220px', minWidth: 0 }}>
            <Search size={18} style={{ position: 'absolute', top: '50%', transform: 'translateY(-50%)', right: '0.75rem', color: 'var(--text-muted)' }} />
            <input
              className="input"
              style={{ paddingRight: '2.5rem' }}
              placeholder="بحث بالاسم أو الباركود..."
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </div>
          {selectedProductIds.length > 0 && (
            <button
              type="button"
              className="btn btn-primary"
              style={{ flexShrink: 0 }}
              onClick={() => setPrintModalOpen(true)}
            >
              <Printer size={16} /> طباعة ملصقات ({formatNumber(selectedProductIds.length)})
            </button>
          )}
          <button
            type="button"
            className="btn btn-ghost btn-icon"
            style={{ flexShrink: 0, padding: '0.5rem' }}
            title="مسح الباركود بالكاميرا"
            aria-label="مسح الباركود بالكاميرا"
            onClick={async () => {
              try {
                if (!SearchScannerLazy) {
                  const m = await import('../../components/BarcodeCameraScanner')
                  setSearchScannerLazy(() => m.default)
                }
                setSearchCameraOpen(true)
              } catch (err) {
                toast.error(extractApiError(err, 'تعذر تحميل ماسح الباركود'))
              }
            }}
          >
            <Camera size={18} />
          </button>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: '0.5rem', flexWrap: 'wrap' }}>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: '0.35rem', fontSize: '0.82rem', fontWeight: 600, color: 'var(--text-muted)' }}>
            <SlidersHorizontal size={16} />
            نوع الوحدة
          </span>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: '0.35rem', flex: 1 }}>
            {UNIT_FILTERS.map((f) => (
              <button
                key={f.id}
                type="button"
                onClick={() => setUnitFilter(f.id)}
                className={`btn btn-sm ${unitFilter === f.id ? 'btn-primary' : 'btn-ghost'}`}
                style={{ fontSize: '0.78rem' }}
              >
                {f.label}
              </button>
            ))}
          </div>
        </div>

        <div style={{ display: 'flex', flexWrap: 'wrap', gap: '0.75rem', alignItems: 'flex-end' }}>
          <div style={{ flex: '1 1 160px', minWidth: 0 }}>
            <label style={{ display: 'block', fontSize: '0.78rem', fontWeight: 600, color: 'var(--text-muted)', marginBottom: '0.3rem' }}>الفئة</label>
            <select
              className="input"
              style={{ width: '100%' }}
              value={categoryFilter}
              onChange={(e) => setCategoryFilter(e.target.value)}
            >
              <option value="">كل الفئات</option>
              {categories.map((c) => (
                <option key={c.id} value={String(c.id)}>{c.name}</option>
              ))}
            </select>
          </div>
          <div style={{ flex: '1 1 200px', minWidth: 0 }}>
            <label style={{ display: 'block', fontSize: '0.78rem', fontWeight: 600, color: 'var(--text-muted)', marginBottom: '0.3rem' }}>الترتيب</label>
            <select
              className="input"
              style={{ width: '100%' }}
              value={sortKey}
              onChange={(e) => setSortKey(e.target.value)}
            >
              {SORT_OPTIONS.map((o) => (
                <option key={o.id} value={o.id}>{o.label}</option>
              ))}
            </select>
          </div>
          {filtersActive && (
            <button type="button" className="btn btn-ghost btn-sm" onClick={clearProductFilters} style={{ alignSelf: 'center' }}>
              <X size={14} /> مسح التصفية
            </button>
          )}
        </div>

        <div style={{ fontSize: '0.78rem', color: 'var(--text-muted)' }}>
          معروض {formatNumber(displayProducts.length)} من {formatNumber(allProducts.length)} منتج
          {filtersActive && ' — تم تطبيق تصفية أو ترتيب'}
        </div>
      </div>

      {/* Table */}
      <div className="card">
        <div className="table-wrapper">
          <table>
            <thead>
              <tr>
                <th style={{ width: '40px', textAlign: 'center' }}>
                  <input
                    type="checkbox"
                    checked={paginatedProducts.length > 0 && paginatedProducts.every((p) => selectedProductIds.includes(p.id))}
                    onChange={toggleAllSelection}
                  />
                </th>
                <th>المنتج</th>
                <th className="hide-mobile">الباركود</th>
                <th className="hide-mobile">الفئة</th>
                <th className="hide-mobile">التكلفة</th>
                <th>سعر البيع</th>
                <th>هامش الربح</th>
                <th>الإجراءات</th>
              </tr>
            </thead>
            <tbody>
              {loadingProducts ? (
                <tr><td colSpan={8} style={{ textAlign: 'center', padding: '2rem' }}><span className="spinner" /></td></tr>
              ) : paginatedProducts.length === 0 ? (
                <tr><td colSpan={8} style={{ textAlign: 'center', padding: '2rem', color: 'var(--text-muted)' }}>لا توجد منتجات مطابقة</td></tr>
              ) : paginatedProducts.map((p) => {
                const unitType = getUnitType(p)
                const price = Number(p.price) || 0
                const cost = Number(p.cost) || 0
                const profit = price - cost
                const margin = getMarginPct(p)
                const marginBadge = profit < 0 ? 'badge-red' : margin >= 20 ? 'badge-green' : 'badge-yellow'
                return (
                  <tr key={p.id} className={selectedProductIds.includes(p.id) ? 'selected-row' : ''}>
                    <td style={{ textAlign: 'center' }}>
                      <input
                        type="checkbox"
                        checked={selectedProductIds.includes(p.id)}
                        onChange={() => toggleProductSelection(p.id)}
                      />
                    </td>
                    <td style={{ fontWeight: 600 }}>
                      <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: '0.3rem' }}>
                        <span>{p.name}</span>
                        {unitType === 'weight' && (
                          <span className="badge badge-green" style={{ fontSize: '0.62rem', padding: '0.1rem 0.35rem', display: 'inline-flex', alignItems: 'center', gap: '0.2rem' }}>
                            <IconBadge icon={Scale} color="primary" shape="rounded" size={10} badgeSize={15} />
                            وزن
                          </span>
                        )}
                        {unitType === 'liter' && (
                          <span className="badge badge-green" style={{ fontSize: '0.62rem', padding: '0.1rem 0.35rem', display: 'inline-flex', alignItems: 'center', gap: '0.2rem' }}>
                            <IconBadge icon={Droplet} color="primary" shape="rounded" size={10} badgeSize={15} />
                            لتر
                          </span>
                        )}
                        {(p.units_per_box ?? 1) > 1 && unitType === 'piece' && (
                          <span className="badge badge-blue" style={{ fontSize: '0.62rem', padding: '0.1rem 0.35rem', display: 'inline-flex', alignItems: 'center', gap: '0.2rem' }} title="عدد القطع في الصندوق">
                            <IconBadge icon={Box} color="secondary" shape="rounded" size={10} badgeSize={15} />
                            صندوق ({formatNumber(p.units_per_box)})
                          </span>
                        )}
                        {(p.sizes || []).length > 0 && (
                          <span className="badge badge-blue" style={{ fontSize: '0.62rem', padding: '0.1rem 0.35rem', display: 'inline-flex', alignItems: 'center', gap: '0.2rem' }}>
                            <IconBadge icon={Layers} color="secondary" shape="rounded" size={10} badgeSize={15} />
                            {formatNumber((p.sizes || []).length)} مقاسات
                          </span>
                        )}
                      </div>
                      <div className="show-mobile" style={{ fontSize: '0.75rem', color: 'var(--text-muted)', fontWeight: 400 }}>
                        {p.barcode}
                        {(p.additional_barcodes || []).length > 0 && ` (+${formatNumber((p.additional_barcodes || []).length)})`}
                        {p.category_name ? ` · ${p.category_name}` : ''}
                      </div>
                    </td>
                    <td className="hide-mobile">
                      <code style={{ fontSize: '0.8rem' }}>{p.barcode}</code>
                      {(p.additional_barcodes || []).length > 0 && (
                        <div style={{ fontSize: '0.72rem', color: 'var(--text-muted)', marginTop: '0.2rem' }}>
                          +{formatNumber((p.additional_barcodes || []).length)} باركود إضافي
                        </div>
                      )}
                    </td>
                    <td className="hide-mobile">
                      {p.category_name
                        ? <span className="badge badge-blue">{p.category_name}</span>
                        : <span style={{ color: 'var(--text-muted)' }}>—</span>}
                    </td>
                    <td className="hide-mobile" style={{ fontVariantNumeric: 'tabular-nums' }}>{formatCurrency(cost)}</td>
                    <td style={{ fontWeight: 700, color: 'var(--primary)', fontVariantNumeric: 'tabular-nums' }}>{formatCurrency(price)}</td>
                    <td>
                      <div style={{ display: 'flex', flexDirection: 'column', alignItems: 'flex-start', gap: '0.15rem' }}>
                        <span style={{ fontSize: '0.82rem', fontWeight: 600, fontVariantNumeric: 'tabular-nums', color: profit < 0 ? 'var(--danger)' : 'var(--text)' }}>
                          {formatCurrency(profit)}
                        </span>
                        <span className={`badge ${marginBadge}`} style={{ fontSize: '0.68rem', padding: '0.08rem 0.4rem' }}>
                          {formatPercent(Math.round(margin * 10) / 10)}
                        </span>
                      </div>
                    </td>
                    <td>
                      <div style={{ display: 'flex', gap: '0.4rem' }}>
                        <button className="btn btn-ghost btn-sm" onClick={() => onEditProduct(p)} title="تعديل المنتج"><Pencil size={13} /></button>
                        <button className="btn btn-danger btn-sm" onClick={() => onDeleteProduct(p.id, p.name)} title="حذف المنتج"><Trash2 size={13} /></button>
                      </div>
                    </td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      </div>

      <Pagination current={currentPage} total={totalPages} onPage={setCurrentPage} />

      {/* Print Labels Modal */}
      {printModalOpen && (
        <PrintLabelsModal products={selectedProductsData} onClose={() => setPrintModalOpen(false)} />
      )}

      {/* Search Barcode Camera Scanner */}
      {SearchScannerLazy && searchCameraOpen && (
        <SearchScannerLazy
          onResult={(text) => {
            setSearch(text)
            setSearchCameraOpen(false)
            toast.success('تمت قراءة الباركود')
          }}
          onClose={() => setSearchCameraOpen(false)}
        />
      )}
    </>
  )
}
