# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.4
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `alpha`
- **الإصدار الحالي:** `0.1.0-alpha.4`
- **المرحلة المكتملة:** المرحلة 4 من 10 — الأقسام والمنتجات والمقاسات والباركودات المتعددة ومزامنة الكتالوج والمخزون وبث SSE الحي

---

## سجل المراحل

### المرحلة 4 — `v0.1.0-alpha.4` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد التحقق والنشر على GitHub Actions
- **ما تم تنفيذه:**
  - رفع الإصدار إلى `0.1.0-alpha.4` عبر جميع الملفات الخمسة.
  - تنفيذ مسارات الأقسام (`routes/categories.rs`): CRUD مع عداد المنتجات النشطة وتدقيق إلزامي.
  - تنفيذ مسارات المنتجات (`routes/products.rs`): المقاسات المتعددة (`sizes[]` مع الحفاظ على الأبناء عند التحديث الجزئي)، الباركود الأساسي وباركود الكرتونة (`scanned_as_box`) والباركودات الإضافية، البحث العربي عبر `pg_trgm`، سجل تغييرات الأسعار (`price-history`)، والحذف الناعم مع تحرير الباركود.
  - تنفيذ المزامنة التفاضلية للكتالوج (`routes/catalog_sync.rs`): `/api/v1/products/sync` بمؤشر `cursor` موقّع بـ **HMAC** يجمع Snapshot ثم Delta مع tombstones `_deleted: true`.
  - تنفيذ المخزون (`routes/inventory.rs`) وبث الأحداث الحية (`routes/sse.rs`): `/api/sse/inventory` و `/api/v1/sse/inventory` عبر **PostgreSQL `LISTEN/NOTIFY`** (مع دعم `?once=1`).
  - إضافة قفل اختبارات عابر للعمليات (`pg_advisory_lock`) واختبارات تكامل شاملة ضد PostgreSQL 16 في `crates/pos-server/tests/api_phase4.rs`.
- **أين توقفنا:**
  - جاهزية المرحلة 4 (`v0.1.0-alpha.4`) ومزامنتها مع GitHub Actions.
- **الخطوة القادمة (المرحلة 5 — `v0.1.0-alpha.5`):**
  - محرك المبيعات الكامل (`POST/GET/PUT/DELETE /api/v1/sales`) مع **Idempotency** (`sale_idempotency_keys`)، خصم المخزون الذري مع سياسة منع السالب، الفواتير المحجوزة وتعديلها، العكس والحذف، `unit_cost`، نظام الولاء (`/api/v1/loyalty/*`)، وطابور المهام الخلفية `job_queue` عبر `FOR UPDATE SKIP LOCKED`.

### المرحلة 3 — `v0.1.0-alpha.3` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.3

### المرحلة 2 — `v0.1.0-alpha.2` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.2

### المرحلة 1 — `v0.1.0-alpha.1` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.1
