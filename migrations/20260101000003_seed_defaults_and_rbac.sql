-- POS Desktop (Rust + PostgreSQL) — Default Branch, Settings & Complete RBAC Permissions
-- Interactive user accounts are intentionally never seeded.

-- 1. Default branch
INSERT INTO branches (id, name)
VALUES (1, 'الفرع الرئيسي')
ON CONFLICT (id) DO NOTHING;

SELECT setval(
    pg_get_serial_sequence('branches', 'id'),
    COALESCE((SELECT MAX(id) FROM branches), 1),
    TRUE
);

-- 2. Default store settings
INSERT INTO settings (key, value) VALUES
    ('store_name', 'سوبر ماركت'),
    ('tax_enabled', '0'),
    ('tax_rate', '15'),
    ('prevent_negative_stock', '1'),
    ('loyalty_enabled', '0'),
    ('loyalty_points_per_rial', '1'),
    ('loyalty_rial_per_point', '0.01')
ON CONFLICT (key) DO NOTHING;

-- 3. Complete RBAC Permissions (54 permissions matching pos_schema.sql + migrations 034..056)
INSERT INTO permissions (name, description) VALUES
    ('products.view', 'عرض المنتجات'),
    ('products.create', 'إضافة منتجات'),
    ('products.update', 'تعديل المنتجات'),
    ('products.delete', 'حذف المنتجات'),
    ('invoices.view', 'عرض الفواتير'),
    ('invoices.create', 'إنشاء فواتير'),
    ('invoices.delete', 'حذف فواتير'),
    ('invoices.update_status', 'Update invoice status'),
    ('invoices.update_reserved', 'Replace reserved invoices'),
    ('sales.override_price', 'Override the catalog price on a sale line'),
    ('sales.discount', 'Apply a manual discount to a sale'),
    ('reports.view', 'عرض التقارير'),
    ('settings.view', 'عرض الإعدادات'),
    ('settings.update', 'تعديل الإعدادات'),
    ('users.manage', 'إدارة المستخدمين'),
    ('backup.manage', 'إدارة النسخ الاحتياطية'),
    ('audit.view', 'عرض سجلات التدقيق'),
    ('suppliers.view', 'عرض الموردين'),
    ('suppliers.create', 'إضافة موردين'),
    ('suppliers.update', 'تعديل موردين'),
    ('suppliers.delete', 'حذف موردين'),
    ('suppliers.payment', 'Record supplier payments'),
    ('suppliers.ledger.update', 'Update supplier ledger entries'),
    ('suppliers.ledger.delete', 'Delete supplier ledger entries'),
    ('purchases.view', 'عرض المشتريات'),
    ('purchases.create', 'تسجيل مشتريات'),
    ('purchases.delete', 'حذف فاتورة مشتريات'),
    ('customers.view', 'عرض العملاء'),
    ('customers.create', 'إضافة عملاء'),
    ('customers.update', 'تعديل عملاء'),
    ('customers.delete', 'حذف عملاء'),
    ('customers.payment', 'تسجيل دفعات العملاء'),
    ('customers.ledger.update', 'Update customer ledger entries'),
    ('customers.ledger.delete', 'Delete customer ledger entries'),
    ('loyalty.redeem', 'Redeem customer loyalty points'),
    ('expenses.view', 'عرض المصروفات'),
    ('expenses.create', 'إضافة مصروفات'),
    ('expenses.update', 'تعديل مصروفات'),
    ('expenses.delete', 'حذف مصروفات'),
    ('inventory.view', 'عرض المخزون'),
    ('inventory.adjust', 'تعديل المخزون'),
    ('branches.view', 'عرض الفروع'),
    ('branches.create', 'إضافة فروع'),
    ('branches.update', 'تعديل فروع'),
    ('printing.use', 'Use QZ Tray printing and signing'),
    ('updates.view', 'View system update status and history'),
    ('updates.check', 'Check for new system updates'),
    ('updates.apply', 'Install and apply system updates'),
    ('updates.rollback', 'Rollback system updates from snapshots'),
    ('updates.manage_channel', 'Change release update channel (stable/beta)'),
    ('updates.telemetry.view', 'View fleet updates telemetry and analytics'),
    ('updates.telemetry.manage', 'Manage and purge update telemetry data'),
    ('updates.recovery.view', 'View update recovery status, diagnostics, and audit logs'),
    ('updates.recovery.manage', 'Execute manual update recovery, rollbacks, and self-healing actions')
ON CONFLICT (name) DO NOTHING;

-- 4. Admin gets every permission
INSERT INTO role_permissions (role, permission_id)
SELECT 'admin', id FROM permissions
ON CONFLICT (role, permission_id) DO NOTHING;

-- 5. Cashier gets the exact operational subset (15 base + 7 mutation + printing.use)
INSERT INTO role_permissions (role, permission_id)
SELECT 'cashier', id
FROM permissions
WHERE name IN (
    'products.view',
    'invoices.view',
    'invoices.create',
    'invoices.update_status',
    'reports.view',
    'settings.view',
    'customers.view',
    'customers.create',
    'customers.update',
    'customers.payment',
    'customers.ledger.update',
    'customers.ledger.delete',
    'loyalty.redeem',
    'suppliers.view',
    'suppliers.payment',
    'suppliers.ledger.update',
    'suppliers.ledger.delete',
    'purchases.view',
    'expenses.view',
    'expenses.create',
    'inventory.view',
    'branches.view',
    'printing.use'
)
ON CONFLICT (role, permission_id) DO NOTHING;

-- 6. Manager printing capability
INSERT INTO role_permissions (role, permission_id)
SELECT 'manager', id
FROM permissions
WHERE name = 'printing.use'
ON CONFLICT (role, permission_id) DO NOTHING;
