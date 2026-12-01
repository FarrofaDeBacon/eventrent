-- Migração 0012: Esquemas de Etiquetas, Tombamento em Lote e Contêineres (Fase 2E / ADR-0019 / ADR-0020)
-- Regras:
-- - SQL portável (SQLite + PostgreSQL)
-- - Isolamento multi-tenant estrito com tenant_id e chaves estrangeiras compostas
-- - Índices únicos parciais com WHERE deleted_at IS NULL
-- - Tabela append-only label_print_log protegida por triggers de imutabilidade

-- 1. Contadores Atômicos Segmentados por Chave de Padrão (patrimony_counter)
CREATE TABLE patrimony_counter (
    tenant_id TEXT NOT NULL,
    counter_key TEXT NOT NULL,
    last_number INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, counter_key),
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE
);

-- 2. Padrões e Códigos de Etiqueta no Catálogo (equipment_category e equipment_model)
ALTER TABLE equipment_category ADD COLUMN label_code TEXT
    CHECK (label_code IS NULL OR (length(label_code) BETWEEN 1 AND 8 AND label_code = upper(label_code) AND label_code NOT GLOB '*[^A-Z0-9]*'));
ALTER TABLE equipment_category ADD COLUMN label_pattern TEXT
    CHECK (label_pattern IS NULL OR (length(trim(label_pattern)) BETWEEN 1 AND 100));

ALTER TABLE equipment_model ADD COLUMN label_code TEXT
    CHECK (label_code IS NULL OR (length(label_code) BETWEEN 1 AND 8 AND label_code = upper(label_code) AND label_code NOT GLOB '*[^A-Z0-9]*'));
ALTER TABLE equipment_model ADD COLUMN label_pattern TEXT
    CHECK (label_pattern IS NULL OR (length(trim(label_pattern)) BETWEEN 1 AND 100));

-- 3. Lotes de Aquisição e Tombamento Massivo (unit_batch)
CREATE TABLE unit_batch (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    equipment_model_id TEXT NOT NULL,
    supplier_id TEXT,
    invoice_number TEXT,
    acquisition_date TEXT,
    warranty_expires_at TEXT,
    total_cost_cents INTEGER CHECK (total_cost_cents IS NULL OR total_cost_cents >= 0),
    cost_price_cents INTEGER CHECK (cost_price_cents IS NULL OR cost_price_cents >= 0),
    quantity INTEGER NOT NULL CHECK (quantity >= 1 AND quantity <= 500),
    prefix_applied TEXT NOT NULL,
    notes TEXT,
    created_at TEXT NOT NULL,
    created_by TEXT NOT NULL,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, equipment_model_id) REFERENCES equipment_model(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, supplier_id) REFERENCES customer(tenant_id, id) ON DELETE SET NULL,
    FOREIGN KEY (created_by) REFERENCES app_user(id) ON DELETE RESTRICT,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, request_id)
);

CREATE INDEX idx_unit_batch_tenant_model
    ON unit_batch (tenant_id, equipment_model_id);

-- 4. Contêineres e Flight Cases (equipment_container)
CREATE TABLE equipment_container (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    container_type TEXT NOT NULL CHECK (container_type IN ('flight_case', 'rack', 'bag', 'pallet', 'custom')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'decommissioned')),
    capacity INTEGER NOT NULL DEFAULT 1 CHECK (capacity >= 1),
    current_warehouse_id TEXT NOT NULL,
    notes TEXT,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    created_by TEXT,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, current_warehouse_id) REFERENCES warehouse(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (created_by) REFERENCES app_user(id) ON DELETE SET NULL,
    UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX idx_equipment_container_tenant_code
    ON equipment_container (tenant_id, code)
    WHERE deleted_at IS NULL;

CREATE INDEX idx_equipment_container_tenant_warehouse
    ON equipment_container (tenant_id, current_warehouse_id)
    WHERE deleted_at IS NULL;

-- 5. Vínculo de Unidade Física com Lote e Contêiner via FKs Compostas Multitenant (equipment_unit)
-- Reconstrução segura preservando dados existentes de equipment_unit e stock_movement (mesmo padrão da migração 0005),
-- garantindo FKs compostas (tenant_id, batch_id) e (tenant_id, container_id) com ON DELETE RESTRICT (sem ON DELETE SET NULL).
CREATE TABLE _mig_stock_movement AS SELECT * FROM stock_movement;
CREATE TABLE _mig_equipment_unit AS SELECT * FROM equipment_unit;

DROP TABLE stock_movement;
DROP TABLE equipment_unit;

CREATE TABLE equipment_unit (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    equipment_model_id TEXT NOT NULL,
    warehouse_id TEXT NOT NULL,
    patrimony_tag TEXT NOT NULL,
    serial_number TEXT,
    status TEXT NOT NULL DEFAULT 'available' CHECK (status IN ('available', 'maintenance', 'damaged', 'lost', 'decommissioned')),
    physical_condition TEXT NOT NULL DEFAULT 'good' CHECK (physical_condition IN ('new', 'good', 'fair', 'poor', 'damaged')),
    notes TEXT,
    acquisition_date TEXT,
    warranty_expires_at TEXT,
    acquisition_cost_cents INTEGER CHECK (acquisition_cost_cents IS NULL OR acquisition_cost_cents >= 0),
    supplier_id TEXT,
    invoice_number TEXT,
    origin TEXT NOT NULL DEFAULT 'own' CHECK (origin IN ('own', 'third_party')),
    return_by TEXT,
    usage_hours INTEGER NOT NULL DEFAULT 0 CHECK (usage_hours >= 0),
    location_note TEXT,
    batch_id TEXT,
    container_id TEXT,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    created_by TEXT,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, equipment_model_id) REFERENCES equipment_model(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, warehouse_id) REFERENCES warehouse(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, supplier_id) REFERENCES customer(tenant_id, id) ON DELETE SET NULL,
    FOREIGN KEY (tenant_id, batch_id) REFERENCES unit_batch(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, container_id) REFERENCES equipment_container(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (created_by) REFERENCES app_user(id) ON DELETE SET NULL,
    UNIQUE (tenant_id, id)
);

INSERT INTO equipment_unit (
    id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number,
    status, physical_condition, notes, acquisition_date, warranty_expires_at,
    acquisition_cost_cents, supplier_id, invoice_number, origin, return_by,
    usage_hours, location_note, batch_id, container_id, active, created_at, updated_at, deleted_at, created_by
)
SELECT
    id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number,
    status, physical_condition, notes, acquisition_date, warranty_expires_at,
    acquisition_cost_cents, supplier_id, invoice_number, origin, return_by,
    usage_hours, location_note, NULL, NULL, active, created_at, updated_at, deleted_at, created_by
FROM _mig_equipment_unit;

DROP TABLE _mig_equipment_unit;

CREATE UNIQUE INDEX idx_equipment_unit_tenant_patrimony_active
    ON equipment_unit (tenant_id, patrimony_tag)
    WHERE deleted_at IS NULL;

CREATE UNIQUE INDEX idx_equipment_unit_tenant_model_serial_active
    ON equipment_unit (tenant_id, equipment_model_id, serial_number)
    WHERE serial_number IS NOT NULL AND deleted_at IS NULL;

CREATE INDEX idx_equipment_unit_tenant_model_status
    ON equipment_unit (tenant_id, equipment_model_id, status)
    WHERE deleted_at IS NULL;

CREATE INDEX idx_equipment_unit_tenant_warehouse
    ON equipment_unit (tenant_id, warehouse_id)
    WHERE deleted_at IS NULL;

CREATE INDEX idx_equipment_unit_tenant_batch
    ON equipment_unit (tenant_id, batch_id)
    WHERE batch_id IS NOT NULL;

CREATE INDEX idx_equipment_unit_tenant_container
    ON equipment_unit (tenant_id, container_id)
    WHERE container_id IS NOT NULL;

CREATE TABLE stock_movement (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    equipment_model_id TEXT NOT NULL,
    equipment_unit_id TEXT,
    from_warehouse_id TEXT,
    to_warehouse_id TEXT,
    movement_type TEXT NOT NULL CHECK (movement_type IN (
        'purchase_in',
        'return_in',
        'transfer_out',
        'transfer_in',
        'recovery_in',
        'status_change',
        'loss_out',
        'decommission_out',
        'adjustment_in',
        'adjustment_out'
    )),
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    previous_unit_status TEXT,
    new_unit_status TEXT,
    reason TEXT NOT NULL,
    reference_id TEXT,
    performed_by_user_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, equipment_model_id) REFERENCES equipment_model(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, equipment_unit_id) REFERENCES equipment_unit(tenant_id, id) ON DELETE SET NULL,
    FOREIGN KEY (tenant_id, from_warehouse_id) REFERENCES warehouse(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, to_warehouse_id) REFERENCES warehouse(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (performed_by_user_id) REFERENCES app_user(id) ON DELETE RESTRICT,
    UNIQUE (tenant_id, id)
);

INSERT INTO stock_movement (
    id, tenant_id, equipment_model_id, equipment_unit_id, from_warehouse_id, to_warehouse_id,
    movement_type, quantity, previous_unit_status, new_unit_status, reason, reference_id,
    performed_by_user_id, created_at
)
SELECT
    id, tenant_id, equipment_model_id, equipment_unit_id, from_warehouse_id, to_warehouse_id,
    movement_type, quantity, previous_unit_status, new_unit_status, reason, reference_id,
    performed_by_user_id, created_at
FROM _mig_stock_movement;

DROP TABLE _mig_stock_movement;

CREATE INDEX idx_stock_movement_tenant_model_created
    ON stock_movement (tenant_id, equipment_model_id, created_at);

CREATE INDEX idx_stock_movement_tenant_unit
    ON stock_movement (tenant_id, equipment_unit_id);

CREATE TRIGGER trg_stock_movement_no_update
BEFORE UPDATE ON stock_movement
BEGIN
    SELECT RAISE(ABORT, 'Operação proibida: stock_movement é imutável (append-only)');
END;

CREATE TRIGGER trg_stock_movement_no_delete
BEFORE DELETE ON stock_movement
BEGIN
    SELECT RAISE(ABORT, 'Operação proibida: registros de stock_movement não podem ser excluídos');
END;

-- 6. Modelos de Etiqueta e Presets Físicos (label_template)
CREATE TABLE label_template (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    media_type TEXT NOT NULL CHECK (media_type IN ('roll', 'sheet_a4')),
    width_mm REAL NOT NULL CHECK (width_mm >= 10 AND width_mm <= 300),
    height_mm REAL NOT NULL CHECK (height_mm >= 10 AND height_mm <= 300),
    columns INTEGER NOT NULL DEFAULT 1 CHECK (columns >= 1 AND columns <= 20),
    rows INTEGER NOT NULL DEFAULT 1 CHECK (rows >= 1 AND rows <= 50),
    horizontal_pitch_mm REAL CHECK (horizontal_pitch_mm IS NULL OR (horizontal_pitch_mm > 0 AND horizontal_pitch_mm <= 300)),
    vertical_pitch_mm REAL CHECK (vertical_pitch_mm IS NULL OR (vertical_pitch_mm > 0 AND vertical_pitch_mm <= 300)),
    top_margin_mm REAL NOT NULL DEFAULT 0 CHECK (top_margin_mm >= 0 AND top_margin_mm <= 100),
    left_margin_mm REAL NOT NULL DEFAULT 0 CHECK (left_margin_mm >= 0 AND left_margin_mm <= 100),
    include_barcode INTEGER NOT NULL DEFAULT 1,
    barcode_type TEXT NOT NULL DEFAULT 'code128' CHECK (barcode_type IN ('code128', 'none')),
    include_qr INTEGER NOT NULL DEFAULT 1,
    include_logo INTEGER NOT NULL DEFAULT 0,
    include_model_name INTEGER NOT NULL DEFAULT 1,
    include_serial_number INTEGER NOT NULL DEFAULT 1,
    layout_fields_json TEXT NOT NULL DEFAULT '[]',
    is_default INTEGER NOT NULL DEFAULT 0,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX idx_label_template_tenant_name
    ON label_template (tenant_id, name)
    WHERE deleted_at IS NULL;

CREATE UNIQUE INDEX idx_label_template_single_default
    ON label_template (tenant_id)
    WHERE is_default = 1 AND deleted_at IS NULL;

-- 7. Histórico e Auditoria de Impressão de Etiquetas (label_print_log)
CREATE TABLE label_print_log (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    template_id TEXT,
    unit_ids_json TEXT NOT NULL,
    batch_id TEXT,
    reprint_of TEXT,
    total_printed INTEGER NOT NULL CHECK (total_printed >= 1 AND total_printed <= 500),
    printed_by TEXT NOT NULL,
    printed_at TEXT NOT NULL,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, template_id) REFERENCES label_template(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, batch_id) REFERENCES unit_batch(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, reprint_of) REFERENCES label_print_log(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (printed_by) REFERENCES app_user(id) ON DELETE RESTRICT,
    UNIQUE (tenant_id, id)
);

CREATE INDEX idx_label_print_log_tenant_printed_at
    ON label_print_log (tenant_id, printed_at);

CREATE INDEX idx_label_print_log_tenant_batch
    ON label_print_log (tenant_id, batch_id)
    WHERE batch_id IS NOT NULL;

-- 8. Triggers Append-Only para label_print_log
CREATE TRIGGER trg_label_print_log_no_update
BEFORE UPDATE ON label_print_log
BEGIN
    SELECT RAISE(ABORT, 'Operação proibida: label_print_log é imutável (append-only)');
END;

CREATE TRIGGER trg_label_print_log_no_delete
BEFORE DELETE ON label_print_log
BEGIN
    SELECT RAISE(ABORT, 'Operação proibida: registros de label_print_log não podem ser excluídos');
END;
