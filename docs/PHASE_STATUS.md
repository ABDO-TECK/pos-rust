# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.6
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `alpha`
- **الإصدار الحالي:** `0.1.0-alpha.6`
- **المرحلة المكتملة:** المرحلة 6 من 10 — العملاء والموردون والمشتريات المجمّعة وكشوف الحسابات والمصروفات والتقارير الخمسة وملفات PDF العربية وتشخيصات الصحة وسجلات الأخطاء

---

## سجل المراحل

### المرحلة 6 — `v0.1.0-alpha.6` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد التحقق والنشر على GitHub Actions
- **ما تم تنفيذه:**
  - رفع الإصدار إلى `0.1.0-alpha.6` عبر جميع الملفات الخمسة وتضمين خط `XB-Riyaz.ttf` ومكتبة `krilla 0.8`.
  - إضافة محرك توليد كشوف الحسابات PDF العربية (RTL) داخل Rust (`crates/pos-server/src/pdf.rs`) مع دعم الصفحات المتعددة والبطاقات الملخصة.
  - إضافة `LogStore` داخل الذاكرة في `state.rs` (بحد أقصى 500 سجل مع تنقيح الأسرار من الروابط).
  - تنفيذ مسارات العملاء (`routes/customers.rs`) والموردين (`routes/suppliers.rs`) بكشوف حسابات CTE محدودة بآخر 500 حركة والرصيد الافتتاحي وتوليد PDF.
  - تنفيذ مسارات المشتريات الفردية والمجمّعة (`routes/purchases.rs`) مع `replace_invoice_id` وتحديث المخزون والتكلفة وكشف حساب المورد وعكس الحذف.
  - تنفيذ مسارات المصروفات وفئاتها (`routes/expenses.rs`) والتقارير الخمسة (`routes/reports.rs`: `daily`, `monthly`, `products`, `summary`, `profit`).
  - تنفيذ مسارات تشخيص الصحة والمقاييس والاستعلامات البطيئة ومعلومات الشبكة وسجلات العميل والأخطاء (`routes/diagnostics.rs`).
  - إضافة اختبارات تكامل شاملة ضد PostgreSQL 16 في `crates/pos-server/tests/api_phase6.rs`.
- **أين توقفنا:**
  - جاهزية المرحلة 6 (`v0.1.0-alpha.6`) ومزامنتها مع GitHub Actions.
- **الخطوة القادمة (المرحلة 7 — `v0.1.0-alpha.7`):**
  - دمج واجهة React الـ 12 صفحة كاملة بنفس الهوية البصرية المستخرجة مع دعم العمل دون إنترنت (IndexedDB + Sync + Conflict Resolution) و SSE و ZXing والطباعة الحرارية وملصقات الباركود المحلية.

### المرحلة 5 — `v0.1.0-alpha.5` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.5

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
