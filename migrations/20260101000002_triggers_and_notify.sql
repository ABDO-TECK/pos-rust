-- POS Desktop (Rust + PostgreSQL) — Triggers, Real-Time Notify & Diagnostic View

-- 1. Automatic updated_at maintenance
CREATE OR REPLACE FUNCTION pos_set_updated_at()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    NEW.updated_at := NOW();
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_products_set_updated_at ON products;
CREATE TRIGGER trg_products_set_updated_at
    BEFORE UPDATE ON products
    FOR EACH ROW
    EXECUTE FUNCTION pos_set_updated_at();

DROP TRIGGER IF EXISTS trg_settings_set_updated_at ON settings;
CREATE TRIGGER trg_settings_set_updated_at
    BEFORE UPDATE ON settings
    FOR EACH ROW
    EXECUTE FUNCTION pos_set_updated_at();

DROP TRIGGER IF EXISTS trg_expenses_set_updated_at ON expenses;
CREATE TRIGGER trg_expenses_set_updated_at
    BEFORE UPDATE ON expenses
    FOR EACH ROW
    EXECUTE FUNCTION pos_set_updated_at();

-- 2. Offline catalog change tracking triggers (migration 043 equivalent)
CREATE OR REPLACE FUNCTION pos_record_product_catalog_change()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        INSERT INTO product_catalog_changes (branch_id, product_id)
        VALUES (OLD.branch_id, OLD.id);
        RETURN OLD;
    END IF;

    INSERT INTO product_catalog_changes (branch_id, product_id)
    VALUES (NEW.branch_id, NEW.id);
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_products_catalog_insert ON products;
CREATE TRIGGER trg_products_catalog_insert
    AFTER INSERT ON products
    FOR EACH ROW
    EXECUTE FUNCTION pos_record_product_catalog_change();

DROP TRIGGER IF EXISTS trg_products_catalog_update ON products;
CREATE TRIGGER trg_products_catalog_update
    AFTER UPDATE ON products
    FOR EACH ROW
    EXECUTE FUNCTION pos_record_product_catalog_change();

DROP TRIGGER IF EXISTS trg_products_catalog_delete ON products;
CREATE TRIGGER trg_products_catalog_delete
    AFTER DELETE ON products
    FOR EACH ROW
    EXECUTE FUNCTION pos_record_product_catalog_change();

-- 3. Real-time inventory SSE trigger using PostgreSQL LISTEN/NOTIFY
CREATE OR REPLACE FUNCTION pos_notify_inventory_event()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    PERFORM pg_notify(
        'pos_inventory_events',
        json_build_object(
            'id', NEW.id,
            'product_id', NEW.product_id,
            'action', NEW.action,
            'quantity', NEW.quantity,
            'delta', NEW.delta,
            'branch_id', NEW.branch_id,
            'timestamp', NEW.created_at
        )::text
    );
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_inventory_events_notify ON inventory_events;
CREATE TRIGGER trg_inventory_events_notify
    AFTER INSERT ON inventory_events
    FOR EACH ROW
    EXECUTE FUNCTION pos_notify_inventory_event();

-- 4. Diagnostic view for trigger verification (least-privilege safe)
CREATE OR REPLACE VIEW product_catalog_trigger_metadata AS
SELECT
    t.tgname AS trigger_name,
    c.relname AS table_name,
    n.nspname AS schema_name,
    pg_get_triggerdef(t.oid) AS trigger_definition
FROM pg_trigger t
JOIN pg_class c ON c.oid = t.tgrelid
JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE NOT t.tgisinternal
  AND n.nspname = current_schema()
  AND c.relname = 'products';
