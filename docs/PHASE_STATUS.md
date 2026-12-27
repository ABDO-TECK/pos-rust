# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.2
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `alpha`
- **الإصدار الحالي:** `0.1.0-alpha.2`
- **المرحلة المكتملة:** المرحلة 2 من 10 — مخطط PostgreSQL الكامل والترحيلات وطبقة `pos-db` وأداة `pos-cli`

---

## سجل المراحل

### المرحلة 2 — `v0.1.0-alpha.2` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد التحقق والنشر على GitHub Actions
- **ما تم تنفيذه:**
  - رفع الإصدار إلى `0.1.0-alpha.2` عبر جميع الملفات الخمسة.
  - تحويل مخطط قاعدة البيانات بالكامل إلى **PostgreSQL 16** داخل `migrations/`:
    - `20260101000001_initial_schema.sql`: تفعيل `pg_trgm` وإنشاء الجداول الـ 29 كاملةً مع مفاتيح أجنبية مركبة لعزل الفروع (`branch_id`) وفهارس البحث العربي (`GIN gin_trgm_ops`).
    - `20260101000002_triggers_and_notify.sql`: Triggers تحديث `updated_at`، تتبع تغييرات الكتالوج (`trg_products_catalog_{insert,update,delete}`)، إشعارات `LISTEN/NOTIFY` للمخزون (`pos_inventory_events`)، والمنظور التشخيصي `product_catalog_trigger_metadata`.
    - `20260101000003_seed_defaults_and_rbac.sql`: الفرع الرئيسي، الإعدادات الافتراضية، وجميع صلاحيات RBAC (54 صلاحية) مع توزيع الأدوار (`admin`, `cashier`, `manager`) بدون بذور مستخدمين.
  - توسيع `crates/pos-core` بوحدتي `permissions.rs` و `password.rs` (**Argon2id** + التحقق من قوة كلمة المرور + توليد كلمة مرور مؤقتة عشوائية `Pos-<32hex>`).
  - تنفيذ وحدات `crates/pos-db`: `migrate.rs` (`pg_advisory_lock`)، `seed.rs`، `admin.rs` (`ensure_initial_admin` و `reset_password_by_email` مع إبطال التوكنات وسجل تدقيق إلزامي)، `verify.rs`، `roles.rs` (دور `pos_app` محدود الصلاحيات)، واختبارات التكامل الحقيقية `tests/postgres_integration.rs`.
  - ترقية `crates/pos-cli` لدعم جميع الأوامر الـ 7: `version`, `status`, `migrate`, `seed`, `initialize-admin`, `reset-password`, `verify-db`.
- **أين توقفنا:**
  - جاهزية المرحلة 2 (`v0.1.0-alpha.2`) ومزامنتها مع GitHub Actions.
- **الخطوة القادمة (المرحلة 3 — `v0.1.0-alpha.3`):**
  - بناء نواة خادم **Axum** وطبقة الأمان كاملة: تسجيل الدخول/الخروج، توكنات SHA-256 + تدوير Refresh Tokens واكتشاف إعادة الاستخدام، CSRF HMAC، CORS، Rate Limiting، `PermissionMiddleware` (RBAC)، عزل الفروع، وإدارة المستخدمين والفروع والإعدادات و`audit_logs`.

### المرحلة 1 — `v0.1.0-alpha.1` (مكتملة)
- **الحالة:** ✅ مكتملة ومتزامنة ومُتحقّق منها على GitHub Actions
- **الإصدار:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.1
- **نتائج التحقق:** CI (`52148253152` و `52150436955`) ✅، Release (`52148258775`) ✅، مثبّت Windows x64 NSIS (`3.43 MB`) + `pos-cli.exe` (`3.77 MB`) + `SHA256SUMS.txt`.
