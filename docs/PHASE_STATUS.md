# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.5
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `alpha`
- **الإصدار الحالي:** `0.1.0-alpha.5`
- **المرحلة المكتملة:** المرحلة 5 من 10 — محرك المبيعات الكامل و Idempotency والفواتير المحجوزة ونظام الولاء وطابور المهام الخلفية `job_queue`

---

## سجل المراحل

### المرحلة 5 — `v0.1.0-alpha.5` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد التحقق والنشر على GitHub Actions
- **ما تم تنفيذه:**
  - رفع الإصدار إلى `0.1.0-alpha.5` عبر جميع الملفات الخمسة.
  - إضافة خدمة نقاط الولاء (`crates/pos-db/src/loyalty.rs`) ومساراتها (`routes/loyalty.rs`): `/api/v1/loyalty/status`, `/api/v1/loyalty/{customerId}/history`, `/api/v1/loyalty/{customerId}/redeem`.
  - إضافة طابور المهام الخلفية (`crates/pos-db/src/jobs.rs`) عبر `SELECT ... FOR UPDATE SKIP LOCKED` مع معالجة `earn_loyalty_points` ومهام الصيانة (`cleanup_old_jobs`, `cleanup_inventory_events`, `cleanup_old_logs`, `send_low_stock_alert`, `log_audit_event`).
  - تنفيذ محرك المبيعات الكامل (`routes/sales.rs`): `GET/POST /api/v1/sales`, `GET/PUT/DELETE /api/v1/sales/{id}`, `PUT /api/v1/sales/{id}/status` مع `sale_idempotency_keys` وتجزئة SHA-256 المعيارية، الخصم الذرّي للمخزون مع سياسة `prevent_negative_stock`، تخزين `unit_cost`، إدارة الفواتير المحجوزة وعكس المخزون عند التعديل أو الحذف، إنشاء العميل الجديد وقيود `customer_ledger`، وصلاحيات `sales.override_price` و`sales.discount` و`invoices.update_reserved`.
  - إضافة أمر `pos-cli process-jobs` (`--daemon`, `--max=<N>`) وإدراجه ضمن فحص CI/Release.
  - إضافة اختبارات تكامل شاملة ضد PostgreSQL 16 في `crates/pos-server/tests/api_phase5.rs`.
- **أين توقفنا:**
  - جاهزية المرحلة 5 (`v0.1.0-alpha.5`) ومزامنتها مع GitHub Actions.
- **الخطوة القادمة (المرحلة 6 — `v0.1.0-alpha.6`):**
  - العملاء والموردون والمشتريات المجمعة وكشوف الحسابات (CTE + الرصيد الافتتاحي) والمصروفات وفئاتها والتقارير الخمسة وملفات PDF العربية RTL ومقاييس الصحة وسجلات الأخطاء.

### المرحلة 4 — `v0.1.0-alpha.4` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.4

### المرحلة 3 — `v0.1.0-alpha.3` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.3

### المرحلة 2 — `v0.1.0-alpha.2` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.2

### المرحلة 1 — `v0.1.0-alpha.1` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.1
