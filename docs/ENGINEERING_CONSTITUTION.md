# الدستور الهندسي الشامل — POS Desktop (`ABDO-TECK/pos-rust`)

> **الإصدار المرجعي:** سارٍ اعتباراً من `v0.1.0-beta.1` (مسار Beta)
> **النطاق:** ملزم لجميع المطورين ونماذج الذكاء الاصطناعي العاملة على `c:\xampp\htdocs\pos-rust`.
> **القاعدة العليا:** الجودة، الأمان، الصلابة تحت الضغط، القابلية للتحقق بالأدلة، والشفافية الكاملة في GitHub.

---

## الفهرس
1. [المواد الثماني الملزمة (The 8 Binding Laws)](#1-المواد-الثماني-الملزمة)
2. [كتالوج المهارات العالمية المعتمدة (Curated World-Class Skills)](#2-كتالوج-المهارات-العالمية-المعتمدة)
3. [نموذج التهديدات ومصفوفة الأمان (Threat Model & Security Matrix)](#3-نموذج-التهديدات-ومصفوفة-الأمان)
4. [مصفوفة اختبارات الضغط والتحمل (Stress & Resilience Matrix)](#4-مصفوفة-اختبارات-الضغط-والتحمل)
5. [مواصفة ثنائية ملفات الإصدار (Binary Delta + Full Setup)](#5-مواصفة-ثنائية-ملفات-الإصدار)
6. [قائمة التحقق الموحدة قبل إغلاق أي Issue](#6-قائمة-التحقق-الموحدة-قبل-إغلاق-أي-issue)

---

## 1. المواد الثماني الملزمة

### المادة الأولى — دورة العمل عبر GitHub Issues أولاً (Issue-First & Evidence-Closed Lifecycle)
- **الإجراء:** لا يبدأ أي تعديل برمجي أو معماري أو تصميمي أو أمني قبل فتح **GitHub Issue** باستخدام القوالب المعتمدة في `.github/ISSUE_TEMPLATE/`:
  - `feature.yml` للمميزات الجديدة أو التحسينات.
  - `bug_report.yml` لإصلاح المشاكل والأعطال.
  - `security_audit.yml` لمراجعات الأمان أو سد الثغرات.
- **محتوى الـ Issue الإلزامي:** الهدف، النطاق، الأثر الأمني وخطة اختبار الثغرات، خطة اختبار الضغط والتحمل، ومعايير القبول.
- **المتابعة والإغلاق:** تُربط الـ commits بـ `Refs #<id>`، ويُنشر تعليق ختامي يحتوي على SHA وروابط CI الخضراء ونتائج الأمان والضغط قبل تنفيذ `gh.cmd issue close <id>`.
- **معيار النجاح:** وجود Issue مفتوحة ومحدّثة ومغلقة بأدلة فعلية لكل تعديل في `git log`.

### المادة الثانية — صحة الكود والعمارة النظيفة (Code Correctness & Clean Architecture)
- احترام الفصل بين الحزم الستة (`pos-core`, `pos-db`, `pos-server`, `pos-runtime`, `pos-cli`, `src-tauri`) والواجهة الأمامية (`frontend`).
- عدم تعديل المشروع المرجعي `c:\xampp\htdocs\pos` إطلاقاً (قراءة فقط).
- جميع بوابات التحقق يجب أن تمر بدون تحذيرات:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
  - `npm run check:version`
  - `npm run frontend:typecheck`
  - `npm run frontend:build`

### المادة الثالثة — الأمان وكشف الثغرات الإلزامية (Mandatory Security Gate)
- مراجعة كل تغيير ضد **OWASP Top 10** و**CWE Top 25** وأمن سلسلة التوريد (Supply Chain).
- تشغيل وفحص:
  - `cargo audit` (مع حصر أي استثناء مبرر داخل `deny.toml` فقط)
  - `cargo deny check advisories sources`
  - `npm --prefix frontend audit --audit-level=high`
- إضافة اختبارات أمان تنفيذية في `crates/pos-server/tests/security_*.rs` تثبت رفض محاولات الاستغلال فعلياً ضد PostgreSQL 16.

### المادة الرابعة — الضغط والتحمل والتزامن الإلزامية (Stress, Concurrency & Resilience Gate)
- إضافة اختبارات ضغط وتزامن في `crates/pos-server/tests/stress_*.rs` تغطي كل ميزة جديدة أو إصلاح حساس.
- يجب أن تثبت الاختبارات:
  - سلامة العمليات المالية والمخزون تحت التزامن الحقيقي (`tokio::sync::Barrier` + `JoinSet`).
  - منع البيع المزدوج والمخزون السالب وتكرار الفواتير.
  - عدم حدوث أخطاء `5xx` أو `deadlock` أو تجمد في تجمع اتصالات SQLx.
  - الالتزام بميزانيات زمن الاستجابة.

### المادة الخامسة — ثنائية ملفات الإصدار (Dual Release Artifacts: Binary Delta + Full Setup)
- نبقى في قناة **`beta` (`v0.1.0-beta.x`)** حتى يطلب المستخدم صراحة الانتقال إلى `v1.0.0` (`stable`).
- كل إصدار منشور يرفق **معاً**:
  - المثبّت الكامل الشامل (`POS-Desktop-Setup-<ver>-x64.exe`) للمستخدمين الجدد.
  - التحديث التفاضلي الثنائي (`POS-Desktop-Delta-<prev>-to-<ver>-x64.xdelta`) للمستخدمين الحاليين مع تحقق ذهاباً وإياباً بـ `SHA-256`.
  - حزمة طبقة التطبيق (`POS-Desktop-AppPayload-<ver>-x64.tar.zst`) كمرجع حتمي للإصدار التالي.
  - بيان التحديث (`update-manifest.json`).
  - أداة السطر البرمجي (`pos-cli.exe`) وملف البصمات (`SHA256SUMS.txt`).

### المادة السادسة — تفعيل المهارات التخصصية المعتمدة
- قبل أي تعديل يُفعّل الوكيل `SKILL.md` الخاص بالمجال من `.agents/skills/`.

### المادة السابعة — التزامن والأدوات والتقارير العربية
- تزامن 100% (`HEAD === origin/main` + tag عند الإصدارات).
- فصل أوامر `git` عن `gh.cmd` دائماً.
- تنفيذ فحوصات Rust/PG16/Inno Setup/Binary Delta على **GitHub Actions**.
- تقارير عربية منظمة: **ما تم تنفيذه**، **أين توقفنا حالياً**، **الخطوة القادمة**، مع روابط `file:///` بشرطة مائلة أمامية (`/`).

### المادة الثامنة — قانون عدم الكسر وحماية الوظائف القائمة (Zero-Regression Guarantee)
- **المبدأ الحاكم:** لا يُقبل أي تعديل أو ميزة أو إصلاح يعطّل ميزة أو عقد API أو مسار عمل كان يعمل مسبقاً في النظام.
- **قائمة التحقق الإلزامية ضد الانحدار (Zero-Regression Checklist):**
  1. **التدقيق الأفقي (Sibling Endpoint & Form Audit):** كل خلل يُكتشف في Serialization/Validation/Route في وحدة واحدة يستوجب فحص جميع الوحدات الشقيقة (المنتجات، الفئات، العملاء، الموردين، المشتريات، المبيعات، المصروفات، المخزون، المستخدمين، الفروع، الإعدادات، التحديثات، السجلات).
  2. **الحفاظ على عقود API:** أي حقول جديدة في الاستجابة تكون إضافية (additive) دون حذف أو تغيير أسماء الحقول التي يعتمد عليها `frontend` أو عملاء LAN.
  3. **تشغيل كافة الاختبارات كاملة:** لا يُكتفى باختبار الميزة المعدّلة فقط؛ بل يجب اجتياز `cargo test --workspace` بالكامل (`e2e_beta.rs`, `security_baseline.rs`, `stress_baseline.rs`, واختبارات الوحدات) مع `npm run frontend:typecheck` و`npm run frontend:build`.
  4. **التوافق العكسي للبيانات والنسخ الاحتياطية:** التغييرات على مخطط PostgreSQL تكون إضافية (additive) مع استمرار دعم استعادة نسخ PostgreSQL ونسخ MySQL القديمة بسلاسة.
  5. **مراجعة الأثر على القنوات والأجهزة:** التأكد من عدم تأثر وضع سطح المكتب (Tauri)، ووضع شبكة LAN HTTPS، وقناتي `stable` و`beta` النشطتين دائماً.

---

## 2. كتالوج المهارات العالمية المعتمدة

تم بناء مهاراتنا الست داخل `.agents/skills/` بالاستناد إلى أشهر وأقوى مستودعات مهارات الذكاء الاصطناعي المفتوحة المصدر عالمياً:

| المهارة المحلية (`SKILL.md`) | المرجع العالمي المستلهم منه | الدور داخل `pos-rust` |
|---|---|---|
| [security-vulnerability-audit](../.agents/skills/security-vulnerability-audit/SKILL.md) | `trailofbits/skills` + `netresearch/security-audit-skill` + OWASP Top 10 / CWE Top 25 / RustSec | تدقيق الثغرات، تحليل سطح الهجوم، سلسلة التوريد (`cargo-audit`/`cargo-deny`/`npm audit`)، وكتابة `security_*.rs`. |
| [stress-and-resilience-testing](../.agents/skills/stress-and-resilience-testing/SKILL.md) | `grafana/k6` (`k6 x agent`) + أنماط Rust `tokio` / `proptest` | اختبارات السباق والتزامن، عواصف Idempotency، تشبّع تجمع PostgreSQL، وحدود DoS في `stress_*.rs`. |
| [rust-axum-tauri-postgres](../.agents/skills/rust-axum-tauri-postgres/SKILL.md) | `mindrally/skills` (`tauri-development`) + `supabase/agent-skills` (`postgres-best-practices`) | حدود الحزم الستة، استعلامات SQLx المعلّمة، المعاملات الذرية، `CREATE_NO_WINDOW`، أمان Tauri IPC والترحيلات. |
| [react-typescript-strict](../.agents/skills/react-typescript-strict/SKILL.md) | `vercel-labs/agent-skills` (`react-best-practices`) + TypeScript Strict | React 19، صرامة TypeScript (صفر `any`)، Zustand، IndexedDB Offline Sync، `bridge.ts`، ومنع XSS. |
| [pos-ui-ux-design](../.agents/skills/pos-ui-ux-design/SKILL.md) | `anthropics/skills` (`frontend-design`) + `nextlevelbuilder/ui-ux-pro-max-skill` + [VISUAL_IDENTITY.md](VISUAL_IDENTITY.md) | الالتزام الحرفي بالهوية البصرية، العربية RTL، الثيم الفاتح/الداكن، الطباعة 80mm/A4، وسرعة الكاشير. |
| [github-issue-and-release-flow](../.agents/skills/github-issue-and-release-flow/SKILL.md) | `obra/superpowers` (verification-before-completion) | دورة Issue-First، التحقق بالأدلة، تطابق الإصدار، Binary Delta + Full Setup، والتقارير العربية. |

---

## 3. نموذج التهديدات ومصفوفة الأمان

| المجال | التهديد المحتمل | الضابط الإلزامي | التحقق الآلي |
|---|---|---|---|
| **المصادقة والجلسات** | تزوير/سرقة التوكن أو إعادة استخدام Refresh Token | Argon2id + SHA-256 hashed tokens + Token Rotation & Reuse Detection | `security_baseline.rs` |
| **CSRF** | تنفيذ طلبات معدّلة للحالة عبر موقع خبيث | Double-submit HMAC-SHA256 (`XSRF-TOKEN` + `x-xsrf-token`) ومقارنة ثابتة الزمن | `security_baseline.rs` |
| **التخويل وRBAC وعزل الفروع** | تصعيد صلاحيات (Cashier -> Admin) أو IDOR بين الفروع | التحقق المركزي من الصلاحيات و`branch_id` في كل Route | `security_baseline.rs` |
| **الحقن (SQLi)** | تمرير شروط SQL خبيثة في البحث/الباركود/الدخول | استعلامات SQLx معلّمة (`$1`, `$2`) فقط ومنع `format!` في SQL | `security_baseline.rs` |
| **ترويسات الأمان وCRLF** | Clickjacking، MIME Sniffing، حقن `x-request-id` | `nosniff`، `DENY`، `strict-origin-when-cross-origin`، وتنقية `x-request-id` | `security_baseline.rs` |
| **منطق الأعمال والتحقق** | كميات سالبة، خصومات سالبة، طرق دفع مزورة، تسريب Stack/SQL | تحقق صارم عبر Decimal ورفض `400/422` برسائل عربية نظيفة | `security_baseline.rs` |
| **اجتياز المسار (Path Traversal)** | قراءة/كتابة ملفات خارج المجلد المسموح في النسخ/LAN | تقييد `ServeDir` والتحقق من `canonicalize().starts_with(base)` | مراجعة + اختبارات |
| **سلسلة التوريد (Supply Chain)** | مكتبات Rust أو npm مصابة بثغرات معروفة أو مصادر غير موثوقة | `cargo-audit` + `cargo-deny` (`deny.toml`) + `npm audit --audit-level=high` | CI `security-audit` Job |
| **تحديثات التطبيق** | تلاعب بحزمة التحديث أو فساد الملف بعد الدمج | تحقق `SHA-256` إلزامي ذهاباً وإياباً للحزمة والتحديث التفاضلي | `build-binary-delta.ps1` |

---

## 4. مصفوفة اختبارات الضغط والتحمل

| السيناريو | الإعداد | معيار النجاح الصارم |
|---|---|---|
| **سباق المخزون المتزامن (Double-Spend Race)** | 20 طلب بيع متزامن (`Barrier(20)`) على منتج بكمية 5 | نجاح 5 فقط (`201`)، رفض 15 (`400/409/422`)، رصيد نهائي `0`، صفر `5xx` |
| **عاصفة منع التكرار (Idempotency Storm)** | 25 طلب بيع متزامن (`Barrier(25)`) بنفس `idempotency_key` | فاتورة واحدة فقط في القاعدة، خصم مخزون مرة واحدة، جميع النجاحات تعيد نفس `invoice.id`، صفر `5xx` |
| **انفجار القراءة والتقارير (Read Burst)** | 60 طلب `GET` متزامن على المنتجات والمزامنة والأقسام والتقارير | `60/60` استجابة `200 OK`، وزمن إنجاز أقل من `15s` على بيئة CI |
| **مهام جديدة في `v0.1.0-beta.x`** | يُحدَّد مع كل Issue جديدة | يُضاف اختبار مخصص في `crates/pos-server/tests/stress_<feature>.rs` |

---

## 5. مواصفة ثنائية ملفات الإصدار

### الملفات الإلزامية في كل GitHub Release
1. `POS-Desktop-Setup-<version>-x64.exe` — المثبّت الكامل الشامل للمستخدمين الجدد.
2. `POS-Desktop-AppPayload-<version>-x64.tar.zst` — حزمة طبقة التطبيق (`pos-desktop.exe`, `bin/pos-cli.exe`, `frontend/**`, `migrations/**`, `docs/**`) بصيغة `tar` حتمية مضغوطة بـ `zstd -19`.
3. `POS-Desktop-Delta-<prev>-to-<version>-x64.xdelta` — رقعة تفاضلية ثنائية بصيغة `xdelta3` (VCDIFF) بين `tar` الإصدار السابق والحالي، تُرفض تلقائياً إذا فشل التحقق العكسي `SHA256(apply(prev, delta)) === SHA256(new)`.
4. `update-manifest.json` — بيان التحديث الموحد.
5. `pos-cli.exe` — أداة الإدارة والتشخيص.
6. `SHA256SUMS.txt` — بصمات SHA-256 لكل الملفات أعلاه.

### بنية `update-manifest.json`
```json
{
  "schema_version": 1,
  "version": "0.1.0-beta.2",
  "channel": "beta",
  "tag": "v0.1.0-beta.2",
  "generated_at": "2026-12-28T00:00:00Z",
  "runtime_postgres_sha256": "...",
  "full_installer": { "filename": "...", "size": 0, "sha256": "...", "url": "..." },
  "app_payload": {
    "filename": "...",
    "size": 0,
    "sha256": "...",
    "uncompressed_tar_sha256": "...",
    "uncompressed_tar_size": 0,
    "url": "..."
  },
  "binary_delta": {
    "from_version": "0.1.0-beta.1",
    "from_tag": "v0.1.0-beta.1",
    "format": "xdelta3-vcdiff",
    "filename": "...",
    "size": 0,
    "sha256": "...",
    "source_tar_sha256": "...",
    "target_tar_sha256": "...",
    "savings_percent": 0.0,
    "url": "..."
  },
  "cli": { "filename": "pos-cli.exe", "size": 0, "sha256": "...", "url": "..." }
}
```

---

## 6. قائمة التحقق الموحدة قبل إغلاق أي Issue
- [ ] Issue مفتوحة وموثقة بكامل التفاصيل والأقسام.
- [ ] تفعيل المهارات المطابقة من `.agents/skills/`.
- [ ] اجتياز `cargo fmt --check` و`cargo clippy --workspace --all-targets -- -D warnings`.
- [ ] اجتياز `cargo test --workspace` (بما فيها `security_*.rs` و`stress_*.rs` و`e2e_beta.rs`).
- [ ] اجتياز `cargo audit` و`cargo deny check advisories sources` و`npm --prefix frontend audit --audit-level=high`.
- [ ] اجتياز `npm run check:version` و`npm run frontend:typecheck` و`npm run frontend:build`.
- [ ] **قانون عدم الكسر (المادة 8):** فحص المسارات/النماذج الشقيقة وإثبات عدم كسر أي وظيفة قائمة عبر اختبارات الانحدار الكاملة.
- [ ] (عند الإصدار) نشر Full Setup + Binary Delta المتحقق منه + AppPayload + `update-manifest.json` + `pos-cli.exe` + `SHA256SUMS.txt`.
- [ ] إضافة تعليق الأدلة (commit SHA + رابط CI + ملخص النتائج) ثم إغلاق الـ Issue.
