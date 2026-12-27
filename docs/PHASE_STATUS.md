# حالة تقدم مراحل التحول (Phase Status)

- **المستودع العام على GitHub:** https://github.com/ABDO-TECK/pos-rust
- **الإصدار المنشور حالياً:** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.8
- **المسار المحلي:** `c:\xampp\htdocs\pos-rust`
- **القناة الحالية:** `alpha`
- **الإصدار الحالي:** `0.1.0-alpha.8`
- **المرحلة المكتملة:** المرحلة 8 من 10 — **اكتمال مسار Alpha 100%** (غلاف Tauri 2، PostgreSQL المدمج/الخارجي، Splash & Recovery، LAN HTTPS + Firewall، توقيع QZ Tray، النسخ الاحتياطي وإعادة الضبط، التحديثات والقياسات، `pos-cli serve`، وDocker)

---

## سجل المراحل

### المرحلة 8 — `v0.1.0-alpha.8` (الحالية)
- **الحالة:** ✅ تم الإعداد المحلي — قيد التحقق والنشر على GitHub Actions
- **ما تم تنفيذه:**
  - رفع الإصدار إلى `0.1.0-alpha.8` عبر جميع الملفات الخمسة.
  - إضافة محرك النسخ الاحتياطي والاستعادة SQL الخالص وإعادة ضبط المصنع في `crates/pos-db/src/backup.rs`.
  - بناء وحدات `pos-runtime`: إدارة `PostgreSQL` المحمول/الخارجي (`postgres.rs`)، شهادات `LAN TLS` عبر `rcgen`/`rustls` (`tls.rs`)، قواعد جدار حماية Windows (`firewall.rs`)، توقيع `QZ Tray` بـ RSA-2048/SHA-512 (`qz_signing.rs`)، إدارة النسخ الاحتياطي والاستعادة (`backup.rs`)، ومحرك فحص التحديثات و`SemVer` و`SHA-256` (`updater.rs`).
  - إضافة مسارات `/api/v1/backup` و`/api/v1/qz/{cert,sign}` و`/api/v1/updates/*` و`/api/v1/telemetry/updates` و`/api/v1/admin/fleet/*` و`/api/v1/admin/updates/recovery/*` في `pos-server` مع خدمة `LanHttpsServer` وتقديم SPA ثابت.
  - إكمال غلاف Tauri 2 (`src-tauri/src/lib.rs`) مع شاشات `splash.html` و`recovery.html` المطابقة للمرجع البصري `docs/VISUAL_IDENTITY.md` §9–10 وتوصيل جسر `bridge.ts` و`NetworkAccessSection.tsx`.
  - إضافة أمر `pos-cli serve` وملفات النشر عبر Docker (`Dockerfile`، `docker-compose.yml`، `.dockerignore`).
  - إضافة اختبارات تكامل شاملة في `crates/pos-server/tests/api_phase8.rs`.
- **الخطوة القادمة (المرحلة 9 — `v0.1.0-beta.1`):**
  - الدخول في مسار **Beta**: اختبارات E2E شاملة لجميع الميزات (البيع، الأوفلاين، الطباعة، LAN، النسخ الاحتياطي والاستعادة، الترقية، الأداء) وإضافة أي مميزات جديدة مطلوبة قبل الإطلاق المستقر `v1.0.0`.

### المراحل المكتملة سابقاً
- **المرحلة 7 (`v0.1.0-alpha.7`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.7
- **المرحلة 6 (`v0.1.0-alpha.6`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.6
- **المرحلة 5 (`v0.1.0-alpha.5`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.5
- **المرحلة 4 (`v0.1.0-alpha.4`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.4
- **المرحلة 3 (`v0.1.0-alpha.3`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.3
- **المرحلة 2 (`v0.1.0-alpha.2`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.2
- **المرحلة 1 (`v0.1.0-alpha.1`):** https://github.com/ABDO-TECK/pos-rust/releases/tag/v0.1.0-alpha.1
