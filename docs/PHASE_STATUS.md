# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-beta.6
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `beta`
- **الإصدار الحالي:** `0.1.0-beta.6`
- **المرحلة المكتملة:** المرحلة 9 — مسار **Beta** (`v0.1.0-beta.6`: إصلاح خطأ `Product ID 1 not found` بعد استعادة النسخ القديمة وعلى الهاتف/LAN عبر `catalog_epoch` ومولّد UUID v4 آمن، الفصل الكامل بين صفحتي المنتجات والمخزون، طباعة كشوف حسابات العملاء والموردين مباشرة عبر محرك Rust المدمج، إزالة تحذيرات `401` عند بدء التشغيل، إعادة بناء صفحة الفروع، إضافة App Zoom، تعميم Pagination وتوحيد استجابة الخادم، وإصلاح تداخل بطاقات المنتجات والتكيّف مع Zoom)

---

## سجل المراحل

### المرحلة 9 (تحديث `v0.1.0-beta.6` — الحالية)
- **المشكلة (Issue #6):** ظهور `Product ID 1 not found` عند بيع منتجات مستوردة من نسخة MySQL قديمة أو أي منتج من الهاتف/LAN، تشابه وتكرار الوظائف بين صفحتي المنتجات والمخزون، فشل طباعة كشف حساب المورد والعميل، تحذيرات `401` على `/api/sse/inventory` و`/api/v1/settings` عند بدء التشغيل، عطب واجهة الفروع، غياب Zoom عبر `Ctrl + +`، نقص الـ Pagination في عدة أقسام، وخروج السعر خارج حدود بطاقات المنتجات في POS والموردين.
- **ما تم تنفيذه:**
  - **إصلاح المبيعات والمزامنة بعد الاستعادة وعلى LAN:** تدوير `settings.catalog_epoch` عند استعادة MySQL القديمة أو PostgreSQL أو إعادة ضبط المصنع، والتحقق منه في `/api/v1/products/sync` لإجبار الأجهزة على جلب لقطة كاملة، تطبيع `branch_id` في `legacy_mysql_restore.rs` حتى لو كانت القيمة غائبة، إضافة تشخيص واضح و`missing_product_id` في `sales.rs`، إضافة `frontend/src/utils/uuid.ts`، تجديد `idempotency_key` عند أخطاء `400`/`422`، تصفية السلة والكاش عند الاستعادة و`resetAndSync`، وحماية `cartStore.ts`.
  - **الفصل الكامل بين `المنتجات` و`المخزون`:** تحويل `Products.tsx`/`ProductsTab.tsx` لإدارة الكتالوج والأسعار وتكلفة الشراء وهوامش الربح والباركودات والمقاسات وطباعة الملصقات ونوع الوحدة فقط مع رابط سريع للمخزون، بينما تبقى الكميات وحدود التنبيه والنواقص والتقييم والتعديلات حصراً في `Inventory.tsx`.
  - **طباعة كشف حساب العملاء والموردين عبر محرك Rust المدمج:** إضافة `renderLedgerStatementToMono1` و`printLedgerStatement` (`Canvas2D -> printBitmap`) بدقة A4 واضحة للغة العربية RTL، وزر مستقل لتصدير PDF، وإصلاح عرض الأخطاء النصية في `useQZPrinter.ts` واستبدال `alert()` بـ `toast.error()`.
  - **إزالة تحذيرات `401` عند بدء التشغيل:** ربط `SettingsLoader` و`SSELoader` و`OfflineSyncManager` بـ `_hasHydrated && !sessionRefreshRequired`، ومنع فتح `EventSource` غير المصادق عليه على سطح المكتب قبل توفر `Bearer` token.
  - **إعادة بناء صفحة الفروع (`Branches.tsx` + `Branches.module.css`):** ترقية `GET /api/v1/branches` لدعم البحث والحالة و`summary` و`users_count`/`products_count` و`pagination`، وبناء واجهة عربية كاملة بمودال حديث وشارات الحالة وتبديل التفعيل.
  - **إضافة App Zoom:** أمر Tauri `set_window_zoom` مع `zoomStore.ts` و`useAppZoom.ts` (`Ctrl`+`+`/`-`/`0` و`Ctrl`+Wheel وأزرار في الشريط الجانبي) وحفظ النسبة مع بديل CSS للويب.
  - **تعميم Pagination وتوحيد استجابة الخادم:** توحيد حقول `pages`/`last_page`/`limit`/`per_page` في جميع مسارات القوائم الخلفية، وإضافة `Pagination` إلى `Users`، `ExpenseLogTab`، `ExpenseCategoriesTab`، `Branches`، شبكة `POS`، شبكة `ReceiveGoods`، `CustomerLedgerTable`، و`SupplierLedgerTable`.
  - **إصلاح تداخل بطاقات المنتجات والتكيّف مع Zoom:** تحديث `.product-grid` و`.product-card` المشتركة في `layout.css` و`Pos.module.css` و`Suppliers.module.css` و`PosHelpers.tsx` و`ReceiveGoodsProductCard.tsx` لمنع خروج الأسعار أو الشارات خارج البطاقة.
  - **الاختبارات:** إضافة `legacy_mysql_restore_resets_catalog_epoch_and_allows_desktop_and_lan_sales` في `e2e_beta.rs`، و`security_branches_rbac_and_forged_catalog_epoch_checkpoint` في `security_baseline.rs`، و`stress_concurrent_sales_on_restored_legacy_products` في `stress_baseline.rs`.

### المرحلة 9 (تحديث `v0.1.0-beta.5`)
- **المشكلة (Issue #5):** عطب ألوان وتصميم شريط المخزون المنخفض وتراكم 50+ منتج بدون Pagination، تحذيرات `422` في `/api/v1/products/sync` و`401` في `/api/v1/refresh`، فقدان الجلسة عند إغلاق التطبيق، عدم عمل الطباعة لاعتمادها على QZ Tray الخارجي، غياب اختبار وتطبيق فعلي لتحديثات Binary Delta ورفع ملف تحديث محلي، ووجود تفاصيل تطويرية على شاشة الإقلاع وداخل الإعدادات.
- **ما تم تنفيذه:**
  - **إعادة تصميم إدارة المخزون + Pagination حقيقي:** تحديث `crates/pos-server/src/routes/inventory.rs` لإضافة تصفية الحالة (`all`/`low`/`low_only`/`out`/`healthy`) والترتيب وحساب `summary` على مستوى الفرع بالكامل، وإعادة بناء `Inventory.tsx` و`Inventory.module.css` بشريط تنبيه مدمج متوافق مع الوضع الداكن والفاتح وتبويبات تصفية وPagination ومودال تعديل يدعم `set`/`add`/`subtract`.
  - **تثبيت الجلسة وسر الخادم (`crates/pos-runtime/src/session_store.rs`):** حفظ `server_secret` و`desktop_session` مشفّرين (Win32 DPAPI على Windows وHMAC+stream cipher بوضع `0o600` على Linux)، مع الحفاظ على الجلسة عند إغلاق التطبيق ومسحها عند تسجيل الخروج أو استعادة نسخة أو تغيير كلمة المرور أو إعادة ضبط المصنع.
  - **إزالة تحذيرَي `422` و`401`:** تثبيت HMAC للـ checkpoints عبر إعادة التشغيل، معالجة آمنة لما بعد الاستعادة (`after_seq > current_version`) بإعادة لقطة نظيفة `200 OK`، ترحيل لمرة واحدة في `productStore.ts`، وحراسة `axios.ts` و`authStore.ts` من إرسال طلبات `refresh` فارغة.
  - **محرك طباعة Rust مدمج بالكامل (`crates/pos-runtime/src/printer.rs` + `crates/pos-server/src/routes/printers.rs`):** Win32 Spooler (GDI + RAW ESC/POS) وفتح درج النقدية وطباعة صفحة اختبار واكتشاف الطابعات، محرك رسم Canvas2D عربي RTL وCODE128B (`printRenderer.ts`)، ربط كل شاشات الطباعة به بدون QZ Tray، وتبويب **الطابعات والطباعة** في الإعدادات.
  - **محرك Binary Delta حقيقي + رفع ملف تحديث محلي (`crates/pos-runtime/src/delta_updater.rs`):** حزم `.tar` حتمي مطابق بت-ببت مع `scripts/pack-app-payload.mjs`، فك `.tar.zst` عبر `ruzstd`، تطبيق `.xdelta` عبر `xdelta3.exe` المدمج، استبدال ذري مع Rollback تلقائي، أوامر `pick_update_file` / `apply_local_update_file` / `apply_online_update`، وأمر `pos-cli verify-delta` المُنفَّذ فعلياً في CI Release.
  - **تلميع الواجهة وشاشة الإقلاع:** إعادة تصميم `splash.html` وإزالة المصطلحات التطويرية من رسائل الإقلاع و`recovery.html` و`Settings.tsx` و`UpdateSection.tsx` و`SystemHealth.tsx` و`BackupSection.tsx`.

### المرحلة 9 (تحديث `v0.1.0-beta.4`)
- **المشكلة (Issue #4):** غياب نوافذ الحفظ والاختيار الأصلية للنسخ الاحتياطي والاستعادة، خطأ `syntax error at or near "20260101000001"` عند الاستعادة، ظهور `RETIRED` وتعذر معاينة انتقال القناة في مركز التحديثات، فراغ سجل الأخطاء والأحداث، فشل إضافة منتج جديد، الحاجة لتدقيق جميع عمليات CRUD، الحاجة لإضافة قانون عدم الكسر للدستور، ودعم استعادة ملفات SQL من النظام القديم MySQL (`pos_backup_2026-08-04 (1).sql`).
- **ما تم تنفيذه:**
  - **قانون عدم الكسر (المادة 8):** تحديث `AGENTS.md` و`docs/ENGINEERING_CONSTITUTION.md` وثلاث مهارات داخل `.agents/skills/` بإلزامية اختبارات الانحدار والتدقيق الأفقي للأشقاء.
  - **نوافذ Windows الأصلية (Save/Open Dialogs):** إضافة `tauri-plugin-dialog = "2"` وأوامر `save_backup_dialog` و`pick_backup_file` وربط `BackupSection.tsx` بها مع بقاء بديل المتصفح للويب.
  - **محرك النسخ الاحتياطي والاستعادة الشامل + مستورد MySQL القديم:** تحويل `create_backup_bytes` للتصدير SQL النقي المعاملاتي (`export_sql_backup`) بدلاً من `COPY ... FROM stdin;`، إضافة تشغيل `psql` بمهلة محدودة و`Stdio::null()` كبديل لنسخ `pg_dump` الخام، بناء `crates/pos-db/src/legacy_mysql_restore.rs` لاستيراد جداول النسخ القديمة بأمان مع تحويل الأنواع والـ JSON والتواريخ والـ FKs والـ sequences، وإضافة دعم التحقق من كلمات مرور PHP bcrypt (`$2y$`) مع الترقية التلقائية إلى Argon2id عند الدخول.
  - **مركز إدارة التحديثات (Admin Update Center):** إبقاء قناتي `stable` و`beta` نشطتين دائماً (إزالة `RETIRED`، إضافة `POST /api/v1/updates/transition/preview` و`transition/apply` و`apply` و`rollback` و`recovery/health-check` و`recovery/execute`).
  - **سجل الأخطاء والأحداث (`LogViewer`):** إضافة `error_log_middleware` لتسجيل أحداث بدء الخادم وأخطاء 4xx/5xx الحقيقية في `LogStore`، مواءمة حقل `created_at`، تمرير `Authorization: Bearer` في `clientLogger.ts`، وضبط عرض الجدول لمنع القص.
  - **إصلاح إضافة المنتجات والتدقيق الشامل للعمليات CRUD:** إضافة محللات JSON مرنة (`parse_opt_i64`, `parse_opt_i32`, `parse_opt_bool`) في `products`, `expenses` (شامل صيغة `datetime-local`), `users`, `branches`, `inventory` (`set|add|subtract`), `sales`, `purchases`, و`loyalty`، ودعم مسح الفئة (`category_id: null`).
  - **الاختبارات:** توسيع `e2e_beta.rs` و`security_baseline.rs` و`stress_baseline.rs` لتغطية استعادة MySQL القديمة وترقية bcrypt وCRUD النصي ومركز التحديثات وسجل الأخطاء والأمان والتزامن.

### المرحلة 9 (تحديث `v0.1.0-beta.3`)
- **المشكلة (Issue #3):** إعادة توجيه مستمرة لصفحة الدخول، خطأ `"رمز الحماية CSRF مفقود"`، تعطّل/رعشة شاشة تغيير كلمة المرور الإلزامي، غياب System Tray، وعدم تنظيف الخدمات بالكامل عند الإغلاق أو إزالة التثبيت.
- **ما تم تنفيذه:**
  - **مصادقة وCSRF لسطح المكتب Tauri:** تفعيل `X-XSRF-NONCE` + `X-XSRF-TOKEN` و`Authorization: Bearer` و`X-POS-REFRESH-TOKEN` **حصرياً** للأصل الموثوق `tauri.localhost` (مع بقاء المتصفحات/LAN محصورة بـ `HttpOnly` Cookies)، وحفظ التوكنات في ذاكرة عملية Rust فقط (`DesktopState`).
  - **إعادة بناء شاشة تغيير كلمة المرور الإلزامي:** شاشة صلبة كاملة بدون spinner خلفي أو رعشة، بأيقونات `lucide-react` وأزرار إظهار كلمة المرور وقائمة تحقق حيّة مطابقة للخادم، مع إيقاف `SSELoader` و`OfflineSyncManager` أثناء `force_password_change === 1`.
  - **استعادة System Tray وSingle Instance:** إضافة `tray-icon` و`tauri-plugin-single-instance` مع قائمة عربية (`فتح النظام` / `إغلاق النظام نهائياً`) وإخفاء النافذة للشريط عند الضغط على `X`.
  - **التنظيف الجراحي للخدمات:** إلغاء `worker_handle` و`server_handle` وإيقاف `LanHttpsServer` و`PgPool` و`postgres.exe` عند الخروج، وإيقاف الخدمات جراحياً في `installer/pos-desktop.iss` عند الترقية وإزالة التثبيت دون لمس أي خادم PostgreSQL آخر.
  - **اختبارات الأمان والضغط:** توسيع `security_baseline.rs` (أصول موثوقة vs مزيفة وتغيير كلمة المرور الإلزامي بدون Cookies) و`stress_baseline.rs` (انفجار 20 طلباً متزامناً بترويسات Tauri).

### المرحلة 9 (تحديث `v0.1.0-beta.2`)
- **الإصدار المنشور:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-beta.2
- **الحالة:** ✅ منشور (تم التحديث في `v0.1.0-beta.3`)
- **المشكلة (Issue #2):** تعليق `POS Desktop v0.1.0-beta.1` على شاشة البداية عند رسالة **"جاري تشغيل قاعدة البيانات PostgreSQL..."** في Windows.
- **ما تم تنفيذه:**
  - **إصلاح تعليق مقابض الأنابيب (`pg_ctl` Pipe Inheritance Deadlock)** في `crates/pos-runtime/src/postgres.rs`: استبدال `Command::output()` بـ `Stdio::null()` (وملف سجل `initdb.log` لـ `initdb`) مع `wait_child_with_timeout` لكل عملية (`initdb`, `pg_ctl status/start/stop`, `psql`).
  - **استرداد العمليات اليتيمة و`postmaster.pid` التالف:** إعادة استخدام الخادم المدمج الحي عبر منفذ `postmaster.pid` أو إيقافه بأمان قبل بدء خادم جديد.
  - **تحصين أمني:** إخفاء كلمات المرور في مقتطفات السجل (`[REDACTED]`)، التحقق الصارم من معرّفات PostgreSQL، والتحقق الصارم من جاهزية `pos_db`.
  - **إصلاح سباق الواجهة الرئيسية:** انتظار `api_base_url` في `frontend/src/runtime/bridge.ts` وحلّه كاحتياط داخل `frontend/src/api/axios.ts`، وإصلاح ملاحة `recovery.html` في `src-tauri/src/lib.rs`.
  - **اختبار ضغط فعلي على Windows:** إضافة `pos-cli smoke-embedded --cycles=3` وتشغيله عبر `scripts/smoke-embedded-postgres.ps1` مع مؤقت مراقبة `150s` (إقلاع بارد + استرداد عملية يتيمة + تنظيف `postmaster.pid` تالف + 3 دورات تشغيل/إيقاف متتالية).
  - **اعتماد الدستور الهندسي (Issue #1):** `AGENTS.md`, `CLAUDE.md`, `docs/ENGINEERING_CONSTITUTION.md`, قوالب Issues، 6 مهارات `.agents/skills/`, `deny.toml`, ترقية `react-router-dom` إلى `^7.18.8`, `security_baseline.rs`, `stress_baseline.rs`, وخط أنابيب **Binary Delta (`xdelta3`) + Full Setup**.

### المرحلة 9 (`v0.1.0-beta.1`)
- **الإصدار المنشور:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-beta.1
- **الحالة:** ✅ منشور (تم استبداله بإصلاح الإقلاع في `v0.1.0-beta.2`)
- **ما تم تنفيذه:**
  - رفع الإصدار إلى `0.1.0-beta.1` عبر جميع الملفات الخمسة وتحديث قناة `bridge.ts` واختبارات `pos-core`/`pos-server`.
  - تحسين حجم ملفات release في `Cargo.toml` (`opt-level = "s"`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`) وإزالة التبعيات غير المستخدمة من `pos-core`.
  - تحصين تشغيل Windows: منع نوافذ console السوداء (`CREATE_NO_WINDOW`) في `postgres.rs` و`firewall.rs` و`backup.rs`، تهيئة UTF-8 آمنة مع `--no-locale`، إزالة `postmaster.pid` التالف تلقائياً، اكتشاف `runtime\postgres\bin` من `{app}\bin\pos-cli.exe`، وتقديم واجهة React SPA عبر `LanHttpsServer`.
  - إصلاح `export_sql_backup` بإزالة `OVERRIDING SYSTEM VALUE` وترتيب التصدير حسب `parent_product_id NULLS FIRST, id ASC`.
  - إضافة حزمة اختبارات E2E كاملة في `crates/pos-server/tests/e2e_beta.rs` (المصادقة، الكتالوج والمزامنة، البيع والتكرار والولاء، المشتريات والمصروفات، PDF عربي، التقارير الخمسة، النسخ الاحتياطي والاستعادة الكاملة، إعادة ضبط المصنع، وخادم LAN HTTPS مع SPA).
  - إنشاء مثبّت **Inno Setup 6** الشامل (`installer/pos-desktop.iss`) وسكربتات التجهيز والاختبار (`scripts/prepare-windows-installer.ps1`, `scripts/smoke-embedded-postgres.ps1`, `scripts/verify-inno-installer.ps1`) ودليل التثبيت (`docs/INSTALLATION.md`).
  - تحديث `.github/workflows/release.yml` لبناء واختبار ونشر `POS-Desktop-Setup-0.1.0-beta.1-x64.exe` تلقائياً كـ **Pre-release (`beta`)**.
- **الخطوة القادمة:**
  - البقاء في مسار **Beta** واختبار المثبّت والتطبيق عملياً، وإصدار تحديثات `v0.1.0-beta.x` لأي ملاحظات أو مميزات جديدة حتى يؤكد المستخدم الانتقال إلى `v1.0.0` (`stable`).

### المراحل المكتملة سابقاً
- **المرحلة 8 (`v0.1.0-alpha.8` — اكتمال Alpha 100%):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.8
- **المرحلة 7 (`v0.1.0-alpha.7`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.7
- **المرحلة 6 (`v0.1.0-alpha.6`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.6
- **المرحلة 5 (`v0.1.0-alpha.5`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.5
- **المرحلة 4 (`v0.1.0-alpha.4`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.4
- **المرحلة 3 (`v0.1.0-alpha.3`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.3
- **المرحلة 2 (`v0.1.0-alpha.2`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.2
- **المرحلة 1 (`v0.1.0-alpha.1`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.1
