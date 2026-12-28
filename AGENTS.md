# AGENTS.md — الدستور الهندسي الملزم لمشروع POS Desktop (`pos-rust`)

> **تنبيه ملزم لجميع نماذج الذكاء الاصطناعي والمطورين (Antigravity، Claude Code، Codex، Cursor، وغيرها):**
> هذا الملف هو **القانون الأعلى والملزم** داخل مستودع `ABDO-TECK/pos-rust`. يُحظر تجاوز أي مادة من مواده الثماني عند أي تعديل أو إضافة ميزة أو إصلاح مشكلة أو إصدار جديد.
> للتفاصيل المرجعية الكاملة راجع [docs/ENGINEERING_CONSTITUTION.md](docs/ENGINEERING_CONSTITUTION.md).

---

## المادة 1 — دورة العمل عبر GitHub Issues أولاً (Issue-First Lifecycle)
1. **قبل تعديل أي ملف:** يجب فتح **GitHub Issue** في `ABDO-TECK/pos-rust` باستخدام القوالب في `.github/ISSUE_TEMPLATE/` وتحديد:
   - نطاق التغيير ومعايير القبول (Acceptance Criteria).
   - الأثر الأمني وخطة فحص الثغرات (Security Impact).
   - خطة اختبارات الضغط والتحمل والتزامن (Stress Test Plan).
2. **أثناء التنفيذ:** ربط الـ commits بـ `Refs #<num>` وتوثيق التقدم أو أي قرارات معمارية بتعليق على الـ Issue.
3. **عند الإغلاق:** يُمنع إغلاق أي Issue إلا **بعد** نجاح جميع فحوصات GitHub Actions (100% Green) وإرفاق تعليق يحتوي على: الـ commit SHA، رابط تشغيل CI الناجح، ونتائج اختبارات الأمان والضغط.

## المادة 2 — صحة الكود والعمارة النظيفة (Code Correctness & Architecture)
- **المشروع النشط فقط:** `c:\xampp\htdocs\pos-rust`.
- **المرجع الأصلي (للقراءة فقط — ممنوع تعديله إطلاقاً):** `c:\xampp\htdocs\pos`.
- **حدود الحزم الستة (Clean Boundaries):**
  - `crates/pos-core`: النماذج، الصلاحيات، التشفير، الأخطاء، الإصدار/القناة.
  - `crates/pos-db`: طبقة PostgreSQL 16 (SQLx)، الترحيلات، Seeds، `job_queue`، النسخ الاحتياطي SQL.
  - `crates/pos-server`: خادم Axum، Middleware الأمان، المسارات، SSE، PDF العربي، `LanHttpsServer`.
  - `crates/pos-runtime`: PostgreSQL المحمول، TLS/Firewall، توقيع QZ، النسخ/الاستعادة الذرية، التحديثات.
  - `crates/pos-cli`: أداة CLI (`version`, `status`, `migrate`, `seed`, `verify-db`, `process-jobs`).
  - `src-tauri`: غلاف سطح المكتب Tauri 2 وجسر IPC.
  - `frontend`: واجهة React 19 + TypeScript 5.9 (strict) + Vite + IndexedDB Offline-First.
- **بوابات الجودة الإلزامية:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
  - `npm run check:version` (تطابق الإصدار في الملفات الخمسة: `VERSION`, `package.json`, `frontend/package.json`, `Cargo.toml`, `src-tauri/tauri.conf.json`)
  - `npm run frontend:typecheck` و`npm run frontend:build`
- **ممنوعات:** `unwrap()`/`expect()` غير المبرر في كود الإنتاج، استعلامات SQL مركّبة نصياً (`format!`)، `any` في TypeScript، تعديل غير ذي صلة بكود مستقر.

## المادة 3 — اختبارات الأمان وكشف الثغرات الإلزامية (Security Gate)
مع كل ميزة أو إصلاح مشكلة، يجب:
1. مراجعة التغيير ضد **OWASP Top 10** و**CWE Top 25** (المصادقة، تدوير التوكنات، CSRF HMAC، RBAC، عزل الفروع/IDOR، SQLi، XSS/CSP، Path Traversal، سلامة النسخ الاحتياطي، تسريب المعلومات).
2. اجتياز فحص سلسلة التوريد:
   - `cargo audit` (الاستثناءات الموثّقة فقط في `deny.toml`)
   - `cargo deny check advisories sources`
   - `npm --prefix frontend audit --audit-level=high`
3. إضافة/تحديث اختبارات أمان تنفيذية في `crates/pos-server/tests/security_*.rs` تثبت رفض متجهات الهجوم (401/403/400/422 دون 500 أو تسريب داخلي).

## المادة 4 — اختبارات الضغط والتحمل والتزامن (Stress & Resilience Gate)
مع كل ميزة أو إصلاح مشكلة، يجب:
1. إضافة/تحديث اختبارات ضغط وتزامن في `crates/pos-server/tests/stress_*.rs` باستخدام `tokio::sync::Barrier` و`tokio::task::JoinSet` (ومع الحفاظ على القفل المشترك `SELECT pg_advisory_lock(7419204999)`).
2. إثبات:
   - عدم حدوث مخزون سالب أو بيع مزدوج (Double-Spend) تحت التزامن.
   - سلامة `idempotency_key` تحت عاصفة الطلبات المتكررة المتزامنة.
   - صفر أخطاء `5xx` وتماسك تجمع اتصالات PostgreSQL وزمن استجابة محدود.
3. اختبار الميزات الحرجة في الواجهة (البيع أوفلاين، المزامنة، البحث) ضد الأحجام الكبيرة والإدخالات الحدّية.

## المادة 5 — ثنائية ملفات الإصدار (Binary Delta + Full Setup)
- **البقاء في مسار Beta (`v0.1.0-beta.x`)** ولا يُنتقل إلى `v1.0.0` (`stable`) إلا بطلب صريح من المستخدم.
- **كل إصدار منشور يجب أن يحتوي معاً على:**
  1. `POS-Desktop-Setup-<ver>-x64.exe` — المثبّت الكامل الشامل (Inno Setup 6 + PostgreSQL 16.9 مقلّص + VC++ + WebView2) للمستخدمين الجدد.
  2. `POS-Desktop-Delta-<prev>-to-<ver>-x64.xdelta` — تحديث ثنائي تفاضلي (`xdelta3` VCDIFF) مبني على حزمة `tar` حتمية ومُتحقق منه ذهاباً وإياباً بـ `SHA-256` قبل النشر.
  3. `POS-Desktop-AppPayload-<ver>-x64.tar.zst` — الحزمة المضغوطة لطبقة التطبيق لاستخدامها كمرجع للتحديثات التفاضلية القادمة.
  4. `update-manifest.json` — بيان التحديث الرسمي شامل الأحجام والبصمات ونسبة التوفير و`runtime_postgres_sha256`.
  5. `pos-cli.exe` و`SHA256SUMS.txt` شاملين جميع الملفات.

## المادة 6 — مصفوفة تفعيل المهارات الإلزامية (Mandatory Skills Matrix)
قبل البدء بأي عمل في نطاق معين، اقرأ `SKILL.md` الخاص بالمهارة المطابقة:

| نطاق العمل | المهارة الواجب تفعيلها |
|---|---|
| الأمان، الثغرات، التوكنات، RBAC، التبعيات | [security-vulnerability-audit](.agents/skills/security-vulnerability-audit/SKILL.md) |
| اختبارات الضغط، التزامن، الأداء، التحمل | [stress-and-resilience-testing](.agents/skills/stress-and-resilience-testing/SKILL.md) |
| Rust، Axum، SQLx، PostgreSQL 16، Tauri 2، Windows Runtime | [rust-axum-tauri-postgres](.agents/skills/rust-axum-tauri-postgres/SKILL.md) |
| React 19، TypeScript Strict، Zustand، IndexedDB، المزامنة | [react-typescript-strict](.agents/skills/react-typescript-strict/SKILL.md) |
| الهوية البصرية، UI/UX، RTL عربي، الطباعة الحرارية 80mm/A4 | [pos-ui-ux-design](.agents/skills/pos-ui-ux-design/SKILL.md) |
| إدارة GitHub Issues، الإصدارات، Binary Delta، التحقق والتقارير | [github-issue-and-release-flow](.agents/skills/github-issue-and-release-flow/SKILL.md) |

## المادة 7 — التزامن والأدوات والتقارير العربية
1. الحفاظ على **تزامن 100%** بين المستودع المحلي وGitHub (`HEAD === origin/main`، إضافة إلى تطابق الـ tag عند الإصدارات).
2. **فصل أوامر `git` عن `gh.cmd` دائماً** (لا تدمجهما في أمر واحد).
3. جميع اختبارات Rust وPostgreSQL 16 وبناء مثبّت Inno Setup وتوليد Binary Delta تتم عبر **GitHub Actions** (لا يُفترض توفر `rustc`/`cargo`/`psql`/`iscc` محلياً).
4. **صيغة التقرير النهائي بالعربية دائماً:** أقسام منظمة (**ما تم تنفيذه**، **أين توقفنا حالياً**، **الخطوة القادمة**) مع روابط `file:///` قابلة للنقر بشرطة مائلة أمامية (`/`).

## المادة 8 — قانون عدم الكسر وحماية الوظائف القائمة (Zero-Regression Guarantee)
1. **ممنوع الكسر (No Regression):** أي ميزة جديدة أو إصلاح مشكلة أو إعادة هيكلة **يجب ألا تكسر** أي وظيفة كانت تعمل سابقاً، بما في ذلك عقود API، نماذج الواجهة، المصادقة وCSRF، النسخ الاحتياطي والاستعادة، وسلوك سطح المكتب أو شبكة LAN.
2. **التدقيق الأفقي للأشقاء (Sibling Audit):** عند اكتشاف خلل في التحقق من البيانات أو التحويل (serialization/deserialization) أو عقد API أو مسار في صفحة واحدة، يجب فحص **جميع** المسارات والنماذج الشقيقة في النظام وإصلاح الأنماط المشابهة في نفس الـ Issue.
3. **بوابة الانحدار الإلزامية:** قبل إغلاق أي Issue أو نشر أي إصدار، يجب تنفيذ جميع حزم الاختبارات كاملة (`cargo test --workspace`، `npm run frontend:typecheck`، `npm run frontend:build`، إضافةً إلى اختبارات E2E والأمان والضغط).
4. **استقرار السلوك الموثّق:** لا يُغيَّر سلوك مستقر أو عقد JSON قائم دون تحديث المتصلين به وإضافة اختبار انحدار يثبت عمل القديم والجديد معاً.
