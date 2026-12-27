import { useEffect, useState } from 'react';
import {
  Activity,
  CheckCircle2,
  Database,
  Layers,
  Menu,
  Moon,
  Palette,
  RefreshCw,
  Server,
  ShieldCheck,
  ShoppingCart,
  Sun,
  X,
} from 'lucide-react';
import {
  fetchHealth,
  getRuntimeInfo,
  isTauriRuntime,
  type HealthData,
  type RuntimeInfo,
} from './runtime/bridge';

const THEME_KEY = 'pos_ui_theme';

interface PhaseCardItem {
  phase: number;
  version: string;
  title: string;
  status: 'done' | 'next' | 'planned';
}

const PHASES: PhaseCardItem[] = [
  { phase: 1, version: 'v0.1.0-alpha.1', title: 'التأسيس والهوية البصرية و CI/CD', status: 'done' },
  { phase: 2, version: 'v0.1.0-alpha.2', title: 'مخطط PostgreSQL وترحيلات pos-db', status: 'done' },
  { phase: 3, version: 'v0.1.0-alpha.3', title: 'خادم Axum والأمان و RBAC', status: 'next' },
  { phase: 4, version: 'v0.1.0-alpha.4', title: 'المنتجات والأقسام والمزامنة و SSE', status: 'planned' },
  { phase: 5, version: 'v0.1.0-alpha.5', title: 'محرك المبيعات والولاء والمهام الخلفية', status: 'planned' },
  { phase: 6, version: 'v0.1.0-alpha.6', title: 'العملاء والموردون والتقارير و PDF', status: 'planned' },
  { phase: 7, version: 'v0.1.0-alpha.7', title: 'دمج واجهة React الـ 12 صفحة كاملة', status: 'planned' },
  { phase: 8, version: 'v0.1.0-alpha.8', title: 'Tauri 2 + PostgreSQL المحمول + LAN', status: 'planned' },
  { phase: 9, version: 'v0.1.0-beta.x', title: 'اختبار شامل E2E ومميزات جديدة', status: 'planned' },
  { phase: 10, version: 'v1.0.0', title: 'المراجعة الأمنية والإصدار المستقر', status: 'planned' },
];

export default function App() {
  const [dark, setDark] = useState<boolean>(
    () => document.documentElement.dataset.theme === 'dark'
  );
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const [runtime, setRuntime] = useState<RuntimeInfo | null>(null);
  const [health, setHealth] = useState<HealthData | null>(null);
  const [healthError, setHealthError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);

  const toggleTheme = () => {
    const next = !dark;
    const apply = () => {
      if (next) {
        document.documentElement.dataset.theme = 'dark';
        localStorage.setItem(THEME_KEY, 'dark');
      } else {
        delete document.documentElement.dataset.theme;
        localStorage.setItem(THEME_KEY, 'light');
      }
      setDark(next);
    };

    if (typeof document.startViewTransition === 'function') {
      document.startViewTransition(apply);
    } else {
      document.documentElement.classList.add('theme-changing');
      apply();
      window.setTimeout(() => document.documentElement.classList.remove('theme-changing'), 380);
    }
  };

  const checkBackend = async (info?: RuntimeInfo) => {
    setChecking(true);
    setHealthError(null);
    try {
      const resolved = info ?? runtime ?? (await getRuntimeInfo());
      setRuntime(resolved);
      const data = await fetchHealth(resolved.api_base_url);
      setHealth(data);
    } catch (err) {
      setHealth(null);
      setHealthError(err instanceof Error ? err.message : 'تعذّر الاتصال بالخادم');
    } finally {
      setChecking(false);
    }
  };

  useEffect(() => {
    void (async () => {
      const info = await getRuntimeInfo();
      setRuntime(info);
      await checkBackend(info);
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className="app-layout">
      <header className="mobile-header">
        <button
          type="button"
          className="mh-btn"
          aria-label="فتح القائمة"
          onClick={() => setSidebarOpen(true)}
        >
          <Menu size={22} />
        </button>
        <span className="mh-title">نظام نقاط البيع</span>
        <button
          type="button"
          className="mh-btn"
          aria-label="تبديل المظهر"
          onClick={toggleTheme}
        >
          {dark ? <Sun size={19} /> : <Moon size={19} />}
        </button>
      </header>

      <div
        className={`sidebar-overlay${sidebarOpen ? ' open' : ''}`}
        onClick={() => setSidebarOpen(false)}
      />

      <aside className={`sidebar-wrap${sidebarOpen ? ' open' : ''}`}>
        <div className="sidebar-panel">
          <div className="sidebar-header">
            <div
              style={{
                width: 36,
                height: 36,
                borderRadius: 10,
                background: 'rgba(34, 197, 94, 0.14)',
                color: '#22c55e',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                flexShrink: 0,
              }}
            >
              <ShoppingCart size={20} />
            </div>
            <div style={{ minWidth: 0, flex: 1 }}>
              <div style={{ color: '#fff', fontWeight: 700, fontSize: '0.95rem' }}>
                POS Desktop
              </div>
              <div style={{ color: '#9ca3af', fontSize: '0.75rem' }}>
                Rust + PostgreSQL
              </div>
            </div>
            <button
              type="button"
              className="sidebar-icon-btn sidebar-close-btn"
              style={{ display: 'none' }}
              aria-label="إغلاق القائمة"
              onClick={() => setSidebarOpen(false)}
            >
              <X size={18} />
            </button>
          </div>

          <nav className="sidebar-nav">
            <a href="#overview" className="sidebar-link sidebar-link--active">
              <Activity size={18} />
              <span>حالة النظام والتأسيس</span>
            </a>
            <a href="#identity" className="sidebar-link">
              <Palette size={18} />
              <span>الهوية البصرية</span>
            </a>
            <a href="#roadmap" className="sidebar-link">
              <Layers size={18} />
              <span>خطة المراحل الـ 10</span>
            </a>
          </nav>

          <div
            className="sidebar-footer"
            style={{
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: '0.5rem',
            }}
          >
            <div>
              <div style={{ color: '#e5e7eb', fontSize: '0.78rem', fontWeight: 600 }}>
                الإصدار {runtime?.version ?? '0.1.0-alpha.2'}
              </div>
              <div style={{ color: '#22c55e', fontSize: '0.72rem' }}>
                القناة: {runtime?.channel ?? 'alpha'}
              </div>
            </div>
            <button
              type="button"
              className="sidebar-icon-btn"
              aria-label="تبديل المظهر"
              onClick={toggleTheme}
              title={dark ? 'الوضع الفاتح' : 'الوضع الداكن'}
            >
              {dark ? <Sun size={18} /> : <Moon size={18} />}
            </button>
          </div>
        </div>
      </aside>

      <main className="main-content" id="overview">
        <div className="page-header">
          <div>
            <h2>تأسيس POS Desktop — Rust + Tauri 2 + PostgreSQL</h2>
            <p style={{ color: 'var(--text-muted)', fontSize: '0.88rem' }}>
              المرحلة 2 من 10 — مخطط PostgreSQL والترحيلات وطبقة pos-db وأداة pos-cli
            </p>
          </div>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void checkBackend()}
            disabled={checking}
          >
            <RefreshCw size={16} />
            <span>{checking ? 'جاري الفحص...' : 'فحص الخادم'}</span>
          </button>
        </div>

        <section className="stats-grid">
          <div className="stat-card">
            <span className="stat-label" style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <Server size={15} /> محرك الواجهة الخلفية
            </span>
            <span className="stat-value" style={{ fontSize: '1.25rem' }}>
              Rust / Axum
            </span>
            <span className={`badge ${health ? 'badge-green' : 'badge-yellow'}`}>
              {health ? 'متصل — يعمل بنجاح' : healthError ? 'غير متصل حالياً' : 'جاري الفحص'}
            </span>
          </div>

          <div className="stat-card">
            <span className="stat-label" style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <Database size={15} /> قاعدة البيانات
            </span>
            <span className="stat-value" style={{ fontSize: '1.25rem' }}>
              PostgreSQL
            </span>
            <span className={`badge ${health?.db_connected ? 'badge-green' : 'badge-blue'}`}>
              {health?.db_connected ? 'متصلة' : 'مخطط جاهز — pos-db'}
            </span>
          </div>

          <div className="stat-card">
            <span className="stat-label" style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <ShieldCheck size={15} /> بيئة التشغيل
            </span>
            <span className="stat-value" style={{ fontSize: '1.25rem' }}>
              {isTauriRuntime() ? 'Tauri 2 Desktop' : 'Web Preview'}
            </span>
            <span className="badge badge-green">
              الإصدار {runtime?.version ?? '0.1.0-alpha.2'}
            </span>
          </div>

          <div className="stat-card">
            <span className="stat-label" style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <CheckCircle2 size={15} /> حالة المرحلة 2
            </span>
            <span className="stat-value" style={{ fontSize: '1.25rem' }}>
              Alpha 2
            </span>
            <span className="badge badge-green">مخطط PostgreSQL جاهز</span>
          </div>
        </section>

        <section className="card" id="identity" style={{ padding: '1.25rem', marginBottom: '1.25rem' }}>
          <h3 style={{ fontSize: '1.05rem', fontWeight: 700, marginBottom: '0.75rem' }}>
            ألوان الهوية البصرية المستخرجة (المرجع: docs/VISUAL_IDENTITY.md)
          </h3>
          <div className="cards-grid">
            {[
              { name: 'Primary', hex: '#22c55e', label: 'الأخضر الأساسي' },
              { name: 'Sidebar', hex: '#1a1d2e', label: 'الشريط الجانبي' },
              { name: 'Secondary', hex: '#3b82f6', label: 'الأزرق الثانوي' },
              { name: 'Danger', hex: '#ef4444', label: 'أحمر التنبيه' },
              { name: 'Warning', hex: '#f59e0b', label: 'أصفر التحذير' },
            ].map((swatch) => (
              <div
                key={swatch.name}
                style={{
                  border: '1px solid var(--border)',
                  borderRadius: 'var(--radius)',
                  padding: '0.75rem',
                  display: 'flex',
                  alignItems: 'center',
                  gap: '0.65rem',
                }}
              >
                <span
                  style={{
                    width: 28,
                    height: 28,
                    borderRadius: 6,
                    background: swatch.hex,
                    flexShrink: 0,
                    border: '1px solid var(--border)',
                  }}
                />
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontWeight: 600, fontSize: '0.85rem' }}>{swatch.label}</div>
                  <div
                    style={{
                      color: 'var(--text-muted)',
                      fontSize: '0.75rem',
                      direction: 'ltr',
                      textAlign: 'right',
                    }}
                  >
                    {swatch.hex}
                  </div>
                </div>
              </div>
            ))}
          </div>
        </section>

        <section className="card" id="roadmap" style={{ padding: '1.25rem' }}>
          <h3 style={{ fontSize: '1.05rem', fontWeight: 700, marginBottom: '0.75rem' }}>
            خارطة مراحل التحول (Alpha → Beta → Stable)
          </h3>
          <div className="table-wrapper">
            <table>
              <thead>
                <tr>
                  <th>المرحلة</th>
                  <th>الإصدار</th>
                  <th>الوصف</th>
                  <th>الحالة</th>
                </tr>
              </thead>
              <tbody>
                {PHASES.map((item) => (
                  <tr key={item.phase}>
                    <td>المرحلة {item.phase}</td>
                    <td style={{ direction: 'ltr', textAlign: 'right' }}>
                      <code>{item.version}</code>
                    </td>
                    <td>{item.title}</td>
                    <td>
                      {item.status === 'done' && (
                        <span className="badge badge-green">المرحلة الحالية</span>
                      )}
                      {item.status === 'next' && (
                        <span className="badge badge-blue">الخطوة القادمة</span>
                      )}
                      {item.status === 'planned' && (
                        <span className="badge badge-gray">مخطط لها</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      </main>
    </div>
  );
}
