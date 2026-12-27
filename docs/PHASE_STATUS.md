# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.3
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `alpha`
- **الإصدار الحالي:** `0.1.0-alpha.3`
- **المرحلة المكتملة:** المرحلة 3 من 10 — نواة خادم Axum والأمان و RBAC والوحدات الإدارية

---

## سجل المراحل

### المرحلة 3 — `v0.1.0-alpha.3` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد التحقق والنشر على GitHub Actions
- **ما تم تنفيذه:**
  - رفع الإصدار إلى `0.1.0-alpha.3` عبر جميع الملفات الخمسة.
  - إضافة وحدتي `audit.rs` (سجل تدقيق إلزامي مع إخفاء الحقول الحساسة `password/token/secret`) و `auth.rs` (توكنات SHA-256 غير شفافة، تدوير `refresh_tokens` بعائلة `family_id` واكتشاف إعادة الاستخدام، استعلامات RBAC) إلى `crates/pos-db`.
  - إعادة هيكلة `crates/pos-server` بشكل معياري: `state.rs`، `error.rs`، `middleware/{headers,rate_limit,csrf,auth}.rs`، و `routes/{auth,users,branches,settings,audit_logs}.rs`.
  - تطبيق كوكيز `HttpOnly` + دعم `Authorization: Bearer`، حاجز `force_password_change`، حماية **CSRF HMAC** (`X-XSRF-TOKEN`)، Rate Limiting، `X-Request-Id` / `Server-Timing`، وتفويض **RBAC** بكاش صلاحيات يُبطل تلقائياً عند التعديل.
  - إضافة اختبارات تكامل API شاملة ضد **PostgreSQL 16** في `crates/pos-server/tests/api_phase3.rs`.
- **أين توقفنا:**
  - جاهزية المرحلة 3 (`v0.1.0-alpha.3`) ومزامنتها مع GitHub Actions.
- **الخطوة القادمة (المرحلة 4 — `v0.1.0-alpha.4`):**
  - وحدات **المنتجات والأقسام والمخزون**: CRUD كامل (المقاسات `sizes[]`، الباركودات المتعددة وكرتونة الجملة، `price_history`، الحذف الناعم، بحث عربي عبر `pg_trgm`)، مزامنة الكتالوج `/api/v1/products/sync` بمؤشر HMAC، الجرد، والبث الحي `/api/sse/inventory` عبر PostgreSQL `LISTEN/NOTIFY`.

### المرحلة 2 — `v0.1.0-alpha.2` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.2
- **نتائج التحقق:** CI (`52152341663`) ✅ (1 د 52 ث)، Release (`52152346697`) ✅ (نشر تلقائي: مثبّت Windows x64 NSIS `3.43 MB` + `pos-cli.exe` `4.83 MB` + `SHA256SUMS.txt`).

### المرحلة 1 — `v0.1.0-alpha.1` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.1
