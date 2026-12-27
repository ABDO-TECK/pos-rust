# مرجع الهوية البصرية — POS Desktop (Visual Identity Reference)

تم استخراج هذا المرجع بالكامل وحرفياً من المشروع الأصلي (`c:\xampp\htdocs\pos`) ليكون المرجع الدائم لجميع مراحل التحول إلى **Rust + Tauri 2 + PostgreSQL** لضمان مطابقة بصرية 100%.

المصادر الأصلية المستخرج منها:
- `frontend/src/styles/global.css`
- `frontend/src/styles/layout.css`
- `frontend/src/styles/sidebar.css`
- `frontend/src/styles/components.css`
- `frontend/src/styles/responsive.css`
- `frontend/src/styles/ledger-statement.css`
- `frontend/src/utils/print-invoice.css`
- `frontend/src/pages/Login.module.css`
- `frontend/src/pages/Pos.module.css`
- `electron/assets/splash.html`
- `electron/assets/recovery.html`

---

## 1. الاتجاه والخطوط (Direction & Typography)

- **الاتجاه واللغة:** `<html lang="ar" dir="rtl">`
- **حجم الخط الأساسي:**
  - سطح المكتب: `15px`
  - الهاتف (`max-width: 767px`): `14px`
- **عائلة الخط (Offline-First بدون CDN):**
  - الواجهة: `'Tajawal', 'Segoe UI', Tahoma, sans-serif`
  - الطباعة: `system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Tahoma, sans-serif`
- **ارتفاع السطر:** `line-height: 1.6`
- **إخفاء أسهم حقول الأرقام:** `input[type="number"]` بدون أزرار `spin-button` (`-moz-appearance: textfield`).
- **شريط التمرير:** عرض وارتفاع `6px`، مسار `var(--bg)`، مقبض `var(--border)` بنصف قطر `3px`.

---

## 2. متغيرات الألوان — الوضع الفاتح (Light Theme `:root`)

```css
:root {
  --primary:     #22c55e;
  --primary-d:   #16a34a;
  --secondary:   #3b82f6;
  --secondary-d: #2563eb;
  --danger:      #ef4444;
  --danger-d:    #dc2626;
  --warning:     #f59e0b;
  --bg:          #f9fafb;
  --surface:     #ffffff;
  --border:      #e5e7eb;
  --text:        #111827;
  --text-muted:  #6b7280;
  --radius:      0.5rem;
  --shadow:      0 1px 3px rgba(0,0,0,.1), 0 1px 2px rgba(0,0,0,.06);
  --shadow-md:   0 4px 6px rgba(0,0,0,.07), 0 2px 4px rgba(0,0,0,.06);
}
```

### الشارات والتنبيهات (الوضع الفاتح)
| الصنف | الخلفية | لون النص |
|---|---|---|
| `.badge-green` | `#dcfce7` | `#166534` |
| `.badge-blue` | `#dbeafe` | `#1e40af` |
| `.badge-red` | `#fee2e2` | `#991b1b` |
| `.badge-yellow` | `#fef9c3` | `#854d0e` |
| `.badge-gray` | `#f3f4f6` | `#374151` |
| `.alert-warning` | `#fef9c3` (حد `#fbbf24`) | `#92400e` |
| Hover صف الجدول | `#f0fdf4` | — |

---

## 3. متغيرات الألوان — الوضع الداكن (`html[data-theme="dark"]`)

```css
html[data-theme="dark"] {
  color-scheme: dark;
  --bg:         #0f1419;
  --surface:    #1a1f2e;
  --border:     #2d3548;
  --text:       #f3f4f6;
  --text-muted: #9ca3af;
  --shadow:     0 1px 3px rgba(0,0,0,.4), 0 1px 2px rgba(0,0,0,.3);
  --shadow-md:  0 4px 20px rgba(0,0,0,.45), 0 2px 8px rgba(0,0,0,.2);
}
```

### الشارات والتنبيهات (الوضع الداكن)
| الصنف | الخلفية | لون النص |
|---|---|---|
| `.badge-green` | `rgba(34,197,94,.18)` | `#86efac` |
| `.badge-blue` | `rgba(59,130,246,.22)` | `#93c5fd` |
| `.badge-red` | `rgba(239,68,68,.22)` | `#fca5a5` |
| `.badge-yellow` | `rgba(245,158,11,.22)` | `#fcd34d` |
| `.badge-gray` | `#374151` | `#e5e7eb` |
| `.alert-warning` | `rgba(245, 158, 11, 0.15)` (حد `rgba(245, 158, 11, 0.3)`) | `#fbbf24` |
| Hover صف الجدول | `rgba(34,197,94,.1)` | — |
| Focus `.input` | حد `var(--primary)` + ظل `0 0 0 3px rgba(34,197,94,.22)` | — |

- **مفتاح حفظ الثيم:** `localStorage` → `pos_ui_theme` (`light` | `dark`).
- **انتقال الثيم:** `document.startViewTransition` إن كان مدعوماً، وإلا صنف `html.theme-changing` لمدة `350ms` (مع احترام `prefers-reduced-motion: reduce`).

---

## 4. الهيكل العام والشريط الجانبي (Shell & Sidebar)

- **خلفية الشريط الجانبي والهيدر العلوي للهاتف:** `#1a1d2e`
- **لون الحدود الداخلية للشريط الجانبي:** `#2d3147`
- **لون الرابط غير النشط:** `#9ca3af` (وعند Hover: `#e5e7eb` مع خلفية `rgba(255, 255, 255, 0.08)`)
- **لون الرابط النشط (`.sidebar-link--active`):** `#22c55e` مع خلفية `rgba(34, 197, 94, 0.14)` (وعند Hover: `#4ade80` مع خلفية `rgba(34, 197, 94, 0.2)`)
- **الأبعاد:**
  - عرض الشريط الجانبي (سطح المكتب `>= 1024px`): `220px` ثابت (`position: sticky`).
  - عرض الدرج الجانبي (الهاتف والتابلت `<= 1023px`): `260px` (`max-width: min(260px, 88vw)`) ينزلق من اليمين (`translateX(100%)` → `0`).
  - ارتفاع الهيدر العلوي للهاتف (`.mobile-header`): `56px`، خلفية `#1a1d2e`، ظل `0 2px 8px rgba(0,0,0,.25)`.
  - خلفية طبقة التعتيم (`.sidebar-overlay`): `rgba(0,0,0,.55)`.
  - المسافة الداخلية للمحتوى الرئيسي (`.main-content`): `1.5rem` (وعلى الشاشات `<= 1023px`: `1rem` مع `padding-top: calc(56px + 1rem)`).

---

## 5. نقاط التوقف والتخطيطات (Breakpoints & Layouts)

- `<= 480px`: عمود واحد لـ `.resp-2col`.
- `<= 767px`: هاتف (خط `14px`، تكديس `.filter-bar`، إخفاء `.hide-mobile`، تفعيل تبويبات POS السفلية).
- `<= 1023px`: هاتف + تابلت (هيدر علوي `56px` + درج جانبي منزلق + إخفاء `.split-list` عند فتح التفاصيل).
- `>= 1024px`: سطح مكتب (شريط جانبي ثابت `220px`).

### أبعاد شاشة الكاشير (POS)
- **لوحة المنتجات (`.productsPanel`):** مرنة (`flex: 1`)، شبكة `repeat(auto-fill, minmax(110px, 1fr))` بمسافة `0.4rem` (وعلى الهاتف `minmax(90px, 1fr)` بمسافة `0.35rem`).
- **لوحة السلة (`.cartPanel`):** عرض ثابت `340px` على سطح المكتب، مسافة داخلية `0.75rem`.
- **شارة عدد السلة على الهاتف (`.tabBadge`):** خلفية `var(--primary)`، نص أبيض، `border-radius: 9999px`.

### التخطيط المنقسم (Split Layout — العملاء والموردون)
- `.split-list.is-split`: عرض `320px`.
- `.split-detail`: `flex: 1`.

### الزوايا والظلال للنوافذ المنبثقة
- `.modal`: `border-radius: calc(var(--radius) * 1.5)` (`0.75rem`)، `max-width: 480px`، `max-height: 90vh`، `padding: 1.75rem`.
- `.modal-overlay`: `background: rgba(0,0,0,.45)`، `z-index: 1000`.

---

## 6. شاشة الدخول (Login)

- **الوضع الفاتح:** `background: linear-gradient(135deg, #1a1d2e 0%, #22c55e22 100%);`
- **الوضع الداكن:** `background: linear-gradient(135deg, #0a0c12 0%, rgba(34,197,94,0.14) 100%);`
- **زر تبديل الثيم:** ثابت أعلى اليسار (`top: 1rem; left: 1rem`).

---

## 7. كشوفات الحساب (Ledger Statement)

- **محاذاة الأرقام والتواريخ:** `direction: ltr; unicode-bidi: isolate; font-variant-numeric: tabular-nums;`.
- **التواريخ (`.statement-date bdi`):** `direction: ltr; unicode-bidi: bidi-override; text-align: left;`.
- **لون المدين (العمود 3):** `var(--danger)` (`#ef4444`).
- **لون الدائن (العمود 4):** `var(--primary-d)` (`#16a34a`).
- **الرصيد (العمود 5):** `font-weight: 800`.
- **رأس الجدول:** مثبت (`position: sticky; top: 0`)، حجم خط `0.72rem`، وزن `800`.

---

## 8. هوية الطباعة (Print & Receipts — 80mm / A4)

- **الألوان:** أسود خالص `#000000` على أبيض `#ffffff`.
- **الاتجاه:** `direction: rtl; unicode-bidi: embed;`.
- **حدود الجداول:** `1.5pt solid #000000`.
- **فاصل الإجمالي (`.total-section`):** `border-top: 2px dashed #000000;`.
- **أوزان الخطوط:** عالية للوضوح الحراري (`700`–`900`).
- **إعداد الصفحة:** `@page { size: 100% auto; margin: 0 !important; padding: 0 !important; }`.
- **إخفاء عناصر الشاشة:** `.no-print { display: none !important; visibility: hidden !important; }`.

---

## 9. شاشة البداية (Splash Screen)

- **الخلفية:** `#1a1d2e`، حد `1px solid #2d3147`، زوايا `16px`.
- **حاوية الشعار:** `80×80px`، خلفية `rgba(34, 197, 94, 0.1)`، زوايا `20px`، ظل `0 4px 15px rgba(34, 197, 94, 0.15)`.
- **المؤشر الدوّار:** `48×48px`، حد `3px solid rgba(255, 255, 255, 0.1)`، أعلى `3px solid #22c55e`.
- **التوهّج الخلفي:** `radial-gradient(circle, rgba(34,197,94,0.15) 0%, rgba(0,0,0,0) 70%)`.

---

## 10. شاشة الاسترداد (Recovery Console)

```css
--bg-color: #0b0f19;
--card-bg: #151d30;
--text-color: #e2e8f0;
--text-muted: #94a3b8;
--primary: #3b82f6;
--primary-hover: #2563eb;
--danger: #ef4444;
--danger-bg: rgba(239, 68, 68, 0.1);
--success: #10b981;
--border-color: #1e293b;
```

- **عرض الحاوية الأقصى:** `760px`، زوايا `12px`، حشوة `30px`.
- **مخرجات التشخيص البرمجية:** خلفية `#0a0e17`، نص `#38bdf8`، خط `monospace`.
