import { useEffect } from 'react'
import { NavLink, useNavigate } from 'react-router-dom'
import {
  ShoppingCart, Package, Truck, BarChart2,
  Users, LogOut, Store, Receipt, Settings, X, UserCheck, Moon, Sun,
  Warehouse, Building2, ZoomIn, ZoomOut,
} from 'lucide-react'
import useAuthStore from '../../store/authStore'
import useSettingsStore from '../../store/settingsStore'
import useThemeStore from '../../store/themeStore'
import useUpdateStore from '../../store/updateStore'
import useZoomStore from '../../store/zoomStore'
import toast from 'react-hot-toast'

const navItems = [
  { to: '/',           label: 'نقطة البيع',   icon: ShoppingCart, roles: ['admin', 'cashier'] },
  { to: '/sales',      label: 'سجل المبيعات', icon: Receipt,      roles: ['admin', 'cashier'] },
  { to: '/products',   label: 'المنتجات',     icon: Package,      roles: ['admin'] },
  { to: '/inventory',  label: 'المخزون',      icon: Warehouse,    roles: ['admin'] },
  { to: '/customers',  label: 'العملاء',       icon: UserCheck,    roles: ['admin', 'cashier'] },
  { to: '/suppliers',  label: 'الموردون',      icon: Truck,        roles: ['admin'] },
  { to: '/expenses',   label: 'المصروفات',     icon: Receipt,      roles: ['admin'] },
  { to: '/reports',    label: 'التقارير',      icon: BarChart2,    roles: ['admin'] },
  { to: '/branches',   label: 'الفروع',       icon: Building2,    roles: ['admin'] },
  { to: '/users',      label: 'المستخدمون',   icon: Users,        roles: ['admin'] },
  { to: '/settings',   label: 'الإعدادات',    icon: Settings,     roles: ['admin'] },
]

interface SidebarProps {
  onClose?: () => void
}

export default function Sidebar({ onClose }: SidebarProps) {
  const { user, logout } = useAuthStore()
  const { storeName } = useSettingsStore()
  const themeMode = useThemeStore((s) => s.mode)
  const toggleTheme = useThemeStore((s) => s.toggle)
  const { zoom, zoomIn, zoomOut, resetZoom } = useZoomStore()
  const navigate = useNavigate()

  const { hasUpdate, currentVersion, silentCheck } = useUpdateStore()

  useEffect(() => {
    if (user?.role === 'admin') {
      silentCheck()
    }
  }, [user?.role, silentCheck])

  const handleLogout = async () => {
    await logout()
    toast.success('تم تسجيل الخروج')
    navigate('/login')
    onClose?.()
  }

  const visibleItems = navItems.filter((item) => user?.role && item.roles.includes(user.role))

  return (
    <aside className="sidebar-panel">

      {/* Safe area for Window Controls */}
      <div className="drag-region" style={{ height: '36px', width: '100%' }} />

      {/* Logo row */}
      <div className="sidebar-header" style={{ paddingTop: '0.5rem', minHeight: '60px' }}>
        <Store size={24} color="#22c55e" style={{ flexShrink: 0 }} />
        <span className="sidebar-logo-text" style={{ color: '#fff', fontWeight: 700, fontSize: '1rem', flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          {storeName || 'نظام الكاشير'}
        </span>
        <button
          type="button"
          className="sidebar-icon-btn"
          onClick={toggleTheme}
          aria-label={themeMode === 'dark' ? 'الوضع الفاتح' : 'الوضع الداكن'}
          title={themeMode === 'dark' ? 'الوضع الفاتح' : 'الوضع الداكن'}
        >
          {themeMode === 'dark' ? <Sun size={20} /> : <Moon size={20} />}
        </button>
        {/* Close button — mobile only */}
        <button
          type="button"
          onClick={onClose}
          style={{ display: 'none' }}
          className="sidebar-close-btn sidebar-icon-btn"
          aria-label="إغلاق القائمة"
        >
          <X size={18} />
        </button>
      </div>

      {/* Nav links */}
      <nav className="sidebar-nav">
        {visibleItems.map((item) => (
          <NavLink
            key={item.to}
            to={item.to}
            end={item.to === '/'}
            onClick={onClose}
            className={({ isActive }) =>
              `sidebar-link${isActive ? ' sidebar-link--active' : ''}`
            }
          >
            <div style={{ position: 'relative', display: 'flex' }}>
              <item.icon size={18} style={{ flexShrink: 0 }} />
              {item.to === '/settings' && hasUpdate && (
                <span style={{
                  position: 'absolute', top: '-2px', right: '-2px',
                  width: '8px', height: '8px', background: 'var(--danger)',
                  borderRadius: '50%', border: '2px solid var(--sidebar-bg)',
                }} />
              )}
            </div>
            <span className="nav-label">{item.label}</span>
          </NavLink>
        ))}
      </nav>

      {/* User info + zoom + logout */}
      <div className="sidebar-footer">
        <div className="user-info" style={{ color: '#9ca3af', fontSize: '0.8rem', marginBottom: '0.5rem' }}>
          <div style={{ color: '#fff', fontWeight: 600 }}>{user?.name}</div>
          <div>{user?.role === 'admin' ? 'مدير النظام' : 'كاشير'}</div>
        </div>
        <button
          type="button"
          onClick={handleLogout}
          style={{
            display: 'flex', alignItems: 'center', gap: '0.5rem',
            background: 'transparent', border: 'none',
            color: '#ef4444', cursor: 'pointer',
            fontSize: '0.9rem', padding: '0.4rem 0',
          }}
        >
          <LogOut size={16} /> تسجيل الخروج
        </button>
        <div
          className="hide-mobile"
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: '0.25rem',
            marginTop: '0.5rem',
            padding: '0.25rem 0.35rem',
            borderRadius: 'var(--radius)',
            background: 'rgba(255,255,255,0.06)',
          }}
          title="تكبير / تصغير الشاشة (Ctrl + / - / 0)"
        >
          <button
            type="button"
            onClick={zoomOut}
            aria-label="تصغير"
            title="تصغير (Ctrl + -)"
            style={{ background: 'transparent', border: 'none', color: '#cbd5e1', cursor: 'pointer', padding: '0.15rem', display: 'flex' }}
          >
            <ZoomOut size={14} />
          </button>
          <button
            type="button"
            onClick={resetZoom}
            aria-label="إعادة الضبط 100%"
            title="إعادة الضبط إلى 100% (Ctrl + 0)"
            style={{ background: 'transparent', border: 'none', color: '#e2e8f0', cursor: 'pointer', fontSize: '0.72rem', fontWeight: 600, fontVariantNumeric: 'tabular-nums', padding: '0.1rem 0.3rem' }}
          >
            {Math.round(zoom * 100)}%
          </button>
          <button
            type="button"
            onClick={zoomIn}
            aria-label="تكبير"
            title="تكبير (Ctrl + +)"
            style={{ background: 'transparent', border: 'none', color: '#cbd5e1', cursor: 'pointer', padding: '0.15rem', display: 'flex' }}
          >
            <ZoomIn size={14} />
          </button>
        </div>
        {currentVersion && (
          <div style={{ textAlign: 'center', marginTop: '0.45rem', fontSize: '0.7rem', color: 'rgba(255,255,255,0.3)' }}>
            v{currentVersion}
          </div>
        )}
      </div>
    </aside>
  )
}
