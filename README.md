# POS Desktop — Rust + PostgreSQL + Tauri 2

نظام نقاط بيع (POS) عربي كامل لسطح مكتب Windows يعمل بدون إنترنت (Offline-First)، أُعيد بناؤه باستخدام **Rust** و **Axum** و **Tauri 2** و **PostgreSQL** مع الحفاظ التام على نفس الهوية البصرية لنظام [ABDO-TECK/pos-desktop](https://github.com/ABDO-TECK/pos-desktop).

> **الحالة الحالية:** الإصدار `0.1.0-alpha.8` — **المرحلة 8 من 10 (اكتمال مسار Alpha بالكامل!)** (غلاف سطح المكتب Tauri 2، إدارة PostgreSQL المدمج/الخارجي، شاشات Splash وRecovery بالهوية البصرية الأصلية، خدمة LAN HTTPS عبر `rustls`/`rcgen` وجدار حماية Windows، توقيع شهادات QZ Tray بـ RSA-2048/SHA-512، النسخ الاحتياطي والاستعادة الذرّية، إعادة ضبط المصنع، التحديثات والقياسات عن بُعد، `pos-cli serve`، وملفات `Dockerfile` + `docker-compose.yml`).

---

## المعمارية المستهدفة

- **`crates/pos-core`**: النماذج، رموز الأخطاء (`ERR_*`)، غلاف الاستجابة الموحّد `ApiResponse<T>`، الحسابات المالية الدقيقة عبر `rust_decimal`، واكتشاف قناة الإصدار (`alpha` / `beta` / `stable`).
- **`crates/pos-db`**: طبقة قاعدة بيانات **PostgreSQL** باستخدام `sqlx` (مع دعم الترحيلات الآمنة، أقفال استشارية، وعزل الفروع).
- **`crates/pos-server`**: خادم **Axum** عالي الأداء (REST API `/api/v1/*`، فحوصات الصحة `/api/v1/health`، وبث المخزون اللحظي في المراحل القادمة).
- **`crates/pos-runtime`**: إدارة مسارات التشغيل (`%APPDATA%\POS System` و `%PROGRAMDATA%\POS System`) وأوضاع تشغيل PostgreSQL (مدمج محمول أو خارجي عبر `DATABASE_URL`).
- **`crates/pos-cli`**: أداة سطر أوامر للإدارة (`version`, `status`, `migrate`, `seed`, `initialize-admin`, `reset-password`, `verify-db`, `process-jobs`).
- **`src-tauri/`**: غلاف سطح المكتب **Tauri 2** (Windows NSIS installer)، يطلق خادم Axum داخلياً ويعرض جسر IPC آمناً للواجهة.
- **`frontend/`**: واجهة **React 19 + TypeScript + Vite** مبنية على نفس ملفات CSS والهوية البصرية المستخرجة بالكامل.

---

## المراجع والوثائق

- [مرجع الهوية البصرية الكامل (`docs/VISUAL_IDENTITY.md`)](docs/VISUAL_IDENTITY.md)
- [خارطة طريق التحول الكاملة (`docs/MIGRATION_ROADMAP.md`)](docs/MIGRATION_ROADMAP.md)
- [حالة التقدم الحالية (`docs/PHASE_STATUS.md`)](docs/PHASE_STATUS.md)

---

## سياسة الإصدارات (Release Channels)

1. **Alpha (`v0.1.0-alpha.x`)**: بناء وتغطية كامل مميزات النظام القديم بلغة Rust و PostgreSQL.
2. **Beta (`v0.1.0-beta.x`)**: اختبار شامل لكل المميزات وإضافة تحسينات أو مميزات جديدة.
3. **Stable (`v1.0.0`)**: الإصدار النهائي المستقر بعد المراجعة الأمنية والأداء.

تتم جميع عمليات البناء والاختبار وحزم مثبّت Windows x64 NSIS تلقائياً عبر **GitHub Actions**، مع تزامن دائم بين النسخة المحلية والمستودع العام [`ABDO-TECK/pos-rust`](https://github.com/ABDO-TECK/pos-rust).

---

## التحقق المحلي السريع

```powershell
npm ci
npm --prefix frontend ci
npm run check:version
npm run frontend:typecheck
npm run frontend:build
```

ملاحظة: اختبارات Rust و Clippy و PostgreSQL 16 وبناء مثبّت Windows تُنفَّذ بالكامل على GitHub Actions (`.github/workflows/ci.yml` و `.github/workflows/release.yml`).
