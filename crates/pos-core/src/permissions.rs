use serde::{Deserialize, Serialize};

/// Canonical user roles supported by POS Desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Admin,
    Cashier,
}

impl UserRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Cashier => "cashier",
        }
    }
}

pub const PERM_PRODUCTS_VIEW: &str = "products.view";
pub const PERM_PRODUCTS_CREATE: &str = "products.create";
pub const PERM_PRODUCTS_UPDATE: &str = "products.update";
pub const PERM_PRODUCTS_DELETE: &str = "products.delete";

pub const PERM_INVOICES_VIEW: &str = "invoices.view";
pub const PERM_INVOICES_CREATE: &str = "invoices.create";
pub const PERM_INVOICES_DELETE: &str = "invoices.delete";
pub const PERM_INVOICES_UPDATE_STATUS: &str = "invoices.update_status";
pub const PERM_INVOICES_UPDATE_RESERVED: &str = "invoices.update_reserved";

pub const PERM_SALES_OVERRIDE_PRICE: &str = "sales.override_price";
pub const PERM_SALES_DISCOUNT: &str = "sales.discount";

pub const PERM_REPORTS_VIEW: &str = "reports.view";
pub const PERM_SETTINGS_VIEW: &str = "settings.view";
pub const PERM_SETTINGS_UPDATE: &str = "settings.update";
pub const PERM_USERS_MANAGE: &str = "users.manage";
pub const PERM_BACKUP_MANAGE: &str = "backup.manage";
pub const PERM_AUDIT_VIEW: &str = "audit.view";

pub const PERM_SUPPLIERS_VIEW: &str = "suppliers.view";
pub const PERM_SUPPLIERS_CREATE: &str = "suppliers.create";
pub const PERM_SUPPLIERS_UPDATE: &str = "suppliers.update";
pub const PERM_SUPPLIERS_DELETE: &str = "suppliers.delete";
pub const PERM_SUPPLIERS_PAYMENT: &str = "suppliers.payment";
pub const PERM_SUPPLIERS_LEDGER_UPDATE: &str = "suppliers.ledger.update";
pub const PERM_SUPPLIERS_LEDGER_DELETE: &str = "suppliers.ledger.delete";

pub const PERM_PURCHASES_VIEW: &str = "purchases.view";
pub const PERM_PURCHASES_CREATE: &str = "purchases.create";
pub const PERM_PURCHASES_DELETE: &str = "purchases.delete";

pub const PERM_CUSTOMERS_VIEW: &str = "customers.view";
pub const PERM_CUSTOMERS_CREATE: &str = "customers.create";
pub const PERM_CUSTOMERS_UPDATE: &str = "customers.update";
pub const PERM_CUSTOMERS_DELETE: &str = "customers.delete";
pub const PERM_CUSTOMERS_PAYMENT: &str = "customers.payment";
pub const PERM_CUSTOMERS_LEDGER_UPDATE: &str = "customers.ledger.update";
pub const PERM_CUSTOMERS_LEDGER_DELETE: &str = "customers.ledger.delete";

pub const PERM_LOYALTY_REDEEM: &str = "loyalty.redeem";

pub const PERM_EXPENSES_VIEW: &str = "expenses.view";
pub const PERM_EXPENSES_CREATE: &str = "expenses.create";
pub const PERM_EXPENSES_UPDATE: &str = "expenses.update";
pub const PERM_EXPENSES_DELETE: &str = "expenses.delete";

pub const PERM_INVENTORY_VIEW: &str = "inventory.view";
pub const PERM_INVENTORY_ADJUST: &str = "inventory.adjust";

pub const PERM_BRANCHES_VIEW: &str = "branches.view";
pub const PERM_BRANCHES_CREATE: &str = "branches.create";
pub const PERM_BRANCHES_UPDATE: &str = "branches.update";

pub const PERM_PRINTING_USE: &str = "printing.use";

pub const PERM_UPDATES_VIEW: &str = "updates.view";
pub const PERM_UPDATES_CHECK: &str = "updates.check";
pub const PERM_UPDATES_APPLY: &str = "updates.apply";
pub const PERM_UPDATES_ROLLBACK: &str = "updates.rollback";
pub const PERM_UPDATES_MANAGE_CHANNEL: &str = "updates.manage_channel";
pub const PERM_UPDATES_TELEMETRY_VIEW: &str = "updates.telemetry.view";
pub const PERM_UPDATES_TELEMETRY_MANAGE: &str = "updates.telemetry.manage";
pub const PERM_UPDATES_RECOVERY_VIEW: &str = "updates.recovery.view";
pub const PERM_UPDATES_RECOVERY_MANAGE: &str = "updates.recovery.manage";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_strings_match_schema() {
        assert_eq!(UserRole::Admin.as_str(), "admin");
        assert_eq!(UserRole::Cashier.as_str(), "cashier");
        assert_eq!(PERM_PRINTING_USE, "printing.use");
        assert_eq!(PERM_INVOICES_UPDATE_RESERVED, "invoices.update_reserved");
    }
}
