import { useState, useEffect } from 'react'
import { Plus, X, Tag, Warehouse } from 'lucide-react'
import { Link } from 'react-router-dom'
import {
  createProduct,
  updateProduct,
  deleteProduct,
  getCategories,
  createCategory,
  updateCategory,
  deleteCategory,
} from '../api/endpoints'
import { formatNumber } from '../utils/formatters'
import { formatProductApiError } from './products/ProductForm'
import toast from 'react-hot-toast'
import useProductStore from '../store/productStore'
import { useConfirmStore } from '../store/confirmStore'

import ProductsTab from './products/ProductsTab'
import CategoriesTab from './products/CategoriesTab'
import ProductForm from './products/ProductForm'
import { extractApiError } from '../utils/apiError'
import { emptyProduct, normalizeProductPayload } from './products/productNormalization'

function TabBtn({ active, onClick, children }: { active: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button
      onClick={onClick}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        padding: '0.5rem 1.25rem',
        background: 'none',
        border: 'none',
        cursor: 'pointer',
        fontWeight: active ? 700 : 400,
        color: active ? 'var(--primary)' : 'var(--text-muted)',
        borderBottom: `2px solid ${active ? 'var(--primary)' : 'transparent'}`,
        marginBottom: '-2px',
        fontSize: '0.9rem',
        fontFamily: 'inherit',
        whiteSpace: 'nowrap',
      }}
    >
      {children}
    </button>
  )
}

export default function Products() {
  const [tab, setTab] = useState<'products' | 'categories'>('products')

  // ── Products (Catalog master data only; stock control lives in Inventory) ──
  const [allProducts, setAllProducts] = useState<Product[]>([])
  const [loadingProducts, setLoadingProducts] = useState(false)
  const [productModal, setProductModal] = useState<'create' | 'edit' | null>(null)
  const [productForm, setProductForm] = useState(emptyProduct)
  const [editProductId, setEditProductId] = useState<number | null>(null)
  const [savingProduct, setSavingProduct] = useState(false)

  // ── Categories ──
  const [categories, setCategories] = useState<Category[]>([])
  const [loadingCategories, setLoadingCategories] = useState(false)
  const [categoryModal, setCategoryModal] = useState<'create' | 'edit' | null>(null)
  const [categoryForm, setCategoryForm] = useState({ name: '' })
  const [editCategoryId, setEditCategoryId] = useState<number | null>(null)
  const [savingCategory, setSavingCategory] = useState(false)
  const { confirm } = useConfirmStore()

  // ── Load ──
  const loadProducts = async () => {
    setLoadingProducts(true)
    try {
      setAllProducts(await useProductStore.getState().fetchProducts({}, true))
    } finally {
      setLoadingProducts(false)
    }
  }

  const loadCategories = async () => {
    setLoadingCategories(true)
    try {
      const res = await getCategories({ limit: 500 })
      const raw = res.data.data as unknown
      setCategories(Array.isArray(raw) ? (raw as Category[]) : ((raw as { data?: Category[] })?.data ?? []))
    } finally {
      setLoadingCategories(false)
    }
  }

  useEffect(() => {
    void loadProducts()
    void loadCategories()
  }, [])

  // ── Product actions ──
  const openCreateProduct = () => {
    setProductForm({ ...emptyProduct })
    setEditProductId(null)
    setProductModal('create')
  }

  const openEditProduct = (p: Product) => {
    const extras = p.additional_barcodes || []
    setProductForm({
      ...p,
      category_id: p.category_id ?? '',
      units_per_box: p.units_per_box ?? 1,
      sell_by_weight: p.sell_by_weight ?? 0,
      unit_type: p.unit_type ?? (p.sell_by_weight === 1 ? 'weight' : 'piece'),
      barcodes: [p.barcode || '', ...extras],
      sizes: p.sizes || [],
    } as typeof emptyProduct)
    setEditProductId(p.id)
    setProductModal('edit')
  }

  const handleSaveProduct = async () => {
    const payload = normalizeProductPayload(productForm)

    setSavingProduct(true)
    try {
      if (productModal === 'create') {
        await createProduct(payload as unknown as Partial<Product>)
        toast.success('تم إضافة المنتج')
      } else if (editProductId !== null) {
        await updateProduct(editProductId, payload as unknown as Partial<Product>)
        toast.success('تم تحديث المنتج')
      }
      setProductModal(null)
      void loadProducts()
      useProductStore.getState().invalidateCache()
    } catch (err) {
      toast.error(formatProductApiError(err))
    } finally {
      setSavingProduct(false)
    }
  }

  const handleDeleteProduct = async (id: number, name: string) => {
    if (!(await confirm(`هل تريد حذف "${name}"؟`))) return
    try {
      await deleteProduct(id)
      toast.success('تم حذف المنتج')
      void loadProducts()
      useProductStore.getState().invalidateCache()
    } catch (err) {
      toast.error(extractApiError(err, 'حدث خطأ أثناء الحذف'))
    }
  }

  // ── Category actions ──
  const openCreateCategory = () => {
    setCategoryForm({ name: '' })
    setEditCategoryId(null)
    setCategoryModal('create')
  }
  const openEditCategory = (c: Category) => {
    setCategoryForm({ name: c.name })
    setEditCategoryId(c.id)
    setCategoryModal('edit')
  }

  const handleSaveCategory = async () => {
    if (!categoryForm.name.trim()) {
      toast.error('اسم الفئة مطلوب')
      return
    }
    setSavingCategory(true)
    try {
      if (categoryModal === 'create') {
        await createCategory(categoryForm)
        toast.success('تم إضافة الفئة')
      } else if (editCategoryId !== null) {
        await updateCategory(editCategoryId, categoryForm)
        toast.success('تم تحديث الفئة')
      }
      setCategoryModal(null)
      void loadCategories()
    } catch (err) {
      toast.error(extractApiError(err, 'حدث خطأ'))
    } finally {
      setSavingCategory(false)
    }
  }

  const handleDeleteCategory = async (id: number, name: string) => {
    if (!(await confirm(`هل تريد حذف فئة "${name}"؟ سيتم إلغاء ربط المنتجات بها.`))) return
    try {
      await deleteCategory(id)
      toast.success('تم حذف الفئة')
      void loadCategories()
      void loadProducts()
    } catch (err) {
      toast.error(extractApiError(err, 'حدث خطأ أثناء الحذف'))
    }
  }

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '1rem' }}>

      {/* Header */}
      <div className="page-header" style={{ flexWrap: 'wrap', gap: '0.75rem' }}>
        <div>
          <h2 style={{ margin: 0 }}>{tab === 'products' ? 'كتالوج المنتجات والأسعار' : 'الفئات'}</h2>
          <p style={{ margin: '0.2rem 0 0', fontSize: '0.82rem', color: 'var(--text-muted)' }}>
            {tab === 'products'
              ? 'إدارة بيانات الأصناف، التسعير، هوامش الربح، الباركودات، المقاسات، وطباعة الملصقات.'
              : 'تنظيم فئات الأصناف لسهولة التصفية والتقارير.'}
          </p>
        </div>
        <div style={{ display: 'flex', gap: '0.5rem', flexWrap: 'wrap', alignItems: 'center' }}>
          <Link to="/inventory" className="btn btn-ghost btn-sm" style={{ textDecoration: 'none' }}>
            <Warehouse size={15} /> إدارة الكميات في المخزون ←
          </Link>
          {tab === 'products'
            ? <button className="btn btn-primary" onClick={openCreateProduct}><Plus size={16} /> إضافة منتج</button>
            : <button className="btn btn-primary" onClick={openCreateCategory}><Plus size={16} /> إضافة فئة</button>
          }
        </div>
      </div>

      {/* Tabs */}
      <div className="tabs-scroll" style={{ marginTop: '-0.5rem' }}>
        <TabBtn active={tab === 'products'} onClick={() => setTab('products')}>
          المنتجات
          <span className="badge badge-gray" style={{ fontSize: '0.72rem', marginRight: '0.3rem' }}>{formatNumber(allProducts.length)}</span>
        </TabBtn>
        <TabBtn active={tab === 'categories'} onClick={() => setTab('categories')}>
          <Tag size={14} style={{ marginLeft: '0.3rem' }} />
          الفئات
          <span className="badge badge-gray" style={{ fontSize: '0.72rem', marginRight: '0.3rem' }}>{formatNumber(categories.length)}</span>
        </TabBtn>
      </div>

      {/* ── Products Tab ── */}
      {tab === 'products' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: '1rem' }}>
          <ProductsTab
            allProducts={allProducts}
            loadingProducts={loadingProducts}
            categories={categories}
            onEditProduct={openEditProduct}
            onDeleteProduct={handleDeleteProduct}
          />
        </div>
      )}

      {/* ── Categories Tab ── */}
      {tab === 'categories' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: '1rem' }}>
          <CategoriesTab
            categories={categories}
            loadingCategories={loadingCategories}
            allProducts={allProducts}
            onEditCategory={openEditCategory}
            onDeleteCategory={handleDeleteCategory}
          />
        </div>
      )}

      {/* ── Product Modal ── */}
      {productModal && (
        <div className="modal-overlay" onClick={(e) => e.target === e.currentTarget && setProductModal(null)}>
          <div className="modal" style={{ maxWidth: '900px' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: '1.25rem' }}>
              <h2 style={{ fontWeight: 700 }}>{productModal === 'create' ? 'إضافة منتج جديد' : 'تعديل المنتج'}</h2>
              <button className="btn btn-ghost btn-icon" onClick={() => setProductModal(null)}><X size={18} /></button>
            </div>
            <ProductForm
              form={productForm}
              setForm={setProductForm}
              categories={categories}
              modalKey={productModal + (editProductId ?? 'new')}
              allProducts={allProducts}
              editingProductId={productModal === 'edit' ? editProductId : null}
            />
            <div style={{ display: 'flex', gap: '0.5rem', marginTop: '1.25rem' }}>
              <button className="btn btn-primary" style={{ flex: 1, justifyContent: 'center' }} onClick={handleSaveProduct} disabled={savingProduct}>
                {savingProduct ? <span className="spinner" /> : null} حفظ
              </button>
              <button className="btn btn-ghost" style={{ flex: 1, justifyContent: 'center' }} onClick={() => setProductModal(null)}>إلغاء</button>
            </div>
          </div>
        </div>
      )}

      {/* ── Category Modal ── */}
      {categoryModal && (
        <div className="modal-overlay" onClick={(e) => e.target === e.currentTarget && setCategoryModal(null)}>
          <div className="modal" style={{ maxWidth: '400px' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: '1.25rem' }}>
              <h2 style={{ fontWeight: 700 }}>{categoryModal === 'create' ? 'إضافة فئة جديدة' : 'تعديل الفئة'}</h2>
              <button className="btn btn-ghost btn-icon" onClick={() => setCategoryModal(null)}><X size={18} /></button>
            </div>
            <div>
              <label style={{ fontSize: '0.85rem', fontWeight: 600, display: 'block', marginBottom: '0.4rem' }}>اسم الفئة *</label>
              <input
                className="input input-lg"
                placeholder="مثال: مشروبات، مواد غذائية..."
                value={categoryForm.name}
                onChange={(e) => setCategoryForm({ name: e.target.value })}
                onKeyDown={(e) => e.key === 'Enter' && handleSaveCategory()}
                autoFocus
              />
            </div>
            <div style={{ display: 'flex', gap: '0.5rem', marginTop: '1.25rem' }}>
              <button className="btn btn-primary" style={{ flex: 1, justifyContent: 'center' }} onClick={handleSaveCategory} disabled={savingCategory}>
                {savingCategory ? <span className="spinner" /> : null} حفظ
              </button>
              <button className="btn btn-ghost" style={{ flex: 1, justifyContent: 'center' }} onClick={() => setCategoryModal(null)}>إلغاء</button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}
