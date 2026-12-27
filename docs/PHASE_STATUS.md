# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `alpha`
- **الإصدار الحالي:** `0.1.0-alpha.1`
- **المرحلة المكتملة:** المرحلة 1 من 10 — التأسيس واستخراج الهوية البصرية وتهيئة CI/CD

---

## سجل المراحل

### المرحلة 1 — `v0.1.0-alpha.1` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد المزامنة والتحقق على GitHub Actions
- **ما تم تنفيذه:**
  - إنشاء مجلد المشروع المستقل `c:\xampp\htdocs\pos-rust`.
  - استخراج وتوثيق الهوية البصرية الكاملة في `docs/VISUAL_IDENTITY.md` ونسخ ملفات CSS الأصلية حرفياً.
  - توليد أيقونات 32-bit RGBA PNG صالحة لـ Tauri 2 مع `icon.ico`.
  - تأسيس Cargo Workspace يضم: `pos-core`, `pos-db`, `pos-server`, `pos-runtime`, `pos-cli`, `src-tauri`.
  - تأسيس واجهة `frontend/` (React 19 + TypeScript + Vite) بالهوية البصرية المستخرجة وجسر Tauri 2 / Web.
  - إضافة فحص توحيد الإصدار `scripts/check-version.mjs` وخطّي GitHub Actions (`ci.yml` و `release.yml`).
- **أين توقفنا:**
  - انتهاء المرحلة 1 بالكامل عند الإصدار `v0.1.0-alpha.1` (البنية التحتية جاهزة ومتزامنة مع GitHub).
- **الخطوة القادمة (المرحلة 2 — `v0.1.0-alpha.2`):**
  - تحويل مخطط قاعدة البيانات بالكامل من MySQL/MariaDB إلى **PostgreSQL** (`migrations/`: الجداول الـ 30 + الفهارس + `pg_trgm` + Triggers تتبع الكتالوج + عزل الفروع + RBAC seeds).
  - تطوير `pos-db` (الترحيلات بـ `pg_advisory_lock` + أدوار `pos_app` و `pos_migration`) وأوامر `pos-cli` (`migrate`, `seed`, `verify-db`).
