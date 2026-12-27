# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-beta.1
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `beta`
- **الإصدار الحالي:** `0.1.0-beta.1`
- **المرحلة المكتملة:** المرحلة 9 من 10 — **إطلاق مسار Beta** (مثبّت Inno Setup 6 الشامل بدون متطلبات مسبقة، PostgreSQL 16.9 مدمج ومضغوط، اختبارات E2E شاملة، وتحصين تشغيل Windows)

---

## سجل المراحل

### المرحلة 9 — `v0.1.0-beta.1` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد التحقق والنشر على GitHub Actions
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
