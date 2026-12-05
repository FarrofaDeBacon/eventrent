use async_trait::async_trait;
use chrono::Utc;
use eventrent_core::{
    calculate_stock_balance_effect, format_patrimony_tag, BarcodeType, ContainerStatus,
    ContainerType, CoreError, EquipmentContainer, EquipmentContainerWithCount, EquipmentUnit,
    EquipmentUnitDetails, EquipmentUnitFilter, EquipmentUnitListPage, InventoryStore,
    LabelPrintLog, LabelTemplate, MediaType, PhysicalCondition, Result, StockBalance,
    StockMovement, StockMovementFilter, StockMovementType, UnitBatch, UnitBatchDetails,
    UnitBatchFilter, UnitOrigin, UnitStatus, Warehouse,
};
use sqlx::{QueryBuilder, Row, Sqlite};
use uuid::Uuid;

use crate::SqliteStore;

fn parse_warehouse_row(row: &sqlx::sqlite::SqliteRow) -> Warehouse {
    Warehouse {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        name: row.get("name"),
        code: row.get("code"),
        description: row.get("description"),
        address_line1: row.get("address_line1"),
        address_line2: row.get("address_line2"),
        city: row.get("city"),
        state: row.get("state"),
        postal_code: row.get("postal_code"),
        is_default: row.get::<i64, _>("is_default") != 0,
        active: row.get::<i64, _>("active") != 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        deleted_at: row.get("deleted_at"),
        created_by: row.get("created_by"),
    }
}

fn parse_equipment_unit_row(row: &sqlx::sqlite::SqliteRow) -> Result<EquipmentUnit> {
    let status_raw: String = row.get("status");
    let status = UnitStatus::parse(&status_raw)?;
    let condition_raw: String = row.get("physical_condition");
    let physical_condition = PhysicalCondition::parse(&condition_raw)?;
    let origin_raw: String = row.get("origin");
    let origin = UnitOrigin::parse(&origin_raw)?;

    Ok(EquipmentUnit {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        equipment_model_id: row.get("equipment_model_id"),
        warehouse_id: row.get("warehouse_id"),
        patrimony_tag: row.get("patrimony_tag"),
        serial_number: row.get("serial_number"),
        status,
        physical_condition,
        notes: row.get("notes"),
        acquisition_date: row.get("acquisition_date"),
        warranty_expires_at: row.get("warranty_expires_at"),
        acquisition_cost_cents: row.get("acquisition_cost_cents"),
        supplier_id: row.get("supplier_id"),
        invoice_number: row.get("invoice_number"),
        origin,
        return_by: row.get("return_by"),
        usage_hours: row.get("usage_hours"),
        location_note: row.get("location_note"),
        batch_id: row.get("batch_id"),
        container_id: row.get("container_id"),
        active: row.get::<i64, _>("active") != 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        deleted_at: row.get("deleted_at"),
        created_by: row.get("created_by"),
    })
}

fn parse_unit_batch_row(row: &sqlx::sqlite::SqliteRow) -> UnitBatch {
    UnitBatch {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        request_id: row.get("request_id"),
        equipment_model_id: row.get("equipment_model_id"),
        supplier_id: row.get("supplier_id"),
        invoice_number: row.get("invoice_number"),
        acquisition_date: row.get("acquisition_date"),
        warranty_expires_at: row.get("warranty_expires_at"),
        total_cost_cents: row.get("total_cost_cents"),
        cost_price_cents: row.get("cost_price_cents"),
        quantity: row.get("quantity"),
        prefix_applied: row.get("prefix_applied"),
        notes: row.get("notes"),
        created_at: row.get("created_at"),
        created_by: row.get("created_by"),
        created_container_ids: Vec::new(),
    }
}

fn parse_equipment_container_row(row: &sqlx::sqlite::SqliteRow) -> Result<EquipmentContainer> {
    let type_raw: String = row.get("container_type");
    let container_type = ContainerType::parse(&type_raw)?;
    let status_raw: String = row.get("status");
    let status = ContainerStatus::parse(&status_raw)?;
    Ok(EquipmentContainer {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        code: row.get("code"),
        name: row.get("name"),
        container_type,
        status,
        capacity: row.get("capacity"),
        current_warehouse_id: row.get("current_warehouse_id"),
        notes: row.get("notes"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        deleted_at: row.get("deleted_at"),
        created_by: row.get("created_by"),
    })
}

fn parse_label_template_row(row: &sqlx::sqlite::SqliteRow) -> Result<LabelTemplate> {
    let media_raw: String = row.get("media_type");
    let media_type = MediaType::parse(&media_raw)?;
    let barcode_raw: String = row.get("barcode_type");
    let barcode_type = BarcodeType::parse(&barcode_raw)?;
    let width_mm: f64 = row.get("width_mm");
    let height_mm: f64 = row.get("height_mm");
    let layout_raw: String = row.get("layout_fields_json");
    let layout_fields =
        eventrent_core::parse_and_validate_layout_fields_json(&layout_raw, width_mm, height_mm)?;
    Ok(LabelTemplate {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        name: row.get("name"),
        description: row.get("description"),
        media_type,
        width_mm,
        height_mm,
        columns: row.get("columns"),
        rows: row.get("rows"),
        horizontal_pitch_mm: row.get("horizontal_pitch_mm"),
        vertical_pitch_mm: row.get("vertical_pitch_mm"),
        top_margin_mm: row.get("top_margin_mm"),
        left_margin_mm: row.get("left_margin_mm"),
        include_barcode: row.get::<i64, _>("include_barcode") != 0,
        barcode_type,
        include_qr: row.get::<i64, _>("include_qr") != 0,
        include_logo: row.get::<i64, _>("include_logo") != 0,
        include_model_name: row.get::<i64, _>("include_model_name") != 0,
        include_serial_number: row.get::<i64, _>("include_serial_number") != 0,
        layout_fields,
        is_default: row.get::<i64, _>("is_default") != 0,
        active: row.get::<i64, _>("active") != 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        deleted_at: row.get("deleted_at"),
    })
}

fn parse_label_print_log_row(row: &sqlx::sqlite::SqliteRow) -> Result<LabelPrintLog> {
    Ok(LabelPrintLog {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        template_id: row.get("template_id"),
        unit_ids_json: row.get("unit_ids_json"),
        batch_id: row.get("batch_id"),
        reprint_of: row.get("reprint_of"),
        total_printed: row.get("total_printed"),
        printed_by: row.get("printed_by"),
        printed_at: row.get("printed_at"),
    })
}

fn parse_stock_balance_row(row: &sqlx::sqlite::SqliteRow) -> StockBalance {
    StockBalance {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        warehouse_id: row.get("warehouse_id"),
        equipment_model_id: row.get("equipment_model_id"),
        quantity_on_hand: row.get("quantity_on_hand"),
        quantity_maintenance: row.get("quantity_maintenance"),
        min_quantity: row.get("min_quantity"),
        updated_at: row.get("updated_at"),
    }
}

fn parse_stock_movement_row(row: &sqlx::sqlite::SqliteRow) -> Result<StockMovement> {
    let m_type_raw: String = row.get("movement_type");
    let movement_type = StockMovementType::parse(&m_type_raw)?;

    let prev_status_raw: Option<String> = row.get("previous_unit_status");
    let previous_unit_status = match prev_status_raw {
        Some(s) if !s.trim().is_empty() => Some(UnitStatus::parse(&s)?),
        _ => None,
    };
    let new_status_raw: Option<String> = row.get("new_unit_status");
    let new_unit_status = match new_status_raw {
        Some(s) if !s.trim().is_empty() => Some(UnitStatus::parse(&s)?),
        _ => None,
    };

    Ok(StockMovement {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        equipment_model_id: row.get("equipment_model_id"),
        equipment_unit_id: row.get("equipment_unit_id"),
        from_warehouse_id: row.get("from_warehouse_id"),
        to_warehouse_id: row.get("to_warehouse_id"),
        movement_type,
        quantity: row.get("quantity"),
        previous_unit_status,
        new_unit_status,
        reason: row.get("reason"),
        reference_id: row.get("reference_id"),
        performed_by_user_id: row.get("performed_by_user_id"),
        created_at: row.get("created_at"),
    })
}

#[async_trait]
impl InventoryStore for SqliteStore {
    // ==========================================
    // 1. WAREHOUSES
    // ==========================================

    async fn create_warehouse(&self, warehouse: &Warehouse) -> Result<()> {
        let query = sqlx::query(
            r#"
            INSERT INTO warehouse (
                id, tenant_id, name, code, description, address_line1, address_line2,
                city, state, postal_code, is_default, active, created_at, updated_at,
                deleted_at, created_by
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&warehouse.id)
        .bind(&warehouse.tenant_id)
        .bind(&warehouse.name)
        .bind(&warehouse.code)
        .bind(&warehouse.description)
        .bind(&warehouse.address_line1)
        .bind(&warehouse.address_line2)
        .bind(&warehouse.city)
        .bind(&warehouse.state)
        .bind(&warehouse.postal_code)
        .bind(if warehouse.is_default { 1i64 } else { 0i64 })
        .bind(if warehouse.active { 1i64 } else { 0i64 })
        .bind(&warehouse.created_at)
        .bind(&warehouse.updated_at)
        .bind(&warehouse.deleted_at)
        .bind(&warehouse.created_by);

        self.execute(query).await.map(|_| ())
    }

    async fn update_warehouse(&self, warehouse: &Warehouse) -> Result<()> {
        let query = sqlx::query(
            r#"
            UPDATE warehouse
            SET name = ?, code = ?, description = ?, address_line1 = ?, address_line2 = ?,
                city = ?, state = ?, postal_code = ?, active = ?, updated_at = ?
            WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
            "#,
        )
        .bind(&warehouse.name)
        .bind(&warehouse.code)
        .bind(&warehouse.description)
        .bind(&warehouse.address_line1)
        .bind(&warehouse.address_line2)
        .bind(&warehouse.city)
        .bind(&warehouse.state)
        .bind(&warehouse.postal_code)
        .bind(if warehouse.active { 1i64 } else { 0i64 })
        .bind(&warehouse.updated_at)
        .bind(&warehouse.tenant_id)
        .bind(&warehouse.id);

        let rows_affected = self.execute(query).await?;
        if rows_affected.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Depósito '{}' não encontrado para atualização.",
                warehouse.id
            )));
        }
        Ok(())
    }

    async fn find_warehouse_by_id(&self, tenant_id: &str, id: &str) -> Result<Option<Warehouse>> {
        let query = sqlx::query(
            "SELECT * FROM warehouse WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(id);

        let maybe_row = self.fetch_optional(query).await?;
        Ok(maybe_row.map(|r| parse_warehouse_row(&r)))
    }

    async fn find_warehouse_by_code(
        &self,
        tenant_id: &str,
        code: &str,
    ) -> Result<Option<Warehouse>> {
        let query = sqlx::query(
            "SELECT * FROM warehouse WHERE tenant_id = ? AND code = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(code);

        let maybe_row = self.fetch_optional(query).await?;
        Ok(maybe_row.map(|r| parse_warehouse_row(&r)))
    }

    async fn get_default_warehouse(&self, tenant_id: &str) -> Result<Option<Warehouse>> {
        let query = sqlx::query(
            "SELECT * FROM warehouse WHERE tenant_id = ? AND is_default = 1 AND deleted_at IS NULL LIMIT 1",
        )
        .bind(tenant_id);

        let maybe_row = self.fetch_optional(query).await?;
        Ok(maybe_row.map(|r| parse_warehouse_row(&r)))
    }

    async fn list_warehouses(
        &self,
        tenant_id: &str,
        include_inactive: bool,
    ) -> Result<Vec<Warehouse>> {
        let sql = if include_inactive {
            "SELECT * FROM warehouse WHERE tenant_id = ? AND deleted_at IS NULL ORDER BY is_default DESC, name ASC"
        } else {
            "SELECT * FROM warehouse WHERE tenant_id = ? AND deleted_at IS NULL AND active = 1 ORDER BY is_default DESC, name ASC"
        };
        let query = sqlx::query(sql).bind(tenant_id);
        let rows = self.fetch_all(query).await?;
        Ok(rows.iter().map(parse_warehouse_row).collect())
    }

    async fn set_default_warehouse(&self, tenant_id: &str, id: &str) -> Result<()> {
        let check_q =
            sqlx::query("SELECT active, deleted_at FROM warehouse WHERE tenant_id = ? AND id = ?")
                .bind(tenant_id)
                .bind(id);
        let row = self
            .fetch_optional(check_q)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Depósito '{id}' não encontrado.")))?;
        let active: bool = row.get("active");
        let deleted_at: Option<String> = row.get("deleted_at");
        if deleted_at.is_some() {
            return Err(CoreError::NotFound(format!(
                "Depósito '{id}' não encontrado."
            )));
        }
        if !active {
            return Err(CoreError::Validation(
                "Um depósito inativo não pode ser definido como padrão.".to_string(),
            ));
        }

        let q_unset = sqlx::query(
            "UPDATE warehouse SET is_default = 0 WHERE tenant_id = ? AND is_default = 1 AND id != ?",
        )
        .bind(tenant_id)
        .bind(id);
        self.execute(q_unset).await?;

        let now = Utc::now().to_rfc3339();
        let q_set = sqlx::query(
            "UPDATE warehouse SET is_default = 1, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(&now)
        .bind(tenant_id)
        .bind(id);

        let rows = self.execute(q_set).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Depósito '{id}' não encontrado."
            )));
        }
        Ok(())
    }

    async fn delete_warehouse(&self, tenant_id: &str, id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let query = sqlx::query(
            "UPDATE warehouse SET deleted_at = ?, is_default = 0 WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(&now)
        .bind(tenant_id)
        .bind(id);

        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Depósito '{id}' não encontrado."
            )));
        }
        Ok(())
    }

    // ==========================================
    // 2. EQUIPMENT UNITS
    // ==========================================

    async fn create_unit(&self, unit: &EquipmentUnit) -> Result<()> {
        let query = sqlx::query(
            r#"
            INSERT INTO equipment_unit (
                id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number,
                status, physical_condition, notes, acquisition_date, warranty_expires_at,
                acquisition_cost_cents, supplier_id, invoice_number, origin, return_by,
                usage_hours, location_note, batch_id, container_id, active, created_at, updated_at, deleted_at, created_by
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&unit.id)
        .bind(&unit.tenant_id)
        .bind(&unit.equipment_model_id)
        .bind(&unit.warehouse_id)
        .bind(&unit.patrimony_tag)
        .bind(&unit.serial_number)
        .bind(unit.status.as_str())
        .bind(unit.physical_condition.as_str())
        .bind(&unit.notes)
        .bind(&unit.acquisition_date)
        .bind(&unit.warranty_expires_at)
        .bind(unit.acquisition_cost_cents)
        .bind(&unit.supplier_id)
        .bind(&unit.invoice_number)
        .bind(unit.origin.as_str())
        .bind(&unit.return_by)
        .bind(unit.usage_hours)
        .bind(&unit.location_note)
        .bind(&unit.batch_id)
        .bind(&unit.container_id)
        .bind(if unit.active { 1i64 } else { 0i64 })
        .bind(&unit.created_at)
        .bind(&unit.updated_at)
        .bind(&unit.deleted_at)
        .bind(&unit.created_by);

        self.execute(query).await.map(|_| ())
    }

    async fn update_unit(&self, unit: &EquipmentUnit) -> Result<()> {
        let query = sqlx::query(
            r#"
            UPDATE equipment_unit
            SET warehouse_id = ?, serial_number = ?, status = ?, physical_condition = ?,
                notes = ?, acquisition_date = ?, warranty_expires_at = ?,
                acquisition_cost_cents = ?, supplier_id = ?, invoice_number = ?,
                origin = ?, return_by = ?, usage_hours = ?, location_note = ?,
                container_id = ?, active = ?, updated_at = ?
            WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
            "#,
        )
        .bind(&unit.warehouse_id)
        .bind(&unit.serial_number)
        .bind(unit.status.as_str())
        .bind(unit.physical_condition.as_str())
        .bind(&unit.notes)
        .bind(&unit.acquisition_date)
        .bind(&unit.warranty_expires_at)
        .bind(unit.acquisition_cost_cents)
        .bind(&unit.supplier_id)
        .bind(&unit.invoice_number)
        .bind(unit.origin.as_str())
        .bind(&unit.return_by)
        .bind(unit.usage_hours)
        .bind(&unit.location_note)
        .bind(&unit.container_id)
        .bind(if unit.active { 1i64 } else { 0i64 })
        .bind(&unit.updated_at)
        .bind(&unit.tenant_id)
        .bind(&unit.id);

        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Unidade física '{}' não encontrada para atualização.",
                unit.id
            )));
        }
        Ok(())
    }

    async fn find_unit_by_id(&self, tenant_id: &str, id: &str) -> Result<Option<EquipmentUnit>> {
        let query = sqlx::query(
            "SELECT * FROM equipment_unit WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(id);

        let maybe_row = self.fetch_optional(query).await?;
        match maybe_row {
            Some(r) => parse_equipment_unit_row(&r).map(Some),
            None => Ok(None),
        }
    }

    async fn find_unit_by_patrimony(
        &self,
        tenant_id: &str,
        tag: &str,
    ) -> Result<Option<EquipmentUnit>> {
        let query = sqlx::query(
            "SELECT * FROM equipment_unit WHERE tenant_id = ? AND patrimony_tag = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(tag);

        let maybe_row = self.fetch_optional(query).await?;
        match maybe_row {
            Some(r) => parse_equipment_unit_row(&r).map(Some),
            None => Ok(None),
        }
    }

    async fn list_units(
        &self,
        tenant_id: &str,
        filter: &EquipmentUnitFilter,
    ) -> Result<Vec<EquipmentUnit>> {
        let mut qb = QueryBuilder::<Sqlite>::new("SELECT * FROM equipment_unit WHERE tenant_id = ");
        qb.push_bind(tenant_id);
        qb.push(" AND deleted_at IS NULL ");

        if let Some(ref mid) = filter.equipment_model_id {
            qb.push(" AND equipment_model_id = ").push_bind(mid);
        }
        if let Some(ref wid) = filter.warehouse_id {
            qb.push(" AND warehouse_id = ").push_bind(wid);
        }
        if let Some(st) = filter.status {
            qb.push(" AND status = ").push_bind(st.as_str());
        }
        if let Some(true) = filter.active_only {
            qb.push(" AND active = 1 ");
        }
        if let Some(ref bid) = filter.batch_id {
            qb.push(" AND batch_id = ").push_bind(bid);
        }
        if let Some(ref cid) = filter.container_id {
            qb.push(" AND container_id = ").push_bind(cid);
        }
        if let Some(ref s) = filter.search {
            let s_trimmed: String = s.chars().take(100).collect();
            let terms: Vec<&str> = s_trimmed.split_whitespace().take(8).collect();
            for term in terms {
                let mut escaped = String::with_capacity(term.len());
                for ch in term.chars() {
                    if matches!(ch, '%' | '_' | '\\') {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                let pattern = format!("%{}%", escaped.to_uppercase());
                qb.push(" AND (patrimony_tag LIKE ");
                qb.push_bind(pattern.clone());
                qb.push(" ESCAPE '\\' OR serial_number LIKE ");
                qb.push_bind(pattern);
                qb.push(" ESCAPE '\\') ");
            }
        }

        qb.push(" ORDER BY patrimony_tag ASC, id ASC LIMIT ");
        let limit = filter.limit.unwrap_or(500).min(500);
        qb.push_bind(limit as i64);

        let query = qb.build();
        let rows = self.fetch_all(query).await?;
        let mut list = Vec::with_capacity(rows.len());
        for r in &rows {
            list.push(parse_equipment_unit_row(r)?);
        }
        Ok(list)
    }

    async fn list_unit_details(
        &self,
        tenant_id: &str,
        filter: &EquipmentUnitFilter,
    ) -> Result<EquipmentUnitListPage> {
        let limit = filter.limit.unwrap_or(50).clamp(1, 100);
        let mut qb = QueryBuilder::<Sqlite>::new(
            r#"
            SELECT u.id, u.tenant_id, u.equipment_model_id, u.warehouse_id, u.patrimony_tag, u.serial_number,
                   u.status, u.physical_condition, u.notes, u.acquisition_date, u.warranty_expires_at,
                   u.acquisition_cost_cents, u.supplier_id, u.invoice_number, u.origin, u.return_by,
                   u.usage_hours, u.location_note, u.batch_id, u.container_id, u.active, u.created_at, u.updated_at, u.deleted_at, u.created_by,
                   m.name AS model_name,
                   w.name AS warehouse_name,
                   COALESCE(ma.thumb_blob_id, ma.blob_id) AS primary_thumb_blob_id
            FROM equipment_unit u
            INNER JOIN equipment_model m ON m.tenant_id = u.tenant_id AND m.id = u.equipment_model_id
            INNER JOIN warehouse w ON w.tenant_id = u.tenant_id AND w.id = u.warehouse_id
            LEFT JOIN equipment_model_media emm
                ON emm.tenant_id = m.tenant_id AND emm.model_id = m.id
               AND emm.is_primary = 1 AND emm.deleted_at IS NULL
            LEFT JOIN media_asset ma
                ON ma.tenant_id = emm.tenant_id AND ma.id = emm.asset_id AND ma.deleted_at IS NULL
            WHERE u.tenant_id = 
            "#,
        );
        qb.push_bind(tenant_id);
        qb.push(" AND u.deleted_at IS NULL ");

        if let Some(ref mid) = filter.equipment_model_id {
            qb.push(" AND u.equipment_model_id = ").push_bind(mid);
        }
        if let Some(ref wid) = filter.warehouse_id {
            qb.push(" AND u.warehouse_id = ").push_bind(wid);
        }
        if let Some(st) = filter.status {
            qb.push(" AND u.status = ").push_bind(st.as_str());
        }
        if let Some(true) = filter.active_only {
            qb.push(" AND u.active = 1 ");
        }
        if let Some(ref bid) = filter.batch_id {
            qb.push(" AND u.batch_id = ").push_bind(bid);
        }
        if let Some(ref cid) = filter.container_id {
            qb.push(" AND u.container_id = ").push_bind(cid);
        }

        // R5: Busca com escape rigoroso de metacaracteres LIKE (%, _, \) e limite de 8 termos
        if let Some(ref s) = filter.search {
            let s_trimmed: String = s.chars().take(100).collect();
            let terms: Vec<&str> = s_trimmed.split_whitespace().take(8).collect();
            for term in terms {
                let mut escaped = String::with_capacity(term.len());
                for ch in term.chars() {
                    if matches!(ch, '%' | '_' | '\\') {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                let pattern = format!("%{}%", escaped.to_uppercase());
                qb.push(" AND (u.patrimony_tag LIKE ");
                qb.push_bind(pattern.clone());
                qb.push(" ESCAPE '\\' OR u.serial_number LIKE ");
                qb.push_bind(pattern.clone());
                qb.push(" ESCAPE '\\' OR UPPER(m.name) LIKE ");
                qb.push_bind(pattern);
                qb.push(" ESCAPE '\\') ");
            }
        }

        // Paginação estável por cursor tupla (patrimony_tag, id)
        if let Some(ref cur_str) = filter.cursor {
            let cur = eventrent_core::domain::inventory::EquipmentUnitCursor::decode(cur_str)?;
            qb.push(" AND (u.patrimony_tag > ");
            qb.push_bind(cur.patrimony_tag.clone());
            qb.push(" OR (u.patrimony_tag = ");
            qb.push_bind(cur.patrimony_tag);
            qb.push(" AND u.id > ");
            qb.push_bind(cur.id);
            qb.push(")) ");
        }

        qb.push(" ORDER BY u.patrimony_tag ASC, u.id ASC LIMIT ");
        qb.push_bind((limit + 1) as i64);

        let query = qb.build();
        let rows = self.fetch_all(query).await?;
        let has_more = rows.len() > limit;
        let take_count = if has_more { limit } else { rows.len() };

        let mut items = Vec::with_capacity(take_count);
        for row in rows.iter().take(take_count) {
            let unit = parse_equipment_unit_row(row)?;
            let model_name: String = row.get("model_name");
            let warehouse_name: String = row.get("warehouse_name");
            let model_thumbnail_url: Option<String> = row.get("primary_thumb_blob_id");

            items.push(EquipmentUnitDetails {
                unit,
                model_name,
                warehouse_name,
                model_thumbnail_url,
            });
        }

        let next_cursor = if has_more {
            if let Some(i) = items.last() {
                Some(
                    eventrent_core::domain::inventory::EquipmentUnitCursor::new(
                        &i.unit.patrimony_tag,
                        &i.unit.id,
                    )
                    .encode()?,
                )
            } else {
                None
            }
        } else {
            None
        };

        Ok(EquipmentUnitListPage {
            items,
            next_cursor,
            has_more,
        })
    }

    async fn count_unit_movements(&self, tenant_id: &str, unit_id: &str) -> Result<i64> {
        let query = sqlx::query(
            "SELECT COUNT(*) AS cnt FROM stock_movement WHERE tenant_id = ? AND equipment_unit_id = ?",
        )
        .bind(tenant_id)
        .bind(unit_id);

        let row = self.fetch_one(query).await?;
        Ok(row.get("cnt"))
    }

    async fn next_patrimony_tag(&self, tenant_id: &str) -> Result<String> {
        let insert_query = sqlx::query(
            r#"
            INSERT INTO equipment_patrimony_seq (tenant_id, last_number)
            VALUES (?, 0)
            ON CONFLICT(tenant_id) DO NOTHING
            "#,
        )
        .bind(tenant_id);
        self.execute(insert_query).await?;

        let update_query = sqlx::query(
            r#"
            UPDATE equipment_patrimony_seq
            SET last_number = last_number + 1
            WHERE tenant_id = ?
            RETURNING last_number
            "#,
        )
        .bind(tenant_id);

        let row = self.fetch_one(update_query).await?;
        let last_num: i64 = row.get("last_number");
        Ok(format_patrimony_tag(last_num))
    }

    async fn delete_unit(&self, tenant_id: &str, id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let query = sqlx::query(
            "UPDATE equipment_unit SET deleted_at = ?, active = 0 WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(&now)
        .bind(tenant_id)
        .bind(id);

        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Unidade '{id}' não encontrada."
            )));
        }
        Ok(())
    }

    // ==========================================
    // 3. STOCK & BALANCES
    // ==========================================

    async fn get_stock_balance(
        &self,
        tenant_id: &str,
        warehouse_id: &str,
        equipment_model_id: &str,
    ) -> Result<Option<StockBalance>> {
        let query = sqlx::query(
            "SELECT * FROM stock_balance WHERE tenant_id = ? AND warehouse_id = ? AND equipment_model_id = ?",
        )
        .bind(tenant_id)
        .bind(warehouse_id)
        .bind(equipment_model_id);

        let maybe_row = self.fetch_optional(query).await?;
        Ok(maybe_row.map(|r| parse_stock_balance_row(&r)))
    }

    async fn list_stock_balances_by_model(
        &self,
        tenant_id: &str,
        equipment_model_id: &str,
    ) -> Result<Vec<StockBalance>> {
        let query = sqlx::query(
            "SELECT * FROM stock_balance WHERE tenant_id = ? AND equipment_model_id = ?",
        )
        .bind(tenant_id)
        .bind(equipment_model_id);

        let rows = self.fetch_all(query).await?;
        Ok(rows.iter().map(parse_stock_balance_row).collect())
    }

    async fn list_stock_balances_by_warehouse(
        &self,
        tenant_id: &str,
        warehouse_id: &str,
    ) -> Result<Vec<StockBalance>> {
        let query =
            sqlx::query("SELECT * FROM stock_balance WHERE tenant_id = ? AND warehouse_id = ?")
                .bind(tenant_id)
                .bind(warehouse_id);

        let rows = self.fetch_all(query).await?;
        Ok(rows.iter().map(parse_stock_balance_row).collect())
    }

    async fn record_stock_movement(&self, movement: &StockMovement) -> Result<()> {
        let now = Utc::now().to_rfc3339();

        // 1. Grava no livro-razão imutável
        let query = sqlx::query(
            r#"
            INSERT INTO stock_movement (
                id, tenant_id, equipment_model_id, equipment_unit_id, from_warehouse_id,
                to_warehouse_id, movement_type, quantity, previous_unit_status, new_unit_status,
                reason, reference_id, performed_by_user_id, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&movement.id)
        .bind(&movement.tenant_id)
        .bind(&movement.equipment_model_id)
        .bind(&movement.equipment_unit_id)
        .bind(&movement.from_warehouse_id)
        .bind(&movement.to_warehouse_id)
        .bind(movement.movement_type.as_str())
        .bind(movement.quantity)
        .bind(movement.previous_unit_status.as_ref().map(|s| s.as_str()))
        .bind(movement.new_unit_status.as_ref().map(|s| s.as_str()))
        .bind(&movement.reason)
        .bind(&movement.reference_id)
        .bind(&movement.performed_by_user_id)
        .bind(&movement.created_at);

        self.execute(query).await?;

        // 2. Calcula efeitos matemáticos no saldo através da função pura canônica do ADR-0018
        let effect = calculate_stock_balance_effect(
            movement.movement_type,
            movement.quantity,
            movement.from_warehouse_id.is_some(),
            movement.to_warehouse_id.is_some(),
            movement.previous_unit_status,
            movement.new_unit_status,
        );

        // A) Origem
        if let Some(ref from_wh) = movement.from_warehouse_id {
            if effect.from_on_hand_delta != 0 || effect.from_maintenance_delta != 0 {
                let sb_id = Uuid::now_v7().to_string();
                let q_upsert = sqlx::query(
                    r#"
                    INSERT INTO stock_balance (id, tenant_id, warehouse_id, equipment_model_id, quantity_on_hand, quantity_maintenance, min_quantity, updated_at)
                    VALUES (?, ?, ?, ?, 0, 0, 0, ?)
                    ON CONFLICT(tenant_id, warehouse_id, equipment_model_id) DO NOTHING
                    "#,
                )
                .bind(&sb_id)
                .bind(&movement.tenant_id)
                .bind(from_wh)
                .bind(&movement.equipment_model_id)
                .bind(&now);
                self.execute(q_upsert).await?;

                let q_update_from = sqlx::query(
                    r#"
                    UPDATE stock_balance
                    SET quantity_on_hand = quantity_on_hand + ?,
                        quantity_maintenance = quantity_maintenance + ?,
                        updated_at = ?
                    WHERE tenant_id = ? AND warehouse_id = ? AND equipment_model_id = ?
                    "#,
                )
                .bind(effect.from_on_hand_delta)
                .bind(effect.from_maintenance_delta)
                .bind(&now)
                .bind(&movement.tenant_id)
                .bind(from_wh)
                .bind(&movement.equipment_model_id);
                self.execute(q_update_from).await?;
            }
        }

        // B) Destino
        if let Some(ref to_wh) = movement.to_warehouse_id {
            if effect.to_on_hand_delta != 0 || effect.to_maintenance_delta != 0 {
                let sb_id = Uuid::now_v7().to_string();
                let q_upsert = sqlx::query(
                    r#"
                    INSERT INTO stock_balance (id, tenant_id, warehouse_id, equipment_model_id, quantity_on_hand, quantity_maintenance, min_quantity, updated_at)
                    VALUES (?, ?, ?, ?, 0, 0, 0, ?)
                    ON CONFLICT(tenant_id, warehouse_id, equipment_model_id) DO NOTHING
                    "#,
                )
                .bind(&sb_id)
                .bind(&movement.tenant_id)
                .bind(to_wh)
                .bind(&movement.equipment_model_id)
                .bind(&now);
                self.execute(q_upsert).await?;

                let q_update_to = sqlx::query(
                    r#"
                    UPDATE stock_balance
                    SET quantity_on_hand = quantity_on_hand + ?,
                        quantity_maintenance = quantity_maintenance + ?,
                        updated_at = ?
                    WHERE tenant_id = ? AND warehouse_id = ? AND equipment_model_id = ?
                    "#,
                )
                .bind(effect.to_on_hand_delta)
                .bind(effect.to_maintenance_delta)
                .bind(&now)
                .bind(&movement.tenant_id)
                .bind(to_wh)
                .bind(&movement.equipment_model_id);
                self.execute(q_update_to).await?;
            }
        }

        Ok(())
    }

    async fn list_stock_movements(
        &self,
        tenant_id: &str,
        filter: &StockMovementFilter,
    ) -> Result<Vec<StockMovement>> {
        let mut qb = QueryBuilder::<Sqlite>::new("SELECT * FROM stock_movement WHERE tenant_id = ");
        qb.push_bind(tenant_id);

        if let Some(ref mid) = filter.equipment_model_id {
            qb.push(" AND equipment_model_id = ").push_bind(mid);
        }
        if let Some(ref uid) = filter.equipment_unit_id {
            qb.push(" AND equipment_unit_id = ").push_bind(uid);
        }
        if let Some(ref wid) = filter.warehouse_id {
            qb.push(" AND (from_warehouse_id = ").push_bind(wid);
            qb.push(" OR to_warehouse_id = ").push_bind(wid).push(") ");
        }
        if let Some(mt) = filter.movement_type {
            qb.push(" AND movement_type = ").push_bind(mt.as_str());
        }

        qb.push(" ORDER BY created_at DESC");
        let limit = filter.limit.unwrap_or(100).min(500);
        qb.push(" LIMIT ").push_bind(limit as i64);

        let query = qb.build();
        let rows = self.fetch_all(query).await?;
        let mut list = Vec::with_capacity(rows.len());
        for r in &rows {
            list.push(parse_stock_movement_row(r)?);
        }
        Ok(list)
    }

    // ==========================================
    // 4. PATRIMONY COUNTERS (ATOMIC SEGMENTED)
    // ==========================================

    async fn reserve_patrimony_block(
        &self,
        tenant_id: &str,
        counter_key: &str,
        count: i64,
    ) -> Result<(i64, i64)> {
        let count_val = count.max(1);
        let now = Utc::now().to_rfc3339();

        // Na primeira reserva da chave "EQ", herda o último número da tabela legada equipment_patrimony_seq
        let init_query = if counter_key == "EQ" {
            sqlx::query(
                r#"
                INSERT INTO patrimony_counter (tenant_id, counter_key, last_number, updated_at)
                VALUES (
                    ?,
                    ?,
                    COALESCE((SELECT last_number FROM equipment_patrimony_seq WHERE tenant_id = ?), 0),
                    ?
                )
                ON CONFLICT (tenant_id, counter_key) DO NOTHING
                "#,
            )
            .bind(tenant_id)
            .bind(counter_key)
            .bind(tenant_id)
            .bind(&now)
        } else {
            sqlx::query(
                r#"
                INSERT INTO patrimony_counter (tenant_id, counter_key, last_number, updated_at)
                VALUES (?, ?, 0, ?)
                ON CONFLICT (tenant_id, counter_key) DO NOTHING
                "#,
            )
            .bind(tenant_id)
            .bind(counter_key)
            .bind(&now)
        };
        self.execute(init_query).await?;

        let inc_query = sqlx::query(
            r#"
            UPDATE patrimony_counter
            SET last_number = last_number + ?, updated_at = ?
            WHERE tenant_id = ? AND counter_key = ?
            RETURNING last_number
            "#,
        )
        .bind(count_val)
        .bind(&now)
        .bind(tenant_id)
        .bind(counter_key);

        let row = self.fetch_one(inc_query).await?;
        let end_seq: i64 = row.get("last_number");
        let start_seq = end_seq - count_val + 1;
        Ok((start_seq, end_seq))
    }

    async fn peek_patrimony_counter(&self, tenant_id: &str, counter_key: &str) -> Result<i64> {
        let query = sqlx::query(
            "SELECT last_number FROM patrimony_counter WHERE tenant_id = ? AND counter_key = ?",
        )
        .bind(tenant_id)
        .bind(counter_key);

        let row = self.fetch_optional(query).await?;
        Ok(row.map(|r| r.get("last_number")).unwrap_or(0))
    }

    // ==========================================
    // 5. UNIT BATCHES
    // ==========================================

    async fn create_unit_batch(&self, batch: &UnitBatch) -> Result<()> {
        let query = sqlx::query(
            r#"
            INSERT INTO unit_batch (
                id, tenant_id, request_id, equipment_model_id, supplier_id, invoice_number,
                acquisition_date, warranty_expires_at, total_cost_cents, cost_price_cents, quantity,
                prefix_applied, notes, created_at, created_by
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&batch.id)
        .bind(&batch.tenant_id)
        .bind(&batch.request_id)
        .bind(&batch.equipment_model_id)
        .bind(&batch.supplier_id)
        .bind(&batch.invoice_number)
        .bind(&batch.acquisition_date)
        .bind(&batch.warranty_expires_at)
        .bind(batch.total_cost_cents)
        .bind(batch.cost_price_cents)
        .bind(batch.quantity)
        .bind(&batch.prefix_applied)
        .bind(&batch.notes)
        .bind(&batch.created_at)
        .bind(&batch.created_by);

        self.execute(query).await.map(|_| ())
    }

    async fn find_unit_batch_by_id(&self, tenant_id: &str, id: &str) -> Result<Option<UnitBatch>> {
        let query = sqlx::query("SELECT * FROM unit_batch WHERE tenant_id = ? AND id = ?")
            .bind(tenant_id)
            .bind(id);

        let maybe_row = self.fetch_optional(query).await?;
        Ok(maybe_row.map(|r| parse_unit_batch_row(&r)))
    }

    async fn find_unit_batch_by_request_id(
        &self,
        tenant_id: &str,
        request_id: &str,
    ) -> Result<Option<UnitBatch>> {
        let query = sqlx::query("SELECT * FROM unit_batch WHERE tenant_id = ? AND request_id = ?")
            .bind(tenant_id)
            .bind(request_id);

        let maybe_row = self.fetch_optional(query).await?;
        Ok(maybe_row.map(|r| parse_unit_batch_row(&r)))
    }

    async fn list_unit_batches(
        &self,
        tenant_id: &str,
        filter: &UnitBatchFilter,
    ) -> Result<Vec<UnitBatchDetails>> {
        let mut qb = QueryBuilder::<Sqlite>::new(
            r#"
            SELECT b.*,
                   m.name AS model_name,
                   c.name AS supplier_name,
                   (SELECT COUNT(*) FROM equipment_unit u WHERE u.tenant_id = b.tenant_id AND u.batch_id = b.id AND u.deleted_at IS NULL) AS units_count
            FROM unit_batch b
            INNER JOIN equipment_model m ON m.tenant_id = b.tenant_id AND m.id = b.equipment_model_id
            LEFT JOIN customer c ON c.tenant_id = b.tenant_id AND c.id = b.supplier_id
            WHERE b.tenant_id = 
            "#,
        );
        qb.push_bind(tenant_id);

        if let Some(ref mid) = filter.equipment_model_id {
            qb.push(" AND b.equipment_model_id = ").push_bind(mid);
        }
        if let Some(ref sid) = filter.supplier_id {
            qb.push(" AND b.supplier_id = ").push_bind(sid);
        }
        if let Some(ref q) = filter.query {
            let pattern = format!("%{}%", q.trim());
            qb.push(" AND (b.prefix_applied LIKE ")
                .push_bind(pattern.clone());
            qb.push(" OR b.invoice_number LIKE ")
                .push_bind(pattern)
                .push(") ");
        }

        qb.push(" ORDER BY b.created_at DESC");
        let limit = filter.limit.unwrap_or(50).min(200);
        qb.push(" LIMIT ").push_bind(limit as i64);
        if let Some(offset) = filter.offset {
            qb.push(" OFFSET ").push_bind(offset as i64);
        }

        let query = qb.build();
        let rows = self.fetch_all(query).await?;
        let mut list = Vec::with_capacity(rows.len());
        for row in rows {
            let batch = parse_unit_batch_row(&row);
            let model_name: String = row.get("model_name");
            let supplier_name: Option<String> = row.get("supplier_name");
            let units_count: i64 = row.get("units_count");
            list.push(UnitBatchDetails {
                batch,
                model_name,
                supplier_name,
                units_count,
            });
        }
        Ok(list)
    }

    // ==========================================
    // 6. EQUIPMENT CONTAINERS
    // ==========================================

    async fn create_container(&self, container: &EquipmentContainer) -> Result<()> {
        let query = sqlx::query(
            r#"
            INSERT INTO equipment_container (
                id, tenant_id, code, name, container_type, status, capacity, current_warehouse_id, notes, created_at, updated_at, deleted_at, created_by
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&container.id)
        .bind(&container.tenant_id)
        .bind(&container.code)
        .bind(&container.name)
        .bind(container.container_type.as_str())
        .bind(container.status.as_str())
        .bind(container.capacity)
        .bind(&container.current_warehouse_id)
        .bind(&container.notes)
        .bind(&container.created_at)
        .bind(&container.updated_at)
        .bind(&container.deleted_at)
        .bind(&container.created_by);

        self.execute(query).await.map(|_| ())
    }

    async fn update_container(&self, container: &EquipmentContainer) -> Result<()> {
        let query = sqlx::query(
            r#"
            UPDATE equipment_container
            SET code = ?, name = ?, container_type = ?, status = ?, capacity = ?, current_warehouse_id = ?, notes = ?, updated_at = ?
            WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
            "#,
        )
        .bind(&container.code)
        .bind(&container.name)
        .bind(container.container_type.as_str())
        .bind(container.status.as_str())
        .bind(container.capacity)
        .bind(&container.current_warehouse_id)
        .bind(&container.notes)
        .bind(&container.updated_at)
        .bind(&container.tenant_id)
        .bind(&container.id);

        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Contêiner '{}' não encontrado.",
                container.id
            )));
        }
        Ok(())
    }

    async fn delete_container(&self, tenant_id: &str, id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let query = sqlx::query(
            "UPDATE equipment_container SET status = 'decommissioned', deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(&now)
        .bind(&now)
        .bind(tenant_id)
        .bind(id);

        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Contêiner '{id}' não encontrado."
            )));
        }

        Ok(())
    }

    async fn find_container_by_id(
        &self,
        tenant_id: &str,
        id: &str,
    ) -> Result<Option<EquipmentContainer>> {
        let query = sqlx::query(
            "SELECT * FROM equipment_container WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(id);

        let maybe_row = self.fetch_optional(query).await?;
        match maybe_row {
            Some(r) => parse_equipment_container_row(&r).map(Some),
            None => Ok(None),
        }
    }

    async fn find_container_by_code(
        &self,
        tenant_id: &str,
        code: &str,
    ) -> Result<Option<EquipmentContainer>> {
        let query = sqlx::query(
            "SELECT * FROM equipment_container WHERE tenant_id = ? AND code = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(code);

        let maybe_row = self.fetch_optional(query).await?;
        match maybe_row {
            Some(r) => parse_equipment_container_row(&r).map(Some),
            None => Ok(None),
        }
    }

    async fn list_containers(
        &self,
        tenant_id: &str,
        warehouse_id: Option<&str>,
    ) -> Result<Vec<EquipmentContainerWithCount>> {
        let mut qb = QueryBuilder::<Sqlite>::new(
            r#"
            SELECT c.*,
                   w.name AS warehouse_name,
                   (SELECT COUNT(*) FROM equipment_unit u WHERE u.tenant_id = c.tenant_id AND u.container_id = c.id AND u.deleted_at IS NULL) AS units_count
            FROM equipment_container c
            INNER JOIN warehouse w ON w.tenant_id = c.tenant_id AND w.id = c.current_warehouse_id
            WHERE c.tenant_id = 
            "#,
        );
        qb.push_bind(tenant_id);
        qb.push(" AND c.deleted_at IS NULL ");

        if let Some(wid) = warehouse_id {
            qb.push(" AND c.current_warehouse_id = ").push_bind(wid);
        }

        qb.push(" ORDER BY c.code ASC ");
        let query = qb.build();
        let rows = self.fetch_all(query).await?;
        let mut list = Vec::with_capacity(rows.len());
        for row in rows {
            let container = parse_equipment_container_row(&row)?;
            let warehouse_name: String = row.get("warehouse_name");
            let units_count: i64 = row.get("units_count");
            list.push(EquipmentContainerWithCount {
                container,
                warehouse_name,
                units_count,
            });
        }
        Ok(list)
    }

    async fn count_container_units(&self, tenant_id: &str, container_id: &str) -> Result<i64> {
        let query = sqlx::query(
            "SELECT COUNT(*) AS cnt FROM equipment_unit WHERE tenant_id = ? AND container_id = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(container_id);

        let row = self.fetch_one(query).await?;
        Ok(row.get("cnt"))
    }

    async fn list_container_units(
        &self,
        tenant_id: &str,
        container_id: &str,
    ) -> Result<Vec<EquipmentUnit>> {
        let query = sqlx::query(
            "SELECT * FROM equipment_unit WHERE tenant_id = ? AND container_id = ? AND deleted_at IS NULL ORDER BY patrimony_tag ASC",
        )
        .bind(tenant_id)
        .bind(container_id);

        let rows = self.fetch_all(query).await?;
        let mut list = Vec::with_capacity(rows.len());
        for r in rows {
            list.push(parse_equipment_unit_row(&r)?);
        }
        Ok(list)
    }

    async fn set_unit_container(
        &self,
        tenant_id: &str,
        unit_id: &str,
        container_id: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let query = sqlx::query(
            "UPDATE equipment_unit SET container_id = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(container_id)
        .bind(&now)
        .bind(tenant_id)
        .bind(unit_id);

        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Unidade '{unit_id}' não encontrada."
            )));
        }
        Ok(())
    }

    async fn transfer_container_and_units(
        &self,
        tenant_id: &str,
        container_id: &str,
        to_warehouse_id: &str,
        movements: &[StockMovement],
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();

        let q_cont = sqlx::query(
            "UPDATE equipment_container SET current_warehouse_id = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(to_warehouse_id)
        .bind(&now)
        .bind(tenant_id)
        .bind(container_id);
        self.execute(q_cont).await?;

        let q_units = sqlx::query(
            "UPDATE equipment_unit SET warehouse_id = ?, updated_at = ? WHERE tenant_id = ? AND container_id = ? AND deleted_at IS NULL",
        )
        .bind(to_warehouse_id)
        .bind(&now)
        .bind(tenant_id)
        .bind(container_id);
        self.execute(q_units).await?;

        for m in movements {
            self.record_stock_movement(m).await?;
        }

        Ok(())
    }

    // ==========================================
    // 7. LABEL TEMPLATES
    // ==========================================

    async fn create_label_template(&self, template: &LabelTemplate) -> Result<()> {
        let layout_fields_json = serde_json::to_string(&template.layout_fields).map_err(|e| {
            CoreError::Validation(format!("Falha ao serializar campos de layout: {e}"))
        })?;
        let query = sqlx::query(
            r#"
            INSERT INTO label_template (
                id, tenant_id, name, description, media_type, width_mm, height_mm, columns, rows,
                horizontal_pitch_mm, vertical_pitch_mm, top_margin_mm, left_margin_mm,
                include_barcode, barcode_type, include_qr, include_logo, include_model_name,
                include_serial_number, layout_fields_json, is_default, active, created_at, updated_at, deleted_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&template.id)
        .bind(&template.tenant_id)
        .bind(&template.name)
        .bind(&template.description)
        .bind(template.media_type.as_str())
        .bind(template.width_mm)
        .bind(template.height_mm)
        .bind(template.columns)
        .bind(template.rows)
        .bind(template.horizontal_pitch_mm)
        .bind(template.vertical_pitch_mm)
        .bind(template.top_margin_mm)
        .bind(template.left_margin_mm)
        .bind(if template.include_barcode { 1i64 } else { 0i64 })
        .bind(template.barcode_type.as_str())
        .bind(if template.include_qr { 1i64 } else { 0i64 })
        .bind(if template.include_logo { 1i64 } else { 0i64 })
        .bind(if template.include_model_name { 1i64 } else { 0i64 })
        .bind(if template.include_serial_number { 1i64 } else { 0i64 })
        .bind(&layout_fields_json)
        .bind(if template.is_default { 1i64 } else { 0i64 })
        .bind(if template.active { 1i64 } else { 0i64 })
        .bind(&template.created_at)
        .bind(&template.updated_at)
        .bind(&template.deleted_at);

        self.execute(query).await.map(|_| ())
    }

    async fn update_label_template(&self, template: &LabelTemplate) -> Result<()> {
        let layout_fields_json = serde_json::to_string(&template.layout_fields).map_err(|e| {
            CoreError::Validation(format!("Falha ao serializar campos de layout: {e}"))
        })?;
        let query = sqlx::query(
            r#"
            UPDATE label_template
            SET name = ?, description = ?, media_type = ?, width_mm = ?, height_mm = ?, columns = ?, rows = ?,
                horizontal_pitch_mm = ?, vertical_pitch_mm = ?, top_margin_mm = ?, left_margin_mm = ?,
                include_barcode = ?, barcode_type = ?, include_qr = ?, include_logo = ?,
                include_model_name = ?, include_serial_number = ?, layout_fields_json = ?, is_default = ?, active = ?, updated_at = ?
            WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
            "#,
        )
        .bind(&template.name)
        .bind(&template.description)
        .bind(template.media_type.as_str())
        .bind(template.width_mm)
        .bind(template.height_mm)
        .bind(template.columns)
        .bind(template.rows)
        .bind(template.horizontal_pitch_mm)
        .bind(template.vertical_pitch_mm)
        .bind(template.top_margin_mm)
        .bind(template.left_margin_mm)
        .bind(if template.include_barcode { 1i64 } else { 0i64 })
        .bind(template.barcode_type.as_str())
        .bind(if template.include_qr { 1i64 } else { 0i64 })
        .bind(if template.include_logo { 1i64 } else { 0i64 })
        .bind(if template.include_model_name { 1i64 } else { 0i64 })
        .bind(if template.include_serial_number { 1i64 } else { 0i64 })
        .bind(&layout_fields_json)
        .bind(if template.is_default { 1i64 } else { 0i64 })
        .bind(if template.active { 1i64 } else { 0i64 })
        .bind(&template.updated_at)
        .bind(&template.tenant_id)
        .bind(&template.id);

        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Template de etiqueta '{}' não encontrado.",
                template.id
            )));
        }
        Ok(())
    }

    async fn delete_label_template(&self, tenant_id: &str, id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let query = sqlx::query("UPDATE label_template SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL")
            .bind(&now)
            .bind(&now)
            .bind(tenant_id)
            .bind(id);
        let rows = self.execute(query).await?;
        if rows.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!(
                "Template de etiqueta '{id}' não encontrado."
            )));
        }
        Ok(())
    }

    async fn find_label_template_by_id(
        &self,
        tenant_id: &str,
        id: &str,
    ) -> Result<Option<LabelTemplate>> {
        let query = sqlx::query(
            "SELECT * FROM label_template WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(tenant_id)
        .bind(id);

        let maybe_row = self.fetch_optional(query).await?;
        match maybe_row {
            Some(r) => parse_label_template_row(&r).map(Some),
            None => Ok(None),
        }
    }

    async fn get_default_label_template(&self, tenant_id: &str) -> Result<Option<LabelTemplate>> {
        let query =
            sqlx::query("SELECT * FROM label_template WHERE tenant_id = ? AND is_default = 1 AND deleted_at IS NULL LIMIT 1")
                .bind(tenant_id);

        let maybe_row = self.fetch_optional(query).await?;
        match maybe_row {
            Some(r) => parse_label_template_row(&r).map(Some),
            None => Ok(None),
        }
    }

    async fn list_label_templates(&self, tenant_id: &str) -> Result<Vec<LabelTemplate>> {
        let query = sqlx::query(
            "SELECT * FROM label_template WHERE tenant_id = ? AND deleted_at IS NULL ORDER BY is_default DESC, name ASC",
        )
        .bind(tenant_id);

        let rows = self.fetch_all(query).await?;
        let mut list = Vec::with_capacity(rows.len());
        for r in rows {
            list.push(parse_label_template_row(&r)?);
        }
        Ok(list)
    }

    // ==========================================
    // 8. LABEL PRINT LOGS
    // ==========================================

    async fn count_existing_units_by_ids(
        &self,
        tenant_id: &str,
        unit_ids: &[String],
    ) -> Result<i64> {
        if unit_ids.is_empty() {
            return Ok(0);
        }
        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT COUNT(*) AS cnt FROM equipment_unit WHERE tenant_id = ",
        );
        qb.push_bind(tenant_id);
        qb.push(" AND deleted_at IS NULL AND id IN (");
        {
            let mut separated = qb.separated(", ");
            for uid in unit_ids {
                separated.push_bind(uid);
            }
        }
        qb.push(")");

        let row = self.fetch_one(qb.build()).await?;
        Ok(row.get("cnt"))
    }

    async fn record_label_print_log(&self, log: &LabelPrintLog) -> Result<()> {
        let query = sqlx::query(
            r#"
            INSERT INTO label_print_log (
                id, tenant_id, template_id, unit_ids_json, batch_id, reprint_of,
                total_printed, printed_by, printed_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&log.id)
        .bind(&log.tenant_id)
        .bind(&log.template_id)
        .bind(&log.unit_ids_json)
        .bind(&log.batch_id)
        .bind(&log.reprint_of)
        .bind(log.total_printed)
        .bind(&log.printed_by)
        .bind(&log.printed_at);

        self.execute(query).await.map(|_| ())
    }

    async fn find_label_print_log_by_id(
        &self,
        tenant_id: &str,
        id: &str,
    ) -> Result<Option<LabelPrintLog>> {
        let query = sqlx::query("SELECT * FROM label_print_log WHERE tenant_id = ? AND id = ?")
            .bind(tenant_id)
            .bind(id);
        let maybe_row = self.fetch_optional(query).await?;
        match maybe_row {
            Some(r) => parse_label_print_log_row(&r).map(Some),
            None => Ok(None),
        }
    }

    async fn list_label_print_logs(
        &self,
        tenant_id: &str,
        limit: usize,
    ) -> Result<Vec<LabelPrintLog>> {
        let lim = limit.clamp(1, 200) as i64;
        let query = sqlx::query(
            "SELECT * FROM label_print_log WHERE tenant_id = ? ORDER BY printed_at DESC LIMIT ?",
        )
        .bind(tenant_id)
        .bind(lim);

        let rows = self.fetch_all(query).await?;
        let mut list = Vec::with_capacity(rows.len());
        for r in rows {
            list.push(parse_label_print_log_row(&r)?);
        }
        Ok(list)
    }
}
