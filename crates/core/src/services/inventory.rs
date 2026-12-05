use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::domain::catalog::ControlMode;
use crate::domain::inventory::*;
use crate::domain::labels::*;
use crate::domain::permission::{
    PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ, PERM_SETTINGS_MANAGE, PERM_SETTINGS_READ,
};
use crate::domain::settings::TenantSetting;
use crate::domain::user::SessionInfo;
use crate::error::{CoreError, Result};
use crate::services::{build_audit_entry, CoreServices};
use crate::store::{CatalogStore, TenantSettingStore};

struct ResolvedLabelScheme {
    parsed_pattern: LabelPattern,
    counter_key: String,
    prefix: String,
    category_code: Option<String>,
    model_code: Option<String>,
    year: i32,
}

impl ResolvedLabelScheme {
    fn as_context(&self) -> LabelPatternContext<'_> {
        LabelPatternContext {
            prefix: Some(&self.prefix),
            category_code: self.category_code.as_deref(),
            model_code: self.model_code.as_deref(),
            year: Some(self.year),
        }
    }
}

async fn load_label_settings_from_store(
    settings_store: &dyn TenantSettingStore,
    tenant_id: &str,
) -> Result<LabelSettings> {
    let rows = settings_store
        .get_many(
            tenant_id,
            &[SETTING_LABEL_DEFAULT_PATTERN, SETTING_LABEL_DEFAULT_PREFIX],
        )
        .await?;

    let mut result = LabelSettings::default();
    let mut latest_updated: Option<String> = None;

    for row in rows {
        match row.setting_key.as_str() {
            SETTING_LABEL_DEFAULT_PATTERN => {
                if LabelPattern::parse(&row.setting_value).is_ok() {
                    result.default_pattern = row.setting_value.trim().to_string();
                }
            }
            SETTING_LABEL_DEFAULT_PREFIX => {
                if let Ok(valid) = validate_label_code(&row.setting_value) {
                    result.default_prefix = valid;
                }
            }
            _ => continue,
        }
        if latest_updated
            .as_deref()
            .map(|cur| row.updated_at.as_str() > cur)
            .unwrap_or(true)
        {
            latest_updated = Some(row.updated_at);
        }
    }
    result.updated_at = latest_updated;
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
async fn resolve_label_scheme(
    settings_store: &dyn TenantSettingStore,
    catalog_store: &dyn CatalogStore,
    tenant_id: &str,
    pattern_override: Option<&str>,
    prefix_override: Option<&str>,
    category_id: Option<&str>,
    model_id: Option<&str>,
    category_code_override: Option<&str>,
    model_code_override: Option<&str>,
) -> Result<ResolvedLabelScheme> {
    let label_settings = load_label_settings_from_store(settings_store, tenant_id).await?;

    let model = match model_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(mid) => Some(
            catalog_store
                .find_model_by_id(tenant_id, mid)
                .await?
                .ok_or_else(|| {
                    CoreError::NotFound("Modelo de equipamento não encontrado.".to_string())
                })?,
        ),
        None => None,
    };

    // Percorre a categoria do modelo (ou category_id informado) subindo ancestrais
    // para encontrar padrão e código curto herdados.
    let mut current_cat_id: Option<String> = category_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| model.as_ref().map(|m| m.category_id.clone()));

    let mut inherited_cat_pattern: Option<String> = None;
    let mut inherited_cat_code: Option<String> = None;
    let mut visited = std::collections::HashSet::<String>::new();

    for _ in 0..10 {
        let Some(cid) = current_cat_id.take() else {
            break;
        };
        if !visited.insert(cid.clone()) {
            break;
        }
        if let Some(cat) = catalog_store.find_category_by_id(tenant_id, &cid).await? {
            if inherited_cat_pattern.is_none() {
                if let Some(ref lp) = cat.label_pattern {
                    let trimmed = lp.trim();
                    if !trimmed.is_empty() {
                        inherited_cat_pattern = Some(trimmed.to_string());
                    }
                }
            }
            if inherited_cat_code.is_none() {
                if let Some(ref lc) = cat.label_code {
                    let trimmed = lc.trim();
                    if !trimmed.is_empty() {
                        inherited_cat_code = Some(trimmed.to_string());
                    }
                }
            }
            if inherited_cat_pattern.is_some() && inherited_cat_code.is_some() {
                break;
            }
            current_cat_id = cat.parent_id;
        }
    }

    // Hierarquia completa: override do lote/prévia -> modelo -> categoria (ou ancestral) -> empresa (tenant_setting)
    let clean_override = pattern_override.map(str::trim).filter(|s| !s.is_empty());
    let model_pattern = model
        .as_ref()
        .and_then(|m| m.label_pattern.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let raw_pattern = clean_override
        .or(model_pattern)
        .or(inherited_cat_pattern.as_deref())
        .unwrap_or(label_settings.default_pattern.as_str());

    let parsed_pattern = LabelPattern::parse(raw_pattern)?;

    let prefix = match prefix_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => validate_label_code(&p.to_uppercase())?,
        None => label_settings.default_prefix.clone(),
    };

    let category_code = match category_code_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(c) => Some(validate_label_code(&c.to_uppercase())?),
        None => inherited_cat_code,
    };

    let model_code = match model_code_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) => Some(validate_label_code(&m.to_uppercase())?),
        None => model
            .as_ref()
            .and_then(|m| m.label_code.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };

    if parsed_pattern.uses_category_token() && category_code.is_none() {
        return Err(CoreError::Validation(
            "O padrão de etiqueta usa {CAT}, mas não há código curto (label_code) definido na categoria. Cadastre um código curto em Catálogo > Categorias ou altere o padrão."
                .to_string(),
        ));
    }

    if parsed_pattern.uses_model_token() && model_code.is_none() {
        return Err(CoreError::Validation(
            "O padrão de etiqueta usa {MODELO}, mas não há código curto (label_code) definido no modelo. Cadastre um código curto no modelo ou altere o padrão."
                .to_string(),
        ));
    }

    let year = Utc::now()
        .format("%Y")
        .to_string()
        .parse::<i32>()
        .unwrap_or(2026);

    let ctx = LabelPatternContext {
        prefix: Some(&prefix),
        category_code: category_code.as_deref(),
        model_code: model_code.as_deref(),
        year: Some(year),
    };
    let counter_key = parsed_pattern.resolve_counter_key(&ctx);

    Ok(ResolvedLabelScheme {
        parsed_pattern,
        counter_key,
        prefix,
        category_code,
        model_code,
        year,
    })
}

impl CoreServices {
    // ==========================================
    // 1. DEPÓSITOS (Warehouses)
    // ==========================================

    pub async fn list_warehouses(
        &self,
        session: &SessionInfo,
        include_inactive: bool,
    ) -> Result<Vec<Warehouse>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .list_warehouses(&session.tenant_id, include_inactive)
            .await
    }

    pub async fn get_warehouse(&self, session: &SessionInfo, id: &str) -> Result<Warehouse> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .find_warehouse_by_id(&session.tenant_id, id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Depósito '{id}' não encontrado.")))
    }

    pub async fn create_warehouse(
        &self,
        session: &SessionInfo,
        input: &CreateWarehouseInput,
    ) -> Result<Warehouse> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        validate_warehouse_input(&input.name, &input.code)?;

        let now = Utc::now().to_rfc3339();
        let code = input.code.trim().to_uppercase();
        let warehouse = Warehouse {
            id: Uuid::now_v7().to_string(),
            tenant_id: session.tenant_id.clone(),
            name: input.name.trim().to_string(),
            code: code.clone(),
            description: input.description.as_ref().map(|d| d.trim().to_string()),
            address_line1: input.address_line1.as_ref().map(|a| a.trim().to_string()),
            address_line2: input.address_line2.as_ref().map(|a| a.trim().to_string()),
            city: input.city.as_ref().map(|c| c.trim().to_string()),
            state: input.state.as_ref().map(|s| s.trim().to_uppercase()),
            postal_code: input.postal_code.as_ref().map(|p| p.trim().to_string()),
            is_default: input.is_default.unwrap_or(false),
            active: true,
            created_at: now.clone(),
            updated_at: now,
            deleted_at: None,
            created_by: Some(session.user_id.clone()),
        };

        let session_clone = session.clone();
        let wh_clone = warehouse.clone();
        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let wh = wh_clone.clone();
            Box::pin(async move {
                if let Some(existing) = stores
                    .inventory()
                    .find_warehouse_by_code(&session.tenant_id, &wh.code)
                    .await?
                {
                    if existing.deleted_at.is_none() {
                        return Err(CoreError::Conflict(format!(
                            "Já existe um depósito com o código '{}'.",
                            wh.code
                        )));
                    }
                }

                let mut wh_insert = wh.clone();
                if wh.is_default {
                    wh_insert.is_default = false;
                }
                stores.inventory().create_warehouse(&wh_insert).await?;

                if wh.is_default {
                    stores
                        .inventory()
                        .set_default_warehouse(&session.tenant_id, &wh.id)
                        .await?;
                }

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "inventory.warehouse.created",
                    "warehouse",
                    &wh.id,
                    &format!("Depósito '{}' ({}) criado", wh.name, wh.code),
                );
                stores.audit().append(&audit).await?;

                Ok(())
            })
        })
        .await?;

        Ok(warehouse)
    }

    pub async fn update_warehouse(
        &self,
        session: &SessionInfo,
        id: &str,
        input: &UpdateWarehouseInput,
    ) -> Result<Warehouse> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        validate_warehouse_input(&input.name, &input.code)?;

        let session_clone = session.clone();
        let target_id = id.to_string();
        let input_clone = input.clone();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let id = target_id.clone();
            let inp = input_clone.clone();
            Box::pin(async move {
                let existing = stores
                    .inventory()
                    .find_warehouse_by_id(&session.tenant_id, &id)
                    .await?
                    .ok_or_else(|| CoreError::NotFound(format!("Depósito '{id}' não encontrado.")))?;

                if existing.updated_at != inp.expected_updated_at {
                    return Err(CoreError::Conflict(
                        "O depósito foi modificado por outro usuário. Recarregue os dados e tente novamente."
                            .to_string(),
                    ));
                }

                let new_code = inp.code.trim().to_uppercase();
                if new_code != existing.code {
                    if let Some(other) = stores
                        .inventory()
                        .find_warehouse_by_code(&session.tenant_id, &new_code)
                        .await?
                    {
                        if other.id != existing.id && other.deleted_at.is_none() {
                            return Err(CoreError::Conflict(format!(
                                "Já existe outro depósito com o código '{new_code}'."
                            )));
                        }
                    }
                }

                let was_active = existing.active;
                let mut updated = existing;
                updated.name = inp.name.trim().to_string();
                updated.code = new_code;
                updated.description = inp.description.as_ref().map(|d| d.trim().to_string());
                updated.address_line1 = inp.address_line1.as_ref().map(|a| a.trim().to_string());
                updated.address_line2 = inp.address_line2.as_ref().map(|a| a.trim().to_string());
                updated.city = inp.city.as_ref().map(|c| c.trim().to_string());
                updated.state = inp.state.as_ref().map(|s| s.trim().to_uppercase());
                updated.postal_code = inp.postal_code.as_ref().map(|p| p.trim().to_string());
                if let Some(act) = inp.active {
                    if updated.is_default && !act {
                        return Err(CoreError::Conflict(
                            "Não é possível inativar o depósito padrão do tenant.".to_string(),
                        ));
                    }
                    updated.active = act;
                }
                updated.updated_at = Utc::now().to_rfc3339();

                stores.inventory().update_warehouse(&updated).await?;

                let action = if updated.active != was_active {
                    if updated.active {
                        "inventory.warehouse.activated"
                    } else {
                        "inventory.warehouse.deactivated"
                    }
                } else {
                    "inventory.warehouse.updated"
                };

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    action,
                    "warehouse",
                    &updated.id,
                    &format!("Depósito '{}' ({}) atualizado", updated.name, updated.code),
                );
                stores.audit().append(&audit).await?;

                Ok(updated)
            })
        })
        .await
    }

    pub async fn set_default_warehouse(&self, session: &SessionInfo, id: &str) -> Result<()> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let session_clone = session.clone();
        let target_id = id.to_string();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let wh_id = target_id.clone();
            Box::pin(async move {
                let wh = stores
                    .inventory()
                    .find_warehouse_by_id(&session.tenant_id, &wh_id)
                    .await?
                    .ok_or_else(|| {
                        CoreError::NotFound(format!("Depósito '{wh_id}' não encontrado."))
                    })?;

                if !wh.active {
                    return Err(CoreError::Validation(
                        "Um depósito inativo não pode ser definido como padrão.".to_string(),
                    ));
                }

                stores
                    .inventory()
                    .set_default_warehouse(&session.tenant_id, &wh_id)
                    .await?;

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "inventory.warehouse.default_set",
                    "warehouse",
                    &wh_id,
                    &format!("Depósito '{}' ({}) definido como padrão", wh.name, wh.code),
                );
                stores.audit().append(&audit).await?;

                Ok(())
            })
        })
        .await
    }

    pub async fn delete_warehouse(&self, session: &SessionInfo, id: &str) -> Result<()> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let session_clone = session.clone();
        let target_id = id.to_string();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let wh_id = target_id.clone();
            Box::pin(async move {
                let wh = stores
                    .inventory()
                    .find_warehouse_by_id(&session.tenant_id, &wh_id)
                    .await?
                    .ok_or_else(|| CoreError::NotFound(format!("Depósito '{wh_id}' não encontrado.")))?;

                if wh.is_default {
                    return Err(CoreError::Conflict(
                        "O depósito padrão do tenant não pode ser excluído.".to_string(),
                    ));
                }

                let balances = stores
                    .inventory()
                    .list_stock_balances_by_warehouse(&session.tenant_id, &wh_id)
                    .await?;
                let total_items: i64 = balances
                    .iter()
                    .map(|b| b.quantity_on_hand + b.quantity_maintenance)
                    .sum();
                if total_items > 0 {
                    return Err(CoreError::Conflict(
                        "Não é possível excluir depósito com itens em estoque. Efetue transferência prévia ou inative-o."
                            .to_string(),
                    ));
                }

                let units = stores
                    .inventory()
                    .list_units(
                        &session.tenant_id,
                        &EquipmentUnitFilter {
                            warehouse_id: Some(wh_id.clone()),
                            ..Default::default()
                        },
                    )
                    .await?;
                if !units.is_empty() {
                    return Err(CoreError::Conflict(
                        "Não é possível excluir depósito com unidades físicas associadas."
                            .to_string(),
                    ));
                }

                stores
                    .inventory()
                    .delete_warehouse(&session.tenant_id, &wh_id)
                    .await?;

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "inventory.warehouse.deleted",
                    "warehouse",
                    &wh_id,
                    &format!("Depósito '{}' ({}) excluído", wh.name, wh.code),
                );
                stores.audit().append(&audit).await?;

                Ok(())
            })
        })
        .await
    }

    // ==========================================
    // 2. UNIDADES FÍSICAS (Equipment Units)
    // ==========================================

    pub async fn list_equipment_units(
        &self,
        session: &SessionInfo,
        filter: &EquipmentUnitFilter,
    ) -> Result<EquipmentUnitListPage> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        crate::services::validate_search_query_limits(filter.search.as_deref())?;
        if let Some(l) = filter.limit {
            if l > 500 {
                return Err(CoreError::Validation(
                    "Limite de itens não pode exceder 500.".to_string(),
                ));
            }
        }
        let mut page = self
            .stores
            .inventory
            .list_unit_details(&session.tenant_id, filter)
            .await?;

        for item in &mut page.items {
            sanitize_unit_financials(&mut item.unit, session);
        }

        Ok(page)
    }

    pub async fn get_equipment_unit(
        &self,
        session: &SessionInfo,
        id: &str,
    ) -> Result<EquipmentUnitDetails> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        let mut unit = self
            .stores
            .inventory
            .find_unit_by_id(&session.tenant_id, id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Unidade física '{id}' não encontrada.")))?;

        let model = self
            .stores
            .catalog
            .find_model_by_id(&session.tenant_id, &unit.equipment_model_id)
            .await?;
        let model_name = model
            .as_ref()
            .map(|m| m.name.clone())
            .unwrap_or_else(|| "Modelo desconhecido".to_string());

        let warehouse_name = self
            .stores
            .inventory
            .find_warehouse_by_id(&session.tenant_id, &unit.warehouse_id)
            .await?
            .map(|w| w.name)
            .unwrap_or_else(|| "Depósito desconhecido".to_string());

        sanitize_unit_financials(&mut unit, session);

        Ok(EquipmentUnitDetails {
            unit,
            model_name,
            warehouse_name,
            model_thumbnail_url: None,
        })
    }

    pub async fn create_equipment_unit(
        &self,
        session: &SessionInfo,
        input: &CreateEquipmentUnitInput,
    ) -> Result<EquipmentUnit> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let origin = input.origin.unwrap_or(UnitOrigin::Own);
        validate_equipment_unit_input(
            &input.equipment_model_id,
            input.serial_number.as_deref(),
            input.notes.as_deref(),
            origin,
            input.supplier_id.as_deref(),
            input.acquisition_date.as_deref(),
            input.warranty_expires_at.as_deref(),
            input.return_by.as_deref(),
            input.acquisition_cost_cents,
            input.location_note.as_deref(),
            input.invoice_number.as_deref(),
        )?;

        validate_financial_mutation_permissions(
            session,
            input.acquisition_cost_cents,
            input.supplier_id.as_deref(),
            input.invoice_number.as_deref(),
        )?;

        if origin == UnitOrigin::ThirdParty {
            let sup_empty = input
                .supplier_id
                .as_ref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true);
            let ret_empty = input
                .return_by
                .as_ref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true);
            if sup_empty || ret_empty {
                return Err(CoreError::Validation(
                    "Unidades de terceiros exigem obrigatoriamente o fornecedor e a data prevista de devolução."
                        .to_string(),
                ));
            }
        }

        let session_clone = session.clone();
        let input_clone = input.clone();

        let mut unit = self
            .run_transaction(|stores| {
                let session = session_clone.clone();
                let inp = input_clone.clone();
                Box::pin(async move {
                    let model = stores
                        .catalog()
                        .find_model_by_id(&session.tenant_id, &inp.equipment_model_id)
                        .await?
                        .ok_or_else(|| {
                            CoreError::NotFound("Modelo de equipamento não encontrado.".to_string())
                        })?;

                    if model.deleted_at.is_some() || !model.active {
                        return Err(CoreError::Validation(
                            "Modelo inativo ou excluído não pode receber novas unidades."
                                .to_string(),
                        ));
                    }

                    if model.control_mode != ControlMode::Serialized {
                        return Err(CoreError::Validation(
                            "Apenas modelos serializados podem possuir unidades físicas."
                                .to_string(),
                        ));
                    }

                    let warehouse_id = match &inp.warehouse_id {
                        Some(wid) => {
                            let wh = stores
                                .inventory()
                                .find_warehouse_by_id(&session.tenant_id, wid)
                                .await?
                                .ok_or_else(|| {
                                    CoreError::NotFound(format!("Depósito '{wid}' não encontrado."))
                                })?;
                            if !wh.active || wh.deleted_at.is_some() {
                                return Err(CoreError::Validation(
                                    "Depósito selecionado está inativo ou excluído.".to_string(),
                                ));
                            }
                            wid.clone()
                        }
                        None => {
                            let def = stores
                                .inventory()
                                .get_default_warehouse(&session.tenant_id)
                                .await?
                                .ok_or_else(|| {
                                    CoreError::Configuration(
                                        "Nenhum depósito padrão configurado.".to_string(),
                                    )
                                })?;
                            def.id
                        }
                    };

                    if let Some(ref sid) = inp.supplier_id {
                        if !sid.trim().is_empty() {
                            let sup = stores
                                .customers()
                                .find_by_id(&session.tenant_id, sid)
                                .await?;
                            let is_sup = sup
                                .as_ref()
                                .map(|c| c.customer.is_supplier)
                                .unwrap_or(false);
                            if !is_sup {
                                return Err(CoreError::NotFound(
                                    "Fornecedor informado não encontrado ou inválido.".to_string(),
                                ));
                            }
                        }
                    }

                    let patrimony_tag = stores
                        .inventory()
                        .next_patrimony_tag(&session.tenant_id)
                        .await?;
                    let now = Utc::now().to_rfc3339();
                    let unit_id = Uuid::now_v7().to_string();

                    let unit = EquipmentUnit {
                        id: unit_id.clone(),
                        tenant_id: session.tenant_id.clone(),
                        equipment_model_id: inp.equipment_model_id.clone(),
                        warehouse_id: warehouse_id.clone(),
                        patrimony_tag: patrimony_tag.clone(),
                        serial_number: inp.serial_number.as_ref().map(|s| s.trim().to_string()),
                        status: UnitStatus::Available,
                        physical_condition: inp
                            .physical_condition
                            .unwrap_or(PhysicalCondition::Good),
                        notes: inp.notes.as_ref().map(|n| n.trim().to_string()),
                        acquisition_date: inp.acquisition_date.clone(),
                        warranty_expires_at: inp.warranty_expires_at.clone(),
                        acquisition_cost_cents: inp.acquisition_cost_cents,
                        supplier_id: inp.supplier_id.as_ref().map(|s| s.trim().to_string()),
                        invoice_number: inp.invoice_number.as_ref().map(|i| i.trim().to_string()),
                        origin,
                        return_by: inp.return_by.clone(),
                        usage_hours: inp.usage_hours.unwrap_or(0).max(0),
                        location_note: inp.location_note.as_ref().map(|l| l.trim().to_string()),
                        batch_id: inp.batch_id.clone(),
                        container_id: inp.container_id.clone(),
                        active: true,
                        created_at: now.clone(),
                        updated_at: now.clone(),
                        deleted_at: None,
                        created_by: Some(session.user_id.clone()),
                    };

                    let movement = StockMovement {
                        id: Uuid::now_v7().to_string(),
                        tenant_id: session.tenant_id.clone(),
                        equipment_model_id: inp.equipment_model_id.clone(),
                        equipment_unit_id: Some(unit_id),
                        from_warehouse_id: None,
                        to_warehouse_id: Some(warehouse_id.clone()),
                        movement_type: StockMovementType::PurchaseIn,
                        quantity: 1,
                        previous_unit_status: None,
                        new_unit_status: Some(UnitStatus::Available),
                        reason: format!(
                            "Entrada e tombamento de unidade patrimonial {patrimony_tag}"
                        ),
                        reference_id: None,
                        performed_by_user_id: session.user_id.clone(),
                        created_at: now,
                    };

                    stores.inventory().create_unit(&unit).await?;
                    stores.inventory().record_stock_movement(&movement).await?;

                    let financial_note = if unit.acquisition_cost_cents.is_some()
                        || unit.supplier_id.is_some()
                        || unit.invoice_number.is_some()
                    {
                        " (campos financeiros registrados)"
                    } else {
                        ""
                    };

                    let audit = build_audit_entry(
                        &session.tenant_id,
                        Some(&session.user_id),
                        "inventory.equipment_unit.created",
                        "equipment_unit",
                        &unit.id,
                        &format!(
                            "Unidade '{}' (tag: {}) criada para o modelo '{}' no depósito '{}'{}",
                            unit.id, unit.patrimony_tag, model.name, warehouse_id, financial_note
                        ),
                    );
                    stores.audit().append(&audit).await?;

                    Ok(unit)
                })
            })
            .await?;

        sanitize_unit_financials(&mut unit, session);
        Ok(unit)
    }

    pub async fn update_equipment_unit(
        &self,
        session: &SessionInfo,
        id: &str,
        input: &UpdateEquipmentUnitInput,
    ) -> Result<EquipmentUnit> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;

        validate_financial_mutation_permissions(
            session,
            input.acquisition_cost_cents,
            input.supplier_id.as_deref(),
            input.invoice_number.as_deref(),
        )?;

        let session_clone = session.clone();
        let target_id = id.to_string();
        let input_clone = input.clone();

        let mut unit = self
            .run_transaction(|stores| {
                let session = session_clone.clone();
                let uid = target_id.clone();
                let inp = input_clone.clone();
                Box::pin(async move {
                    let existing = stores
                        .inventory()
                        .find_unit_by_id(&session.tenant_id, &uid)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("Unidade '{uid}' não encontrada.")))?;

                    if existing.updated_at != inp.expected_updated_at {
                        return Err(CoreError::Conflict(
                            "A unidade física foi alterada por outro usuário. Recarregue os dados e tente novamente."
                                .to_string(),
                        ));
                    }

                    let old_warehouse_id = existing.warehouse_id.clone();
                    let old_status = existing.status;
                    let target_status = inp.status.unwrap_or(old_status);

                    // 0.1: Unidade baixada é terminal e somente leitura (qualquer alteração é rejeitada)
                    if existing.status == UnitStatus::Decommissioned {
                        return Err(CoreError::Conflict(
                            "Unidade baixada (decommissioned) é terminal e somente leitura. Nenhuma alteração é permitida."
                                .to_string(),
                        ));
                    }

                    // 0.1: Unidade perdida só permite transição para available (RecoveryIn com justificativa) ou edição de observações
                    if existing.status == UnitStatus::Lost {
                        let is_recovery = target_status == UnitStatus::Available;
                        let is_staying_lost = target_status == UnitStatus::Lost;
                        if !is_recovery && !is_staying_lost {
                            return Err(CoreError::Validation(
                                "Unidade com status 'lost' só permite transição para 'available' (recuperação com justificativa) ou edição de observações."
                                    .to_string(),
                            ));
                        }

                        let has_other_changes = inp.warehouse_id.as_ref().map(|w| w != &existing.warehouse_id).unwrap_or(false)
                            || inp.serial_number.is_some()
                            || inp.physical_condition.is_some()
                            || inp.acquisition_date.is_some()
                            || inp.warranty_expires_at.is_some()
                            || inp.acquisition_cost_cents.is_some()
                            || inp.supplier_id.is_some()
                            || inp.invoice_number.is_some()
                            || inp.origin.is_some()
                            || inp.return_by.is_some()
                            || inp.usage_hours.is_some()
                            || inp.location_note.is_some()
                            || inp.active.is_some();

                        if has_other_changes {
                            return Err(CoreError::Validation(
                                "Unidade com status 'lost' não permite alteração de dados cadastrais, depósito ou financeiros (apenas observações ou recuperação)."
                                    .to_string(),
                            ));
                        }
                    }

                    validate_status_transition(
                        old_status,
                        target_status,
                        inp.status_change_reason.as_deref(),
                    )?;

                    let new_warehouse_id = match &inp.warehouse_id {
                        Some(wid) => {
                            if wid != &old_warehouse_id {
                                // 0.1: Mudança de depósito só para unidades em available, maintenance ou damaged
                                if !matches!(
                                    existing.status,
                                    UnitStatus::Available | UnitStatus::Maintenance | UnitStatus::Damaged
                                ) {
                                    return Err(CoreError::Validation(format!(
                                        "Mudança de depósito só é permitida para unidades com status 'available', 'maintenance' ou 'damaged'. Status atual: '{:?}'.",
                                        existing.status
                                    )));
                                }

                                let wh = stores
                                    .inventory()
                                    .find_warehouse_by_id(&session.tenant_id, wid)
                                    .await?
                                    .ok_or_else(|| {
                                        CoreError::NotFound(format!("Depósito '{wid}' não encontrado."))
                                    })?;
                                if !wh.active || wh.deleted_at.is_some() {
                                    return Err(CoreError::Validation(
                                        "Depósito de destino inválido ou inativo.".to_string(),
                                    ));
                                }
                            }
                            wid.clone()
                        }
                        None => old_warehouse_id.clone(),
                    };

                    let target_origin = inp.origin.unwrap_or(existing.origin);
                    let target_supplier = inp
                        .supplier_id
                        .as_ref()
                        .map(|s| s.trim().to_string())
                        .or_else(|| existing.supplier_id.clone());
                    let target_return_by = inp.return_by.clone().or_else(|| existing.return_by.clone());

                    if let Some(ref sid) = target_supplier {
                        if !sid.trim().is_empty() {
                            let sup = stores.customers().find_by_id(&session.tenant_id, sid).await?;
                            let is_sup = sup.as_ref().map(|c| c.customer.is_supplier).unwrap_or(false);
                            if !is_sup {
                                return Err(CoreError::NotFound(
                                    "Fornecedor informado não encontrado ou inválido.".to_string(),
                                ));
                            }
                        }
                    }

                    if target_origin == UnitOrigin::ThirdParty {
                        let sup_empty = target_supplier
                            .as_ref()
                            .map(|s| s.trim().is_empty())
                            .unwrap_or(true);
                        let ret_empty = target_return_by
                            .as_ref()
                            .map(|s| s.trim().is_empty())
                            .unwrap_or(true);
                        if sup_empty || ret_empty {
                            return Err(CoreError::Validation(
                                "Unidades de terceiros exigem obrigatoriamente o fornecedor e a data prevista de devolução."
                                    .to_string(),
                            ));
                        }
                    }

                    validate_equipment_unit_input(
                        &existing.equipment_model_id,
                        inp.serial_number.as_deref().or(existing.serial_number.as_deref()),
                        inp.notes.as_deref().or(existing.notes.as_deref()),
                        target_origin,
                        target_supplier.as_deref(),
                        inp.acquisition_date.as_deref().or(existing.acquisition_date.as_deref()),
                        inp.warranty_expires_at.as_deref().or(existing.warranty_expires_at.as_deref()),
                        target_return_by.as_deref(),
                        inp.acquisition_cost_cents.or(existing.acquisition_cost_cents),
                        inp.location_note.as_deref().or(existing.location_note.as_deref()),
                        inp.invoice_number.as_deref().or(existing.invoice_number.as_deref()),
                    )?;

                    if let Some(ref r) = inp.status_change_reason {
                        crate::domain::validation::ensure_no_control_or_invisible_chars(
                            "Justificativa de alteração de status",
                            r.trim(),
                        )?;
                    }

                    let now = Utc::now().to_rfc3339();
                    let old_cost = existing.acquisition_cost_cents;
                    let old_supplier = existing.supplier_id.clone();
                    let old_invoice = existing.invoice_number.clone();
                    let mut updated = existing;
                    updated.warehouse_id = new_warehouse_id.clone();
                    if let Some(ref sn) = inp.serial_number {
                        updated.serial_number = Some(sn.trim().to_string());
                    }
                    updated.status = target_status;
                    if let Some(pc) = inp.physical_condition {
                        updated.physical_condition = pc;
                    }
                    if let Some(ref n) = inp.notes {
                        updated.notes = Some(n.trim().to_string());
                    }
                    if let Some(ref ad) = inp.acquisition_date {
                        updated.acquisition_date = Some(ad.clone());
                    }
                    if let Some(ref we) = inp.warranty_expires_at {
                        updated.warranty_expires_at = Some(we.clone());
                    }
                    if let Some(c) = inp.acquisition_cost_cents {
                        updated.acquisition_cost_cents = Some(c);
                    }
                    updated.supplier_id = target_supplier;
                    if let Some(ref inv) = inp.invoice_number {
                        updated.invoice_number = Some(inv.trim().to_string());
                    }
                    updated.origin = target_origin;
                    updated.return_by = target_return_by;
                    if let Some(h) = inp.usage_hours {
                        updated.usage_hours = h.max(0);
                    }
                    if let Some(ref l) = inp.location_note {
                        updated.location_note = Some(l.trim().to_string());
                    }
                    if let Some(act) = inp.active {
                        updated.active = act;
                    }
                    if let Some(ref cid) = inp.container_id {
                        if cid.trim().is_empty() {
                            updated.container_id = None;
                        } else {
                            let cont = stores
                                .inventory()
                                .find_container_by_id(&session.tenant_id, cid)
                                .await?
                                .ok_or_else(|| CoreError::NotFound(format!("Contêiner '{cid}' não encontrado.")))?;
                            if cont.current_warehouse_id != updated.warehouse_id {
                                return Err(CoreError::Validation(
                                    "A unidade deve estar no mesmo depósito do contêiner para ser associada."
                                        .to_string(),
                                ));
                            }
                            updated.container_id = Some(cid.clone());
                        }
                    }
                    updated.updated_at = now.clone();

                    stores.inventory().update_unit(&updated).await?;

                    // R3: Tratamento de movimentos separados na mesma transação
                    let warehouse_changed = new_warehouse_id != old_warehouse_id;
                    let status_changed = target_status != old_status;

                    if warehouse_changed {
                        let transfer_mov = StockMovement {
                            id: Uuid::now_v7().to_string(),
                            tenant_id: session.tenant_id.clone(),
                            equipment_model_id: updated.equipment_model_id.clone(),
                            equipment_unit_id: Some(updated.id.clone()),
                            from_warehouse_id: Some(old_warehouse_id.clone()),
                            to_warehouse_id: Some(new_warehouse_id.clone()),
                            movement_type: StockMovementType::TransferOut,
                            quantity: 1,
                            previous_unit_status: Some(old_status),
                            new_unit_status: Some(target_status),
                            reason: format!(
                                "Transferência física da unidade {}",
                                updated.patrimony_tag
                            ),
                            reference_id: None,
                            performed_by_user_id: session.user_id.clone(),
                            created_at: now.clone(),
                        };
                        stores.inventory().record_stock_movement(&transfer_mov).await?;
                    }

                    if status_changed {
                        let (m_type, default_reason, from_wh, to_wh) = match (old_status, target_status) {
                            (UnitStatus::Lost, UnitStatus::Available) => (
                                StockMovementType::RecoveryIn,
                                format!("Recuperação de unidade perdida {}", updated.patrimony_tag),
                                None,
                                Some(new_warehouse_id.clone()),
                            ),
                            (_, UnitStatus::Lost) => (
                                StockMovementType::LossOut,
                                format!("Extravio/Perda da unidade {}", updated.patrimony_tag),
                                Some(new_warehouse_id.clone()),
                                None,
                            ),
                            _ => (
                                StockMovementType::StatusChange,
                                format!(
                                    "Alteração de status da unidade {} de {:?} para {:?}",
                                    updated.patrimony_tag, old_status, target_status
                                ),
                                Some(new_warehouse_id.clone()),
                                None,
                            ),
                        };

                        let final_reason = inp
                            .status_change_reason
                            .as_ref()
                            .filter(|r| !r.trim().is_empty())
                            .cloned()
                            .unwrap_or(default_reason);

                        let status_mov = StockMovement {
                            id: Uuid::now_v7().to_string(),
                            tenant_id: session.tenant_id.clone(),
                            equipment_model_id: updated.equipment_model_id.clone(),
                            equipment_unit_id: Some(updated.id.clone()),
                            from_warehouse_id: from_wh,
                            to_warehouse_id: to_wh,
                            movement_type: m_type,
                            quantity: 1,
                            previous_unit_status: Some(old_status),
                            new_unit_status: Some(target_status),
                            reason: final_reason,
                            reference_id: None,
                            performed_by_user_id: session.user_id.clone(),
                            created_at: now,
                        };
                        stores.inventory().record_stock_movement(&status_mov).await?;
                    }

                    let financial_changed = old_cost != updated.acquisition_cost_cents
                        || old_supplier != updated.supplier_id
                        || old_invoice != updated.invoice_number;

                    let financial_note = if financial_changed {
                        " (campos financeiros alterados)"
                    } else {
                        ""
                    };

                    let status_note = if old_status != updated.status {
                        format!(" Status alterado de {:?} para {:?}.", old_status, updated.status)
                    } else {
                        String::new()
                    };

                    let wh_note = if old_warehouse_id != updated.warehouse_id {
                        format!(" Transferida para depósito '{}'.", updated.warehouse_id)
                    } else {
                        String::new()
                    };

                    let audit = build_audit_entry(
                        &session.tenant_id,
                        Some(&session.user_id),
                        "inventory.equipment_unit.updated",
                        "equipment_unit",
                        &updated.id,
                        &format!(
                            "Unidade '{}' (tag: {}) atualizada.{}{}{}",
                            updated.id, updated.patrimony_tag, status_note, wh_note, financial_note
                        ),
                    );
                    stores.audit().append(&audit).await?;

                    Ok(updated)
                })
            })
            .await?;

        sanitize_unit_financials(&mut unit, session);
        Ok(unit)
    }

    pub async fn decommission_equipment_unit(
        &self,
        session: &SessionInfo,
        id: &str,
        input: &DecommissionEquipmentUnitInput,
    ) -> Result<EquipmentUnit> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;

        let reason_trimmed = input.reason.trim();
        if reason_trimmed.is_empty() {
            return Err(CoreError::Validation(
                "Motivo obrigatório para baixa patrimonial da unidade.".to_string(),
            ));
        }
        crate::domain::validation::ensure_no_control_or_invisible_chars(
            "Motivo da baixa",
            reason_trimmed,
        )?;
        if reason_trimmed.chars().count() > MAX_REASON_LEN {
            return Err(CoreError::Validation(format!(
                "Motivo não pode exceder {MAX_REASON_LEN} caracteres."
            )));
        }

        let session_clone = session.clone();
        let target_id = id.to_string();
        let input_clone = input.clone();

        let mut unit = self
            .run_transaction(|stores| {
                let session = session_clone.clone();
                let uid = target_id.clone();
                let inp = input_clone.clone();
                Box::pin(async move {
                    let existing = stores
                        .inventory()
                        .find_unit_by_id(&session.tenant_id, &uid)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("Unidade '{uid}' não encontrada.")))?;

                    if existing.updated_at != inp.expected_updated_at {
                        return Err(CoreError::Conflict(
                            "A unidade física foi alterada por outro usuário. Recarregue os dados e tente novamente."
                                .to_string(),
                        ));
                    }

                    if existing.status == UnitStatus::Decommissioned {
                        return Err(CoreError::Conflict(
                            "A unidade patrimonial já se encontra baixada.".to_string(),
                        ));
                    }

                    let now = Utc::now().to_rfc3339();
                    let old_status = existing.status;
                    let mut updated = existing;
                    updated.status = UnitStatus::Decommissioned;
                    updated.active = false;
                    updated.updated_at = now.clone();

                    stores.inventory().update_unit(&updated).await?;

                    let decommission_mov = StockMovement {
                        id: Uuid::now_v7().to_string(),
                        tenant_id: session.tenant_id.clone(),
                        equipment_model_id: updated.equipment_model_id.clone(),
                        equipment_unit_id: Some(updated.id.clone()),
                        from_warehouse_id: Some(updated.warehouse_id.clone()),
                        to_warehouse_id: None,
                        movement_type: StockMovementType::DecommissionOut,
                        quantity: 1,
                        previous_unit_status: Some(old_status),
                        new_unit_status: Some(UnitStatus::Decommissioned),
                        reason: format!(
                            "Baixa patrimonial definitiva: {}",
                            inp.reason.trim()
                        ),
                        reference_id: None,
                        performed_by_user_id: session.user_id.clone(),
                        created_at: now,
                    };
                    stores.inventory().record_stock_movement(&decommission_mov).await?;

                    let audit = build_audit_entry(
                        &session.tenant_id,
                        Some(&session.user_id),
                        "inventory.equipment_unit.decommissioned",
                        "equipment_unit",
                        &updated.id,
                        &format!(
                            "Unidade '{}' (tag: {}) baixada do estoque ativo. Motivo: {}",
                            updated.id,
                            updated.patrimony_tag,
                            inp.reason.trim()
                        ),
                    );
                    stores.audit().append(&audit).await?;

                    Ok(updated)
                })
            })
            .await?;

        sanitize_unit_financials(&mut unit, session);
        Ok(unit)
    }

    pub async fn delete_equipment_unit(&self, session: &SessionInfo, id: &str) -> Result<()> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let session_clone = session.clone();
        let target_id = id.to_string();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let uid = target_id.clone();
            Box::pin(async move {
                let unit = stores
                    .inventory()
                    .find_unit_by_id(&session.tenant_id, &uid)
                    .await?
                    .ok_or_else(|| CoreError::NotFound(format!("Unidade '{uid}' não encontrada.")))?;

                // R4: Exclusão permitida apenas se criada por engano há menos de 24 horas
                let created_dt = DateTime::parse_from_rfc3339(&unit.created_at)
                    .map(|dt| dt.with_timezone(&Utc))
                    .map_err(|e| CoreError::Internal(format!("Data de criação inválida: {e}")))?;
                let now = Utc::now();
                let hours_elapsed = now.signed_duration_since(created_dt).num_hours();
                if hours_elapsed >= 24 {
                    return Err(CoreError::Conflict(
                        "Unidades criadas há mais de 24 horas não podem ser excluídas; efetue a baixa patrimonial (decommission)."
                            .to_string(),
                    ));
                }

                // R4: Não pode ter movimentações além da entrada inicial de tombamento
                let mov_count = stores
                    .inventory()
                    .count_unit_movements(&session.tenant_id, &uid)
                    .await?;
                if mov_count > 1 {
                    return Err(CoreError::Conflict(
                        "Unidades com movimentações além do tombamento inicial não podem ser excluídas; efetue a baixa patrimonial (decommission)."
                            .to_string(),
                    ));
                }

                // Reverte saldo físico decorrente da entrada inicial
                let reverse_mov = StockMovement {
                    id: Uuid::now_v7().to_string(),
                    tenant_id: session.tenant_id.clone(),
                    equipment_model_id: unit.equipment_model_id.clone(),
                    equipment_unit_id: Some(unit.id.clone()),
                    from_warehouse_id: Some(unit.warehouse_id.clone()),
                    to_warehouse_id: None,
                    movement_type: StockMovementType::LossOut,
                    quantity: 1,
                    previous_unit_status: Some(unit.status),
                    new_unit_status: Some(UnitStatus::Lost),
                    reason: format!(
                        "Exclusão por engano de cadastro recente (<24h) da unidade {}",
                        unit.patrimony_tag
                    ),
                    reference_id: None,
                    performed_by_user_id: session.user_id.clone(),
                    created_at: Utc::now().to_rfc3339(),
                };
                stores.inventory().record_stock_movement(&reverse_mov).await?;
                stores.inventory().delete_unit(&session.tenant_id, &uid).await?;

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "inventory.equipment_unit.deleted",
                    "equipment_unit",
                    &unit.id,
                    &format!(
                        "Unidade '{}' (tag: {}) excluída por engano de cadastro recente",
                        unit.id, unit.patrimony_tag
                    ),
                );
                stores.audit().append(&audit).await?;

                Ok(())
            })
        })
        .await
    }

    // ==========================================
    // 3. ESTOQUE E SALDOS (Stock & Balances)
    // ==========================================

    pub async fn get_stock_balance(
        &self,
        session: &SessionInfo,
        warehouse_id: &str,
        equipment_model_id: &str,
    ) -> Result<StockBalance> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        let balance = self
            .stores
            .inventory
            .get_stock_balance(&session.tenant_id, warehouse_id, equipment_model_id)
            .await?;

        Ok(balance.unwrap_or_else(|| StockBalance {
            id: Uuid::now_v7().to_string(),
            tenant_id: session.tenant_id.clone(),
            warehouse_id: warehouse_id.to_string(),
            equipment_model_id: equipment_model_id.to_string(),
            quantity_on_hand: 0,
            quantity_maintenance: 0,
            min_quantity: 0,
            updated_at: Utc::now().to_rfc3339(),
        }))
    }

    pub async fn list_stock_balances(
        &self,
        session: &SessionInfo,
        equipment_model_id: Option<&str>,
        warehouse_id: Option<&str>,
    ) -> Result<Vec<StockBalance>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;

        // R7: Exigir ao menos modelo ou depósito
        if equipment_model_id.is_none() && warehouse_id.is_none() {
            return Err(CoreError::Validation(
                "Informe ao menos o modelo ou o depósito para consultar saldos de estoque."
                    .to_string(),
            ));
        }

        if let Some(mid) = equipment_model_id {
            self.stores
                .inventory
                .list_stock_balances_by_model(&session.tenant_id, mid)
                .await
        } else if let Some(wid) = warehouse_id {
            self.stores
                .inventory
                .list_stock_balances_by_warehouse(&session.tenant_id, wid)
                .await
        } else {
            Ok(vec![])
        }
    }

    pub async fn record_stock_movement(
        &self,
        session: &SessionInfo,
        input: &RecordStockMovementInput,
    ) -> Result<StockMovement> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        validate_stock_movement_input(
            &input.equipment_model_id,
            input.quantity,
            &input.reason,
            input.from_warehouse_id.as_deref(),
            input.to_warehouse_id.as_deref(),
            input.movement_type,
            None,
            None,
            None,
        )?;

        let session_clone = session.clone();
        let input_clone = input.clone();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let inp = input_clone.clone();
            Box::pin(async move {
                let model = stores
                    .catalog()
                    .find_model_by_id(&session.tenant_id, &inp.equipment_model_id)
                    .await?
                    .ok_or_else(|| {
                        CoreError::NotFound("Modelo de equipamento não encontrado.".to_string())
                    })?;

                if model.deleted_at.is_some() || !model.active {
                    return Err(CoreError::Validation(
                        "Modelo inativo ou excluído não pode receber movimentações de estoque."
                            .to_string(),
                    ));
                }

                // 0.2: record_stock_movement manual só para modelos quantity (erro claro para serialized: "use as operações da unidade")
                if model.control_mode == ControlMode::Serialized {
                    return Err(CoreError::Validation(
                        "Movimentações manuais são permitidas apenas para modelos de controle por quantidade (quantity). Para modelos serializados, use as operações da unidade."
                            .to_string(),
                    ));
                }

                if let Some(ref from_wh) = inp.from_warehouse_id {
                    let wh = stores
                        .inventory()
                        .find_warehouse_by_id(&session.tenant_id, from_wh)
                        .await?
                        .ok_or_else(|| {
                            CoreError::NotFound("Depósito de origem não encontrado.".to_string())
                        })?;
                    if !wh.active || wh.deleted_at.is_some() {
                        return Err(CoreError::Validation(
                            "Depósito de origem está inativo ou excluído.".to_string(),
                        ));
                    }
                }

                if let Some(ref to_wh) = inp.to_warehouse_id {
                    let wh = stores
                        .inventory()
                        .find_warehouse_by_id(&session.tenant_id, to_wh)
                        .await?
                        .ok_or_else(|| {
                            CoreError::NotFound("Depósito de destino não encontrado.".to_string())
                        })?;
                    if !wh.active || wh.deleted_at.is_some() {
                        return Err(CoreError::Validation(
                            "Depósito de destino está inativo ou excluído.".to_string(),
                        ));
                    }
                }

                // R3: Validação de Saldo Não Negativo antes de registrar a saída
                let effect = calculate_stock_balance_effect(
                    inp.movement_type,
                    inp.quantity,
                    inp.from_warehouse_id.is_some(),
                    inp.to_warehouse_id.is_some(),
                    None,
                    None,
                );

                if let Some(ref from_wh) = inp.from_warehouse_id {
                    if effect.from_on_hand_delta < 0 {
                        let required_qty = -effect.from_on_hand_delta;
                        let current_balance = stores
                            .inventory()
                            .get_stock_balance(&session.tenant_id, from_wh, &inp.equipment_model_id)
                            .await?
                            .map(|b| b.quantity_on_hand)
                            .unwrap_or(0);

                        if current_balance < required_qty {
                            return Err(CoreError::Validation(format!(
                                "Saldo insuficiente no depósito de origem para realizar a saída (disponível: {current_balance}, necessário: {required_qty})."
                            )));
                        }
                    }
                    if effect.from_maintenance_delta < 0 {
                        let required_maint = -effect.from_maintenance_delta;
                        let current_maint = stores
                            .inventory()
                            .get_stock_balance(&session.tenant_id, from_wh, &inp.equipment_model_id)
                            .await?
                            .map(|b| b.quantity_maintenance)
                            .unwrap_or(0);

                        if current_maint < required_maint {
                            return Err(CoreError::Validation(format!(
                                "Quantidade insuficiente em manutenção no depósito de origem (disponível: {current_maint}, necessário: {required_maint})."
                            )));
                        }
                    }
                }

                let now = Utc::now().to_rfc3339();
                let movement = StockMovement {
                    id: Uuid::now_v7().to_string(),
                    tenant_id: session.tenant_id.clone(),
                    equipment_model_id: inp.equipment_model_id.clone(),
                    equipment_unit_id: None,
                    from_warehouse_id: inp.from_warehouse_id.clone(),
                    to_warehouse_id: inp.to_warehouse_id.clone(),
                    movement_type: inp.movement_type,
                    quantity: inp.quantity,
                    previous_unit_status: None,
                    new_unit_status: None,
                    reason: inp.reason.trim().to_string(),
                    reference_id: inp.reference_id.clone(),
                    performed_by_user_id: session.user_id.clone(),
                    created_at: now,
                };

                stores.inventory().record_stock_movement(&movement).await?;

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "inventory.stock_movement.recorded",
                    "stock_movement",
                    &movement.id,
                    &format!(
                        "Movimento {:?} de {} unidade(s) do modelo '{}' registrado. Origem: {:?}, Destino: {:?}",
                        movement.movement_type,
                        movement.quantity,
                        model.name,
                        movement.from_warehouse_id,
                        movement.to_warehouse_id
                    ),
                );
                stores.audit().append(&audit).await?;

                Ok(movement)
            })
        })
        .await
    }

    pub async fn list_stock_movements(
        &self,
        session: &SessionInfo,
        filter: &StockMovementFilter,
    ) -> Result<Vec<StockMovement>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .list_stock_movements(&session.tenant_id, filter)
            .await
    }

    // ==========================================
    // 4. SANITIZAÇÃO DE DADOS FINANCEIROS
    // ==========================================

    pub fn sanitize_model_financials(
        &self,
        session: &SessionInfo,
        model: &mut crate::domain::catalog::EquipmentModel,
    ) {
        if !can_view_financials(session) {
            model.cost_price_cents = None;
            model.replacement_value_cents = None;
        }
    }

    // ==========================================
    // 5. FORMATADOR DE PATRIMÔNIO (Fase 2E Hook)
    // ==========================================

    pub fn patrimony_formatter(&self) -> &dyn PatrimonyTagFormatter {
        &DefaultPatrimonyTagFormatter
    }

    pub fn format_patrimony_tag(&self, number: i64) -> String {
        self.patrimony_formatter().format_patrimony_tag(number)
    }

    pub fn parse_patrimony_number(&self, tag: &str) -> Option<i64> {
        self.patrimony_formatter().parse_patrimony_number(tag)
    }

    // ==========================================
    // 6. LOTES DE ENTRADA (Unit Batches)
    // ==========================================

    pub async fn preview_batch_units(
        &self,
        session: &SessionInfo,
        input: &PreviewBatchUnitsInput,
    ) -> Result<PreviewBatchResult> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        if input.quantity <= 0 || input.quantity > 500 {
            return Err(CoreError::Validation(
                "A quantidade para pré-visualização deve estar entre 1 e 500.".to_string(),
            ));
        }

        let scheme = resolve_label_scheme(
            self.stores.settings.as_ref(),
            self.stores.catalog.as_ref(),
            &session.tenant_id,
            input.custom_label_pattern.as_deref(),
            None,
            None,
            Some(&input.equipment_model_id),
            None,
            None,
        )
        .await?;

        let ctx = scheme.as_context();
        let current_seq = self
            .stores
            .inventory
            .peek_patrimony_counter(&session.tenant_id, &scheme.counter_key)
            .await?;

        let mut tags = Vec::with_capacity(input.quantity as usize);
        for i in 1..=input.quantity {
            let seq = current_seq + i;
            let tag = scheme.parsed_pattern.render(seq, &ctx)?;
            tags.push(BatchPreviewItem {
                sequence_number: seq,
                patrimony_tag: tag,
            });
        }

        let container_preview = if let Some(upc) = input.units_per_case {
            if !(1..=MAX_BATCH_QUANTITY).contains(&upc) {
                return Err(CoreError::Validation(format!(
                    "Unidades por case deve estar entre 1 e {MAX_BATCH_QUANTITY}."
                )));
            }
            let cases_count = (input.quantity + upc - 1) / upc;
            let current_case_seq = self
                .stores
                .inventory
                .peek_patrimony_counter(&session.tenant_id, DEFAULT_CONTAINER_COUNTER_KEY)
                .await?;
            let first_case_seq = current_case_seq + 1;
            let last_case_seq = current_case_seq + cases_count;
            let first_code = format!("{DEFAULT_CONTAINER_COUNTER_KEY}-{first_case_seq:04}");
            let last_code = format!("{DEFAULT_CONTAINER_COUNTER_KEY}-{last_case_seq:04}");
            let first_tag = tags
                .first()
                .map(|t| t.patrimony_tag.as_str())
                .unwrap_or_default();
            let last_tag = tags
                .last()
                .map(|t| t.patrimony_tag.as_str())
                .unwrap_or_default();
            let unit_range = if first_tag == last_tag {
                first_tag.to_string()
            } else {
                format!("{first_tag} a {last_tag}")
            };
            let case_range = if first_code == last_code {
                first_code.clone()
            } else {
                format!("{first_code} a {last_code}")
            };
            Some(BatchContainerPreview {
                cases_count,
                units_per_case: upc,
                first_code,
                last_code,
                summary: format!("{unit_range} em {case_range}"),
            })
        } else {
            None
        };

        Ok(PreviewBatchResult {
            counter_key: scheme.counter_key,
            current_seq,
            resolved_pattern: scheme.parsed_pattern.raw,
            tags,
            container_preview,
        })
    }

    pub async fn create_unit_batch(
        &self,
        session: &SessionInfo,
        input: &CreateUnitBatchInput,
    ) -> Result<UnitBatch> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;

        let request_id = input.request_id.trim().to_string();
        if request_id.is_empty() || request_id.chars().count() > 128 {
            return Err(CoreError::Validation(
                "Identificador de idempotência (request_id) é obrigatório e deve ter até 128 caracteres."
                    .to_string(),
            ));
        }
        crate::domain::validation::ensure_no_control_or_invisible_chars("request_id", &request_id)?;

        if !(1..=MAX_BATCH_QUANTITY).contains(&input.quantity) {
            return Err(CoreError::Validation(format!(
                "A quantidade de unidades no lote deve estar entre 1 e {MAX_BATCH_QUANTITY}."
            )));
        }

        // Resolve custo total do lote (prioridade para total_cost_cents; fallback compatível cost_price_cents * quantity)
        let resolved_total_cost_cents: Option<i64> =
            match (input.total_cost_cents, input.cost_price_cents) {
                (Some(total), _) => {
                    if total < 0 {
                        return Err(CoreError::Validation(
                            "Custo total do lote não pode ser negativo.".to_string(),
                        ));
                    }
                    Some(total)
                }
                (None, Some(unit_cost)) => {
                    if unit_cost < 0 {
                        return Err(CoreError::Validation(
                            "Custo unitário do lote não pode ser negativo.".to_string(),
                        ));
                    }
                    Some(unit_cost.checked_mul(input.quantity).ok_or_else(|| {
                        CoreError::Validation(
                            "Custo total do lote excede o limite numérico.".to_string(),
                        )
                    })?)
                }
                (None, None) => None,
            };

        let unit_costs: Option<Vec<i64>> = match resolved_total_cost_cents {
            Some(total) => Some(split_batch_cost_cents(total, input.quantity)?),
            None => None,
        };
        let avg_unit_cost_cents = resolved_total_cost_cents.map(|t| t / input.quantity);

        validate_financial_mutation_permissions(
            session,
            resolved_total_cost_cents,
            input.supplier_id.as_deref(),
            input.invoice_number.as_deref(),
        )?;

        let session_clone = session.clone();
        let input_clone = input.clone();
        let request_id_clone = request_id.clone();

        let mut batch = self
            .run_transaction(|stores| {
                let session = session_clone.clone();
                let inp = input_clone.clone();
                let req_id = request_id_clone.clone();
                let unit_costs = unit_costs.clone();
                Box::pin(async move {
                    // Idempotência estrita por (tenant_id, request_id): repetir devolve o MESMO lote
                    if let Some(mut existing_batch) = stores
                        .inventory()
                        .find_unit_batch_by_request_id(&session.tenant_id, &req_id)
                        .await?
                    {
                        let existing_units = stores
                            .inventory()
                            .list_units(
                                &session.tenant_id,
                                &EquipmentUnitFilter {
                                    batch_id: Some(existing_batch.id.clone()),
                                    limit: Some(MAX_BATCH_QUANTITY as usize),
                                    ..Default::default()
                                },
                            )
                            .await?;
                        let mut seen_c = std::collections::HashSet::<String>::new();
                        for u in existing_units {
                            if let Some(cid) = u.container_id {
                                if seen_c.insert(cid.clone()) {
                                    existing_batch.created_container_ids.push(cid);
                                }
                            }
                        }
                        return Ok(existing_batch);
                    }

                    let model = stores
                        .catalog()
                        .find_model_by_id(&session.tenant_id, &inp.equipment_model_id)
                        .await?
                        .ok_or_else(|| {
                            CoreError::NotFound("Modelo de equipamento não encontrado.".to_string())
                        })?;

                    if !model.active || model.deleted_at.is_some() {
                        return Err(CoreError::Validation(
                            "Modelo de equipamento inválido ou inativo.".to_string(),
                        ));
                    }
                    if model.control_mode != ControlMode::Serialized {
                        return Err(CoreError::Validation(
                            "Entrada em lote só é permitida para modelos com controle serializado (unidades físicas).".to_string(),
                        ));
                    }

                    let wh = stores
                        .inventory()
                        .find_warehouse_by_id(&session.tenant_id, &inp.warehouse_id)
                        .await?
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "Depósito '{}' não encontrado.",
                                inp.warehouse_id
                            ))
                        })?;
                    if !wh.active || wh.deleted_at.is_some() {
                        return Err(CoreError::Validation(
                            "Depósito de destino inválido ou inativo.".to_string(),
                        ));
                    }

                    if let Some(ref sid) = inp.supplier_id {
                        let sup = stores.customers().find_by_id(&session.tenant_id, sid).await?;
                        let is_sup = sup.as_ref().map(|c| c.customer.is_supplier).unwrap_or(false);
                        if !is_sup {
                            return Err(CoreError::NotFound(
                                "Fornecedor informado não encontrado ou inválido.".to_string(),
                            ));
                        }
                    }

                    if inp.container_id.is_some() && inp.distribute_into_cases.is_some() {
                        return Err(CoreError::Validation(
                            "Informe ou container_id único ou distribute_into_cases, não ambos simultaneamente."
                                .to_string(),
                        ));
                    }

                    let mut unit_container_assignments: Vec<Option<String>> =
                        vec![None; inp.quantity as usize];
                    let mut batch_container_ids: Vec<String> = Vec::new();
                    let mut cases_audit_summary = String::new();

                    if let Some(ref cid) = inp.container_id {
                        let cont = stores
                            .inventory()
                            .find_container_by_id(&session.tenant_id, cid)
                            .await?
                            .ok_or_else(|| {
                                CoreError::NotFound(format!("Contêiner '{cid}' não encontrado."))
                            })?;
                        if cont.status != ContainerStatus::Active {
                            return Err(CoreError::Validation(
                                "Não é possível vincular unidades a um contêiner baixado ou inativo."
                                    .to_string(),
                            ));
                        }
                        if cont.current_warehouse_id != inp.warehouse_id {
                            return Err(CoreError::Validation(
                                "O contêiner informado deve estar no mesmo depósito do lote."
                                    .to_string(),
                            ));
                        }
                        let cap = cont.capacity;
                        let curr_count = stores
                            .inventory()
                            .count_container_units(&session.tenant_id, cid)
                            .await?;
                        if curr_count + inp.quantity > cap {
                            return Err(CoreError::Validation(format!(
                                "Capacidade do contêiner excedida: capacidade máxima é {cap}, ocupação atual é {curr_count}, tentando adicionar {}.",
                                inp.quantity
                            )));
                        }
                        for slot in &mut unit_container_assignments {
                            *slot = Some(cid.clone());
                        }
                        batch_container_ids.push(cid.clone());
                    }

                    let scheme = resolve_label_scheme(
                        stores.settings(),
                        stores.catalog(),
                        &session.tenant_id,
                        inp.custom_label_pattern.as_deref(),
                        None,
                        None,
                        Some(&inp.equipment_model_id),
                        None,
                        None,
                    )
                    .await?;

                    let parsed_pattern = &scheme.parsed_pattern;
                    let ctx = scheme.as_context();
                    let counter_key = scheme.counter_key.clone();
                    let raw_pattern = parsed_pattern.raw.as_str();

                    let (start_seq, end_seq) = stores
                        .inventory()
                        .reserve_patrimony_block(&session.tenant_id, &counter_key, inp.quantity)
                        .await?;

                    let now = Utc::now().to_rfc3339();
                    let batch_id = Uuid::now_v7().to_string();
                    let acq_date = inp.acquisition_date.clone().or_else(|| Some(now.clone()));

                    // Distribuição em cases dentro da MESMA transação atômica do lote
                    if let Some(ref dist) = inp.distribute_into_cases {
                        let existing_ids: Vec<String> = dist
                            .existing_container_ids
                            .as_ref()
                            .map(|list| {
                                let mut seen = std::collections::HashSet::new();
                                list.iter()
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty() && seen.insert(s.clone()))
                                    .collect()
                            })
                            .unwrap_or_default();

                        if !existing_ids.is_empty() {
                            let mut assigned_idx = 0usize;
                            let mut used_codes = Vec::new();
                            for cid in &existing_ids {
                                if assigned_idx >= inp.quantity as usize {
                                    break;
                                }
                                let cont = stores
                                    .inventory()
                                    .find_container_by_id(&session.tenant_id, cid)
                                    .await?
                                    .ok_or_else(|| {
                                        CoreError::NotFound(format!(
                                            "Contêiner '{cid}' não encontrado."
                                        ))
                                    })?;
                                if cont.status != ContainerStatus::Active {
                                    return Err(CoreError::Validation(format!(
                                        "Contêiner '{}' está baixado ou inativo e não pode receber unidades.",
                                        cont.code
                                    )));
                                }
                                if cont.current_warehouse_id != inp.warehouse_id {
                                    return Err(CoreError::Validation(format!(
                                        "Contêiner '{}' pertence a outro depósito e não pode receber unidades deste lote.",
                                        cont.code
                                    )));
                                }
                                let occupied = stores
                                    .inventory()
                                    .count_container_units(&session.tenant_id, cid)
                                    .await?;
                                let free_slots = (cont.capacity - occupied).max(0) as usize;
                                if free_slots == 0 {
                                    continue;
                                }
                                let to_place =
                                    free_slots.min(inp.quantity as usize - assigned_idx);
                                for slot in unit_container_assignments
                                    .iter_mut()
                                    .skip(assigned_idx)
                                    .take(to_place)
                                {
                                    *slot = Some(cont.id.clone());
                                }
                                assigned_idx += to_place;
                                batch_container_ids.push(cont.id.clone());
                                used_codes.push(cont.code);
                            }
                            if assigned_idx < inp.quantity as usize {
                                return Err(CoreError::Validation(format!(
                                    "Capacidade livre insuficiente nos contêineres selecionados: cabem apenas {assigned_idx} de {} unidades.",
                                    inp.quantity
                                )));
                            }
                            cases_audit_summary =
                                format!(" Distribuído em {} case(s) existente(s): {}.", used_codes.len(), used_codes.join(", "));
                        } else if let Some(upc) = dist.units_per_case {
                            if !(1..=MAX_BATCH_QUANTITY).contains(&upc) {
                                return Err(CoreError::Validation(format!(
                                    "Unidades por case deve estar entre 1 e {MAX_BATCH_QUANTITY}."
                                )));
                            }
                            let cases_count = (inp.quantity + upc - 1) / upc;
                            let (case_start, case_end) = stores
                                .inventory()
                                .reserve_patrimony_block(
                                    &session.tenant_id,
                                    DEFAULT_CONTAINER_COUNTER_KEY,
                                    cases_count,
                                )
                                .await?;

                            let base_name = dist
                                .name_prefix
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("Case {}", model.name));
                            crate::domain::validation::ensure_no_control_or_invisible_chars(
                                "name_prefix",
                                &base_name,
                            )?;
                            let cont_type =
                                dist.container_type.unwrap_or(ContainerType::FlightCase);

                            let mut first_case_code = String::new();
                            let mut last_case_code = String::new();
                            for (case_idx, case_seq) in (case_start..=case_end).enumerate() {
                                let code = format!("{DEFAULT_CONTAINER_COUNTER_KEY}-{case_seq:04}");
                                if case_idx == 0 {
                                    first_case_code = code.clone();
                                }
                                last_case_code = code.clone();
                                let full_name = format!("{base_name} #{}", case_idx + 1);
                                let truncated_name: String = full_name
                                    .chars()
                                    .take(MAX_CONTAINER_NAME_LEN)
                                    .collect();
                                let container = EquipmentContainer {
                                    id: Uuid::now_v7().to_string(),
                                    tenant_id: session.tenant_id.clone(),
                                    code,
                                    name: truncated_name,
                                    container_type: cont_type,
                                    status: ContainerStatus::Active,
                                    capacity: upc,
                                    current_warehouse_id: inp.warehouse_id.clone(),
                                    notes: Some(format!("Criado automaticamente no lote {batch_id}")),
                                    created_at: now.clone(),
                                    updated_at: now.clone(),
                                    deleted_at: None,
                                    created_by: Some(session.user_id.clone()),
                                };
                                stores.inventory().create_container(&container).await?;
                                batch_container_ids.push(container.id);
                            }

                            for (u_idx, slot) in unit_container_assignments.iter_mut().enumerate() {
                                let case_bucket = u_idx / (upc as usize);
                                *slot = Some(batch_container_ids[case_bucket].clone());
                            }
                            cases_audit_summary = format!(
                                " Distribuído em {cases_count} case(s) ({first_case_code} a {last_case_code}, até {upc} un/case)."
                            );
                        } else {
                            return Err(CoreError::Validation(
                                "Para distribuir o lote em cases, informe units_per_case ou existing_container_ids."
                                    .to_string(),
                            ));
                        }
                    }

                    let batch = UnitBatch {
                        id: batch_id.clone(),
                        tenant_id: session.tenant_id.clone(),
                        request_id: req_id,
                        equipment_model_id: inp.equipment_model_id.clone(),
                        supplier_id: inp.supplier_id.clone(),
                        invoice_number: inp.invoice_number.clone(),
                        acquisition_date: acq_date.clone(),
                        warranty_expires_at: inp.warranty_expires_at.clone(),
                        total_cost_cents: resolved_total_cost_cents,
                        cost_price_cents: avg_unit_cost_cents,
                        quantity: inp.quantity,
                        prefix_applied: raw_pattern.to_string(),
                        notes: inp.notes.clone(),
                        created_at: now.clone(),
                        created_by: session.user_id.clone(),
                        created_container_ids: batch_container_ids.clone(),
                    };

                    stores.inventory().create_unit_batch(&batch).await?;

                    let serials = inp.initial_serial_numbers.unwrap_or_default();
                    let move_reason = format!(
                        "Entrada em lote {} ({})",
                        batch.id, batch.prefix_applied
                    );

                    for (idx, seq) in (start_seq..=end_seq).enumerate() {
                        let tag = parsed_pattern.render(seq, &ctx)?;
                        let sn = serials.get(idx).and_then(|s| {
                            let trimmed = s.trim();
                            if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            }
                        });
                        let this_unit_cost = unit_costs.as_ref().map(|v| v[idx]);

                        let unit = EquipmentUnit {
                            id: Uuid::now_v7().to_string(),
                            tenant_id: session.tenant_id.clone(),
                            equipment_model_id: inp.equipment_model_id.clone(),
                            warehouse_id: inp.warehouse_id.clone(),
                            patrimony_tag: tag,
                            serial_number: sn,
                            status: UnitStatus::Available,
                            physical_condition: inp
                                .physical_condition
                                .unwrap_or(PhysicalCondition::New),
                            notes: inp.notes.clone(),
                            acquisition_date: acq_date.clone(),
                            warranty_expires_at: inp.warranty_expires_at.clone(),
                            acquisition_cost_cents: this_unit_cost,
                            supplier_id: inp.supplier_id.clone(),
                            invoice_number: inp.invoice_number.clone(),
                            origin: UnitOrigin::Own,
                            return_by: None,
                            usage_hours: 0,
                            location_note: None,
                            batch_id: Some(batch_id.clone()),
                            container_id: unit_container_assignments[idx].clone(),
                            active: true,
                            created_at: now.clone(),
                            updated_at: now.clone(),
                            deleted_at: None,
                            created_by: Some(session.user_id.clone()),
                        };

                        stores.inventory().create_unit(&unit).await?;

                        // UM movimento PurchaseIn por unidade criada com reference_id = batch.id
                        let movement = StockMovement {
                            id: Uuid::now_v7().to_string(),
                            tenant_id: session.tenant_id.clone(),
                            equipment_model_id: inp.equipment_model_id.clone(),
                            equipment_unit_id: Some(unit.id.clone()),
                            from_warehouse_id: None,
                            to_warehouse_id: Some(inp.warehouse_id.clone()),
                            movement_type: StockMovementType::PurchaseIn,
                            quantity: 1,
                            previous_unit_status: None,
                            new_unit_status: Some(UnitStatus::Available),
                            reason: move_reason.clone(),
                            reference_id: Some(batch.id.clone()),
                            performed_by_user_id: session.user_id.clone(),
                            created_at: now.clone(),
                        };
                        stores.inventory().record_stock_movement(&movement).await?;
                    }

                    let audit = build_audit_entry(
                        &session.tenant_id,
                        Some(&session.user_id),
                        "unit_batch:create",
                        "unit_batch",
                        &batch.id,
                        &format!(
                            "Lote '{}' criado com {} unidades do modelo '{}' no depósito '{}'. Faixa patrimonial: {} a {}.{}",
                            batch.id,
                            batch.quantity,
                            model.name,
                            wh.name,
                            start_seq,
                            end_seq,
                            cases_audit_summary,
                        ),
                    );
                    stores.audit().append(&audit).await?;

                    Ok(batch)
                })
            })
            .await?;

        if !session.has_permission(crate::domain::permission::PERM_FINANCE_READ) {
            batch.total_cost_cents = None;
            batch.cost_price_cents = None;
            batch.supplier_id = None;
            batch.invoice_number = None;
        }

        Ok(batch)
    }

    pub async fn list_unit_batches(
        &self,
        session: &SessionInfo,
        filter: &UnitBatchFilter,
    ) -> Result<Vec<UnitBatchDetails>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        let mut batches = self
            .stores
            .inventory
            .list_unit_batches(&session.tenant_id, filter)
            .await?;

        if !session.has_permission(crate::domain::permission::PERM_FINANCE_READ) {
            for b in &mut batches {
                b.batch.total_cost_cents = None;
                b.batch.cost_price_cents = None;
                b.batch.supplier_id = None;
                b.batch.invoice_number = None;
                b.supplier_name = None;
            }
        }

        Ok(batches)
    }

    pub async fn get_unit_batch(
        &self,
        session: &SessionInfo,
        id: &str,
    ) -> Result<UnitBatchDetails> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        let filter = UnitBatchFilter {
            limit: Some(200),
            ..Default::default()
        };
        let list = self
            .stores
            .inventory
            .list_unit_batches(&session.tenant_id, &filter)
            .await?;
        let maybe_batch = list.into_iter().find(|b| b.batch.id == id);
        let mut batch_details = maybe_batch
            .ok_or_else(|| CoreError::NotFound(format!("Lote '{id}' não encontrado.")))?;

        if !session.has_permission(crate::domain::permission::PERM_FINANCE_READ) {
            batch_details.batch.total_cost_cents = None;
            batch_details.batch.cost_price_cents = None;
            batch_details.batch.supplier_id = None;
            batch_details.batch.invoice_number = None;
            batch_details.supplier_name = None;
        }

        Ok(batch_details)
    }

    // ==========================================
    // 7. CONTÊINERES E FLIGHT CASES (Containers)
    // ==========================================

    pub async fn create_container(
        &self,
        session: &SessionInfo,
        input: &CreateEquipmentContainerInput,
    ) -> Result<EquipmentContainer> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let name = input.name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_CONTAINER_NAME_LEN {
            return Err(CoreError::Validation(format!(
                "Nome do contêiner é obrigatório e deve ter até {MAX_CONTAINER_NAME_LEN} caracteres."
            )));
        }
        crate::domain::validation::ensure_no_control_or_invisible_chars("name", &name)?;

        let explicit_code = match input
            .code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(c) => Some(validate_container_code(c)?),
            None => None,
        };

        let session_clone = session.clone();
        let input_clone = input.clone();
        let name_clone = name.clone();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let inp = input_clone.clone();
            let name = name_clone.clone();
            let explicit_code = explicit_code.clone();
            Box::pin(async move {
                let wh = stores
                    .inventory()
                    .find_warehouse_by_id(&session.tenant_id, &inp.current_warehouse_id)
                    .await?
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "Depósito '{}' não encontrado.",
                            inp.current_warehouse_id
                        ))
                    })?;
                if !wh.active || wh.deleted_at.is_some() {
                    return Err(CoreError::Validation(
                        "Depósito inválido ou inativo.".to_string(),
                    ));
                }

                // Se etiqueta não informada manualmente, gera atomicamente via contador chave "CASE"
                let code = match explicit_code {
                    Some(c) => c,
                    None => {
                        let (seq, _) = stores
                            .inventory()
                            .reserve_patrimony_block(
                                &session.tenant_id,
                                DEFAULT_CONTAINER_COUNTER_KEY,
                                1,
                            )
                            .await?;
                        format!("{DEFAULT_CONTAINER_COUNTER_KEY}-{seq:04}")
                    }
                };

                let existing = stores
                    .inventory()
                    .find_container_by_code(&session.tenant_id, &code)
                    .await?;
                if existing.is_some() {
                    return Err(CoreError::Conflict(format!(
                        "Já existe um contêiner ativo com a etiqueta '{code}'."
                    )));
                }

                let now = Utc::now().to_rfc3339();
                let container = EquipmentContainer {
                    id: Uuid::now_v7().to_string(),
                    tenant_id: session.tenant_id.clone(),
                    code,
                    name,
                    container_type: inp.container_type,
                    status: ContainerStatus::Active,
                    capacity: inp.capacity.unwrap_or(1).max(1),
                    current_warehouse_id: inp.current_warehouse_id.clone(),
                    notes: inp.notes.clone(),
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    deleted_at: None,
                    created_by: Some(session.user_id.clone()),
                };

                stores.inventory().create_container(&container).await?;

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "container:create",
                    "container",
                    &container.id,
                    &format!(
                        "Contêiner '{}' ({}) cadastrado no depósito '{}'.",
                        container.name, container.code, wh.name
                    ),
                );
                stores.audit().append(&audit).await?;

                Ok(container)
            })
        })
        .await
    }

    pub async fn update_container(
        &self,
        session: &SessionInfo,
        id: &str,
        input: &UpdateEquipmentContainerInput,
    ) -> Result<EquipmentContainer> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let code = validate_container_code(&input.code)?;
        let name = input.name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_CONTAINER_NAME_LEN {
            return Err(CoreError::Validation(format!(
                "Nome do contêiner é obrigatório e deve ter até {MAX_CONTAINER_NAME_LEN} caracteres."
            )));
        }

        let existing = self
            .stores
            .inventory
            .find_container_by_id(&session.tenant_id, id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Contêiner '{id}' não encontrado.")))?;

        if existing.status == ContainerStatus::Decommissioned {
            return Err(CoreError::Validation(
                "Contêiner baixado é somente leitura e não pode ser alterado.".to_string(),
            ));
        }

        if existing.updated_at != input.expected_updated_at {
            return Err(CoreError::Conflict("O contêiner foi modificado por outro usuário. Recarregue os dados e tente novamente.".to_string()));
        }

        if existing.code != code {
            if let Some(conflict) = self
                .stores
                .inventory
                .find_container_by_code(&session.tenant_id, &code)
                .await?
            {
                if conflict.id != existing.id {
                    return Err(CoreError::Conflict(format!(
                        "Já existe um contêiner ativo com a etiqueta '{code}'."
                    )));
                }
            }
        }

        let now = Utc::now().to_rfc3339();
        let updated = EquipmentContainer {
            id: existing.id,
            tenant_id: existing.tenant_id,
            code,
            name,
            container_type: input.container_type,
            status: existing.status,
            capacity: input.capacity.unwrap_or(existing.capacity).max(1),
            current_warehouse_id: input.current_warehouse_id.clone(),
            notes: input.notes.clone(),
            created_at: existing.created_at,
            updated_at: now,
            deleted_at: None,
            created_by: existing.created_by,
        };

        self.stores.inventory.update_container(&updated).await?;

        let audit = build_audit_entry(
            &session.tenant_id,
            Some(&session.user_id),
            "container:update",
            "container",
            &updated.id,
            &format!(
                "Contêiner '{}' ({}) atualizado.",
                updated.name, updated.code
            ),
        );
        self.stores.audit.append(&audit).await?;

        Ok(updated)
    }

    pub async fn delete_container(&self, session: &SessionInfo, id: &str) -> Result<()> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let container = self
            .stores
            .inventory
            .find_container_by_id(&session.tenant_id, id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Contêiner '{id}' não encontrado.")))?;

        let units_count = self
            .stores
            .inventory
            .count_container_units(&session.tenant_id, id)
            .await?;
        if units_count > 0 {
            return Err(CoreError::Validation(format!(
                "Não é possível baixar o contêiner '{}': ainda existem {units_count} unidade(s) acondicionada(s) nele.",
                container.code
            )));
        }

        self.stores
            .inventory
            .delete_container(&session.tenant_id, id)
            .await?;

        let audit = build_audit_entry(
            &session.tenant_id,
            Some(&session.user_id),
            "container:delete",
            "container",
            id,
            &format!(
                "Contêiner '{}' ({}) excluído.",
                container.name, container.code
            ),
        );
        self.stores.audit.append(&audit).await?;

        Ok(())
    }

    pub async fn list_containers(
        &self,
        session: &SessionInfo,
        warehouse_id: Option<&str>,
    ) -> Result<Vec<EquipmentContainerWithCount>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .list_containers(&session.tenant_id, warehouse_id)
            .await
    }

    pub async fn get_container(
        &self,
        session: &SessionInfo,
        id: &str,
    ) -> Result<EquipmentContainer> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .find_container_by_id(&session.tenant_id, id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Contêiner '{id}' não encontrado.")))
    }

    pub async fn list_container_units(
        &self,
        session: &SessionInfo,
        container_id: &str,
    ) -> Result<Vec<EquipmentUnit>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        let mut units = self
            .stores
            .inventory
            .list_container_units(&session.tenant_id, container_id)
            .await?;
        for u in &mut units {
            sanitize_unit_financials(u, session);
        }
        Ok(units)
    }

    pub async fn transfer_container(
        &self,
        session: &SessionInfo,
        input: &TransferContainerInput,
    ) -> Result<EquipmentContainer> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;

        let session_clone = session.clone();
        let input_clone = input.clone();

        let updated_container = self
            .run_transaction(|stores| {
                let session = session_clone.clone();
                let inp = input_clone.clone();
                Box::pin(async move {
                    let container = stores
                        .inventory()
                        .find_container_by_id(&session.tenant_id, &inp.container_id)
                        .await?
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "Contêiner '{}' não encontrado.",
                                inp.container_id
                            ))
                        })?;

                    if container.status == ContainerStatus::Decommissioned {
                        return Err(CoreError::Validation(
                            "Contêiner baixado não pode ser transferido.".to_string(),
                        ));
                    }

                    let origin_wh_id = container.current_warehouse_id.clone();
                    if origin_wh_id == inp.destination_warehouse_id {
                        return Err(CoreError::Validation(
                            "O depósito de destino deve ser diferente do depósito de origem do contêiner.".to_string(),
                        ));
                    }

                    let dest_wh = stores
                        .inventory()
                        .find_warehouse_by_id(&session.tenant_id, &inp.destination_warehouse_id)
                        .await?
                        .ok_or_else(|| CoreError::NotFound("Depósito de destino não encontrado.".to_string()))?;
                    if !dest_wh.active || dest_wh.deleted_at.is_some() {
                        return Err(CoreError::Validation("Depósito de destino inválido ou inativo.".to_string()));
                    }

                    let units = stores
                        .inventory()
                        .list_container_units(&session.tenant_id, &container.id)
                        .await?;

                    for u in &units {
                        if u.status == UnitStatus::Decommissioned || u.status == UnitStatus::Lost {
                            return Err(CoreError::Validation(format!(
                                "Unidade '{}' possui status '{:?}' e não pode ser transferida junto com o contêiner.",
                                u.patrimony_tag, u.status
                            )));
                        }
                    }

                    let now = Utc::now().to_rfc3339();
                    let reason_str = inp.reason.unwrap_or_else(|| {
                        format!("Transferência do contêiner {} ({})", container.name, container.code)
                    });

                    let mut movements = Vec::with_capacity(units.len());
                    for u in &units {
                        movements.push(StockMovement {
                            id: Uuid::now_v7().to_string(),
                            tenant_id: session.tenant_id.clone(),
                            equipment_model_id: u.equipment_model_id.clone(),
                            equipment_unit_id: Some(u.id.clone()),
                            from_warehouse_id: Some(origin_wh_id.clone()),
                            to_warehouse_id: Some(dest_wh.id.clone()),
                            movement_type: StockMovementType::TransferOut,
                            quantity: 1,
                            previous_unit_status: Some(u.status),
                            new_unit_status: Some(u.status),
                            reason: reason_str.clone(),
                            reference_id: Some(container.id.clone()),
                            performed_by_user_id: session.user_id.clone(),
                            created_at: now.clone(),
                        });
                    }

                    stores
                        .inventory()
                        .transfer_container_and_units(
                            &session.tenant_id,
                            &container.id,
                            &dest_wh.id,
                            &movements,
                        )
                        .await?;

                    let audit = build_audit_entry(
                        &session.tenant_id,
                        Some(&session.user_id),
                        "container:transfer",
                        "container",
                        &container.id,
                        &format!(
                            "Contêiner '{}' ({}) e suas {} unidades transferidos para o depósito '{}'.",
                            container.name,
                            container.code,
                            units.len(),
                            dest_wh.name
                        ),
                    );
                    stores.audit().append(&audit).await?;

                    let mut updated = container;
                    updated.current_warehouse_id = dest_wh.id;
                    updated.updated_at = now;
                    Ok(updated)
                })
            })
            .await?;

        Ok(updated_container)
    }

    pub async fn assign_unit_to_container(
        &self,
        session: &SessionInfo,
        input: &AssignUnitToContainerInput,
    ) -> Result<()> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;

        let unit = self
            .stores
            .inventory
            .find_unit_by_id(&session.tenant_id, &input.unit_id)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Unidade '{}' não encontrada.", input.unit_id))
            })?;

        if let Some(ref cid) = input.container_id {
            if unit.status == UnitStatus::Decommissioned || unit.status == UnitStatus::Lost {
                return Err(CoreError::Validation(
                    "Unidades perdidas ou baixadas não podem ser empacotadas em contêineres."
                        .to_string(),
                ));
            }

            let container = self
                .stores
                .inventory
                .find_container_by_id(&session.tenant_id, cid)
                .await?
                .ok_or_else(|| CoreError::NotFound(format!("Contêiner '{cid}' não encontrado.")))?;

            if container.status == ContainerStatus::Decommissioned {
                return Err(CoreError::Validation(
                    "Não é possível empacotar unidades em um contêiner baixado.".to_string(),
                ));
            }

            if container.current_warehouse_id != unit.warehouse_id {
                return Err(CoreError::Validation(
                    "A unidade deve estar no mesmo depósito do contêiner para ser empacotada."
                        .to_string(),
                ));
            }

            let current_count = self
                .stores
                .inventory
                .count_container_units(&session.tenant_id, cid)
                .await?;
            if current_count >= container.capacity {
                return Err(CoreError::Validation(format!(
                    "Contêiner atingiu sua capacidade máxima ({} unidades).",
                    container.capacity
                )));
            }
        }

        self.stores
            .inventory
            .set_unit_container(
                &session.tenant_id,
                &input.unit_id,
                input.container_id.as_deref(),
            )
            .await?;

        let audit = build_audit_entry(
            &session.tenant_id,
            Some(&session.user_id),
            "container:assign_unit",
            "equipment_unit",
            &input.unit_id,
            &format!(
                "Unidade '{}' {} contêiner.",
                unit.patrimony_tag,
                if input.container_id.is_some() {
                    "associada ao"
                } else {
                    "removida do"
                }
            ),
        );
        self.stores.audit.append(&audit).await?;

        Ok(())
    }

    // ==========================================
    // 8. MODELOS DE ETIQUETAS (Label Templates)
    // ==========================================

    pub async fn create_label_template(
        &self,
        session: &SessionInfo,
        input: &CreateLabelTemplateInput,
    ) -> Result<LabelTemplate> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(CoreError::Validation(
                "Nome do modelo de etiqueta é obrigatório.".to_string(),
            ));
        }
        if name.chars().count() > MAX_TEMPLATE_NAME_LEN {
            return Err(CoreError::Validation(format!(
                "Nome do modelo de etiqueta não pode exceder {MAX_TEMPLATE_NAME_LEN} caracteres."
            )));
        }
        validate_safe_label_text("name", &name)?;
        if let Some(ref desc) = input.description {
            validate_safe_label_text("description", desc)?;
        }

        let columns = input.columns.unwrap_or(1);
        let rows = input.rows.unwrap_or(1);
        let top_margin_mm = input.top_margin_mm.unwrap_or(0.0);
        let left_margin_mm = input.left_margin_mm.unwrap_or(0.0);

        validate_label_template_dimensions(
            input.width_mm,
            input.height_mm,
            columns,
            rows,
            input.horizontal_pitch_mm,
            input.vertical_pitch_mm,
            top_margin_mm,
            left_margin_mm,
        )?;

        let layout_fields = match &input.layout_fields {
            Some(fields) => {
                validate_layout_fields(fields, input.width_mm, input.height_mm)?;
                fields.clone()
            }
            None => default_layout_fields(input.width_mm, input.height_mm),
        };

        let now = Utc::now().to_rfc3339();
        let template = LabelTemplate {
            id: Uuid::now_v7().to_string(),
            tenant_id: session.tenant_id.clone(),
            name,
            description: input.description.clone(),
            media_type: input.media_type,
            width_mm: input.width_mm,
            height_mm: input.height_mm,
            columns,
            rows,
            horizontal_pitch_mm: input.horizontal_pitch_mm,
            vertical_pitch_mm: input.vertical_pitch_mm,
            top_margin_mm,
            left_margin_mm,
            include_barcode: input.include_barcode.unwrap_or(true),
            barcode_type: input.barcode_type.unwrap_or(BarcodeType::Code128),
            include_qr: input.include_qr.unwrap_or(true),
            include_logo: input.include_logo.unwrap_or(false),
            include_model_name: input.include_model_name.unwrap_or(true),
            include_serial_number: input.include_serial_number.unwrap_or(true),
            layout_fields,
            is_default: input.is_default.unwrap_or(false),
            active: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
        };

        self.stores
            .inventory
            .create_label_template(&template)
            .await?;

        let audit = build_audit_entry(
            &session.tenant_id,
            Some(&session.user_id),
            "label_template:create",
            "label_template",
            &template.id,
            &format!("Modelo de etiqueta '{}' criado.", template.name),
        );
        self.stores.audit.append(&audit).await?;

        Ok(template)
    }

    pub async fn update_label_template(
        &self,
        session: &SessionInfo,
        id: &str,
        input: &UpdateLabelTemplateInput,
    ) -> Result<LabelTemplate> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(CoreError::Validation(
                "Nome do modelo de etiqueta é obrigatório.".to_string(),
            ));
        }
        if name.chars().count() > MAX_TEMPLATE_NAME_LEN {
            return Err(CoreError::Validation(format!(
                "Nome do modelo de etiqueta não pode exceder {MAX_TEMPLATE_NAME_LEN} caracteres."
            )));
        }
        validate_safe_label_text("name", &name)?;
        if let Some(ref desc) = input.description {
            validate_safe_label_text("description", desc)?;
        }

        let existing = self
            .stores
            .inventory
            .find_label_template_by_id(&session.tenant_id, id)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Modelo de etiqueta '{id}' não encontrado."))
            })?;

        if existing.updated_at != input.expected_updated_at {
            return Err(CoreError::Conflict("O modelo de etiqueta foi alterado por outro usuário. Recarregue os dados e tente novamente.".to_string()));
        }

        let columns = input.columns.unwrap_or(existing.columns);
        let rows = input.rows.unwrap_or(existing.rows);
        let horizontal_pitch_mm = input.horizontal_pitch_mm.or(existing.horizontal_pitch_mm);
        let vertical_pitch_mm = input.vertical_pitch_mm.or(existing.vertical_pitch_mm);
        let top_margin_mm = input.top_margin_mm.unwrap_or(existing.top_margin_mm);
        let left_margin_mm = input.left_margin_mm.unwrap_or(existing.left_margin_mm);

        validate_label_template_dimensions(
            input.width_mm,
            input.height_mm,
            columns,
            rows,
            horizontal_pitch_mm,
            vertical_pitch_mm,
            top_margin_mm,
            left_margin_mm,
        )?;

        let layout_fields = match &input.layout_fields {
            Some(fields) => {
                validate_layout_fields(fields, input.width_mm, input.height_mm)?;
                fields.clone()
            }
            None => {
                validate_layout_fields(&existing.layout_fields, input.width_mm, input.height_mm)?;
                existing.layout_fields
            }
        };

        let now = Utc::now().to_rfc3339();
        let updated = LabelTemplate {
            id: existing.id,
            tenant_id: existing.tenant_id,
            name,
            description: input.description.clone().or(existing.description),
            media_type: input.media_type,
            width_mm: input.width_mm,
            height_mm: input.height_mm,
            columns,
            rows,
            horizontal_pitch_mm,
            vertical_pitch_mm,
            top_margin_mm,
            left_margin_mm,
            include_barcode: input.include_barcode.unwrap_or(existing.include_barcode),
            barcode_type: input.barcode_type.unwrap_or(existing.barcode_type),
            include_qr: input.include_qr.unwrap_or(existing.include_qr),
            include_logo: input.include_logo.unwrap_or(existing.include_logo),
            include_model_name: input
                .include_model_name
                .unwrap_or(existing.include_model_name),
            include_serial_number: input
                .include_serial_number
                .unwrap_or(existing.include_serial_number),
            layout_fields,
            is_default: input.is_default.unwrap_or(existing.is_default),
            active: existing.active,
            created_at: existing.created_at,
            updated_at: now,
            deleted_at: None,
        };

        self.stores
            .inventory
            .update_label_template(&updated)
            .await?;

        let audit = build_audit_entry(
            &session.tenant_id,
            Some(&session.user_id),
            "label_template:update",
            "label_template",
            &updated.id,
            &format!("Modelo de etiqueta '{}' atualizado.", updated.name),
        );
        self.stores.audit.append(&audit).await?;

        Ok(updated)
    }

    pub async fn delete_label_template(&self, session: &SessionInfo, id: &str) -> Result<()> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        let template = self
            .stores
            .inventory
            .find_label_template_by_id(&session.tenant_id, id)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Modelo de etiqueta '{id}' não encontrado."))
            })?;

        self.stores
            .inventory
            .delete_label_template(&session.tenant_id, id)
            .await?;

        let audit = build_audit_entry(
            &session.tenant_id,
            Some(&session.user_id),
            "label_template:delete",
            "label_template",
            id,
            &format!("Modelo de etiqueta '{}' excluído.", template.name),
        );
        self.stores.audit.append(&audit).await?;

        Ok(())
    }

    pub async fn list_label_templates(&self, session: &SessionInfo) -> Result<Vec<LabelTemplate>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .list_label_templates(&session.tenant_id)
            .await
    }

    pub async fn get_default_label_template(
        &self,
        session: &SessionInfo,
    ) -> Result<Option<LabelTemplate>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .get_default_label_template(&session.tenant_id)
            .await
    }

    // ==========================================
    // 9. LOGS DE IMPRESSÃO (Label Print Logs)
    // ==========================================

    pub async fn record_label_print_log(
        &self,
        session: &SessionInfo,
        input: &RecordLabelPrintLogInput,
    ) -> Result<LabelPrintLog> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        if input.unit_ids.is_empty() || input.unit_ids.len() > MAX_PRINT_LOG_UNIT_IDS {
            return Err(CoreError::Validation(format!(
                "Um registro de impressão deve conter entre 1 e {MAX_PRINT_LOG_UNIT_IDS} unidades (recebido: {}).",
                input.unit_ids.len()
            )));
        }
        if input.total_printed <= 0 || input.total_printed > MAX_PRINT_LOG_UNIT_IDS as i64 {
            return Err(CoreError::Validation(format!(
                "A contagem de etiquetas impressas deve estar entre 1 e {MAX_PRINT_LOG_UNIT_IDS}."
            )));
        }
        if input.unit_ids.len() as i64 != input.total_printed {
            return Err(CoreError::Validation(format!(
                "A quantidade de unit_ids ({}) deve ser exatamente igual a total_printed ({}).",
                input.unit_ids.len(),
                input.total_printed
            )));
        }

        let mut clean_unit_ids = Vec::with_capacity(input.unit_ids.len());
        let mut seen = std::collections::HashSet::with_capacity(input.unit_ids.len());
        for uid in &input.unit_ids {
            let trimmed = uid.trim();
            if trimmed.is_empty() || trimmed.len() > 128 {
                return Err(CoreError::Validation(
                    "Lista de unit_ids contém identificador inválido.".to_string(),
                ));
            }
            crate::domain::validation::ensure_no_control_or_invisible_chars("unit_id", trimmed)?;
            if !seen.insert(trimmed.to_string()) {
                return Err(CoreError::Validation(format!(
                    "Lista de unit_ids contém identificador duplicado ('{trimmed}')."
                )));
            }
            clean_unit_ids.push(trimmed.to_string());
        }

        let existing_count = self
            .stores
            .inventory
            .count_existing_units_by_ids(&session.tenant_id, &clean_unit_ids)
            .await?;
        if existing_count != clean_unit_ids.len() as i64 {
            return Err(CoreError::Validation(format!(
                "Nem todos os unit_ids informados existem na empresa atual (encontrados {existing_count} de {}).",
                clean_unit_ids.len()
            )));
        }

        if let Some(ref reprint_id) = input.reprint_of {
            let orig = self
                .stores
                .inventory
                .find_label_print_log_by_id(&session.tenant_id, reprint_id)
                .await?;
            if orig.is_none() {
                return Err(CoreError::NotFound(format!(
                    "Registro original de impressão '{reprint_id}' não encontrado para reimpressão."
                )));
            }
        }

        let unit_ids_json = serde_json::to_string(&clean_unit_ids).map_err(|e| {
            CoreError::Validation(format!("Falha ao serializar unit_ids_json: {e}"))
        })?;

        let now = Utc::now().to_rfc3339();
        let log = LabelPrintLog {
            id: Uuid::now_v7().to_string(),
            tenant_id: session.tenant_id.clone(),
            template_id: input.template_id.clone(),
            unit_ids_json,
            batch_id: input.batch_id.clone(),
            reprint_of: input.reprint_of.clone(),
            total_printed: input.total_printed,
            printed_by: session.user_id.clone(),
            printed_at: now,
        };

        self.stores.inventory.record_label_print_log(&log).await?;

        let audit = build_audit_entry(
            &session.tenant_id,
            Some(&session.user_id),
            "label_print:log",
            "label_print_log",
            &log.id,
            &format!("Impressão de {} etiqueta(s) registrada.", log.total_printed),
        );
        self.stores.audit.append(&audit).await?;

        Ok(log)
    }

    pub async fn list_label_print_logs(
        &self,
        session: &SessionInfo,
        limit: usize,
    ) -> Result<Vec<LabelPrintLog>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;
        self.stores
            .inventory
            .list_label_print_logs(&session.tenant_id, limit)
            .await
    }

    /// Monta os payloads públicos canônicos para impressão de etiquetas de unidades,
    /// lotes completos e/ou contêineres (cases), sem expor nenhum dado financeiro.
    pub async fn get_label_payloads(
        &self,
        session: &SessionInfo,
        input: &GetLabelPayloadsInput,
    ) -> Result<Vec<LabelPayloadItem>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;

        // 1. Resolve identidade pública da locadora (nome + logo)
        let branding = self
            .stores
            .branding
            .get_by_tenant_id(&session.tenant_id)
            .await?;
        let (company_name, company_logo_url) = match branding {
            Some(b) => (b.company_name, b.logo_url),
            None => {
                let tenant_name = self
                    .stores
                    .tenants
                    .find_by_id(&session.tenant_id)
                    .await?
                    .map(|t| t.name)
                    .unwrap_or_else(|| "EventRent".to_string());
                (tenant_name, None)
            }
        };

        let mut units: Vec<EquipmentUnit> = Vec::new();
        let mut seen_unit_ids = std::collections::HashSet::<String>::new();

        // 2. Unidades de um lote (se informado)
        if let Some(ref raw_batch_id) = input.batch_id {
            let batch_id = raw_batch_id.trim();
            if !batch_id.is_empty() {
                let _batch = self
                    .stores
                    .inventory
                    .find_unit_batch_by_id(&session.tenant_id, batch_id)
                    .await?
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "Lote de tombamento '{batch_id}' não encontrado."
                        ))
                    })?;

                let batch_units = self
                    .stores
                    .inventory
                    .list_units(
                        &session.tenant_id,
                        &EquipmentUnitFilter {
                            batch_id: Some(batch_id.to_string()),
                            limit: Some(MAX_PRINT_LOG_UNIT_IDS),
                            ..Default::default()
                        },
                    )
                    .await?;
                for u in batch_units {
                    if seen_unit_ids.insert(u.id.clone()) {
                        units.push(u);
                    }
                }
            }
        }

        // 3. Unidades específicas por ID
        if let Some(ref unit_ids) = input.unit_ids {
            if unit_ids.len() > MAX_PRINT_LOG_UNIT_IDS {
                return Err(CoreError::Validation(format!(
                    "Máximo de {MAX_PRINT_LOG_UNIT_IDS} unidades por solicitação de etiquetas."
                )));
            }
            for raw_uid in unit_ids {
                let uid = raw_uid.trim();
                if uid.is_empty() {
                    continue;
                }
                if !seen_unit_ids.insert(uid.to_string()) {
                    continue;
                }
                let unit = self
                    .stores
                    .inventory
                    .find_unit_by_id(&session.tenant_id, uid)
                    .await?
                    .ok_or_else(|| {
                        CoreError::NotFound(format!("Unidade física '{uid}' não encontrada."))
                    })?;
                units.push(unit);
            }
        }

        // 4. Contêineres / Flight Cases por ID
        let mut containers: Vec<EquipmentContainer> = Vec::new();
        let mut seen_container_ids = std::collections::HashSet::<String>::new();
        if let Some(ref container_ids) = input.container_ids {
            if container_ids.len() > MAX_PRINT_LOG_UNIT_IDS {
                return Err(CoreError::Validation(format!(
                    "Máximo de {MAX_PRINT_LOG_UNIT_IDS} contêineres por solicitação de etiquetas."
                )));
            }
            for raw_cid in container_ids {
                let cid = raw_cid.trim();
                if cid.is_empty() {
                    continue;
                }
                if !seen_container_ids.insert(cid.to_string()) {
                    continue;
                }
                let container = self
                    .stores
                    .inventory
                    .find_container_by_id(&session.tenant_id, cid)
                    .await?
                    .ok_or_else(|| {
                        CoreError::NotFound(format!("Contêiner '{cid}' não encontrado."))
                    })?;
                containers.push(container);
            }
        }

        // 5. Cache de nomes de modelo e categoria para evitar consultas repetidas em lotes
        let mut model_cache: std::collections::HashMap<String, (String, Option<String>)> =
            std::collections::HashMap::new();
        let mut category_cache: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();

        let mut payloads = Vec::with_capacity(units.len() + containers.len());

        for u in units {
            let (model_name, category_name) =
                if let Some(cached) = model_cache.get(&u.equipment_model_id) {
                    cached.clone()
                } else {
                    let entry = match self
                        .stores
                        .catalog
                        .find_model_by_id(&session.tenant_id, &u.equipment_model_id)
                        .await?
                    {
                        Some(m) => {
                            let cat_name = if let Some(cn) = category_cache.get(&m.category_id) {
                                Some(cn.clone())
                            } else {
                                match self
                                    .stores
                                    .catalog
                                    .find_category_by_id(&session.tenant_id, &m.category_id)
                                    .await?
                                {
                                    Some(cat) => {
                                        category_cache.insert(cat.id.clone(), cat.name.clone());
                                        Some(cat.name)
                                    }
                                    None => None,
                                }
                            };
                            (m.name, cat_name)
                        }
                        None => ("Modelo não identificado".to_string(), None),
                    };
                    model_cache.insert(u.equipment_model_id.clone(), entry.clone());
                    entry
                };

            let qr_text = build_canonical_qr_payload(&u.patrimony_tag);
            payloads.push(LabelPayloadItem {
                kind: LabelEntityKind::Unit,
                entity_id: u.id,
                patrimony_tag: u.patrimony_tag,
                model_name,
                category_name,
                serial_number: u.serial_number,
                company_name: company_name.clone(),
                company_logo_url: company_logo_url.clone(),
                qr_text,
            });
        }

        for c in containers {
            let cat_label = match c.container_type {
                ContainerType::FlightCase => "Flight Case",
                ContainerType::Rack => "Rack",
                ContainerType::Bag => "Bag",
                ContainerType::Pallet => "Pallet",
                ContainerType::Custom => "Contêiner",
            };
            let qr_text = build_canonical_qr_payload(&c.code);
            payloads.push(LabelPayloadItem {
                kind: LabelEntityKind::Container,
                entity_id: c.id,
                patrimony_tag: c.code,
                model_name: c.name,
                category_name: Some(cat_label.to_string()),
                serial_number: None,
                company_name: company_name.clone(),
                company_logo_url: company_logo_url.clone(),
                qr_text,
            });
        }

        Ok(payloads)
    }

    // ==========================================
    // 10. CONFIGURAÇÕES GLOBAIS DE ETIQUETAS (tenant_setting)
    // ==========================================

    /// Retorna as configurações globais de etiquetas da empresa (`labels.default_pattern`,
    /// `labels.default_prefix`), exigindo permissão `settings:read`.
    pub async fn get_label_settings(&self, session: &SessionInfo) -> Result<LabelSettings> {
        self.check_session_and_permission(session, PERM_SETTINGS_READ)?;
        load_label_settings_from_store(self.stores.settings.as_ref(), &session.tenant_id).await
    }

    /// Atualiza o padrão global e prefixo padrão de etiquetas da empresa em `tenant_setting`
    /// com concorrência otimista (`expected_updated_at`) e registro em `audit_log`.
    /// Exige permissão `settings:manage`.
    pub async fn update_label_settings(
        &self,
        session: &SessionInfo,
        input: &UpdateLabelSettingsInput,
    ) -> Result<LabelSettings> {
        self.check_session_and_permission(session, PERM_SETTINGS_MANAGE)?;

        let parsed = LabelPattern::parse(&input.default_pattern)?;
        let prefix = validate_label_code(&input.default_prefix.trim().to_uppercase())?;

        let session_clone = session.clone();
        let expected = input.expected_updated_at.clone();
        let pattern_str = parsed.raw.clone();
        let prefix_str = prefix.clone();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let expected = expected.clone();
            let pattern_str = pattern_str.clone();
            let prefix_str = prefix_str.clone();
            Box::pin(async move {
                let current =
                    load_label_settings_from_store(stores.settings(), &session.tenant_id).await?;
                if let Some(ref exp) = expected {
                    if current.updated_at.as_deref() != Some(exp.as_str()) {
                        return Err(CoreError::Conflict(
                            "As configurações de etiquetas foram alteradas por outro usuário. Recarregue e tente novamente."
                                .to_string(),
                        ));
                    }
                } else if current.updated_at.is_some() {
                    // Se o registro já foi salvo antes e o cliente não enviou expected_updated_at,
                    // aceitamos apenas se None for explícito (compatibilidade), mas se enviou valor divergente, conflita acima.
                }

                let now = Utc::now().to_rfc3339();
                for (key, val) in [
                    (SETTING_LABEL_DEFAULT_PATTERN, pattern_str.clone()),
                    (SETTING_LABEL_DEFAULT_PREFIX, prefix_str.clone()),
                ] {
                    stores
                        .settings()
                        .upsert(&TenantSetting {
                            id: Uuid::now_v7().to_string(),
                            tenant_id: session.tenant_id.clone(),
                            setting_key: key.to_string(),
                            setting_value: val,
                            updated_at: now.clone(),
                            updated_by: Some(session.user_id.clone()),
                        })
                        .await?;
                }

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "settings:update_labels",
                    "tenant_setting",
                    SETTING_LABEL_DEFAULT_PATTERN,
                    &format!(
                        "Configurações globais de etiquetas atualizadas: padrão='{}', prefixo='{}'.",
                        pattern_str, prefix_str
                    ),
                );
                stores.audit().append(&audit).await?;

                Ok(LabelSettings {
                    default_pattern: pattern_str,
                    default_prefix: prefix_str,
                    updated_at: Some(now),
                })
            })
        })
        .await
    }

    /// Calcula a pré-visualização do próximo código de etiqueta SEM reservar nem avançar o contador.
    /// Exige `inventory:read` ou `settings:read`.
    pub async fn preview_next_label_code(
        &self,
        session: &SessionInfo,
        input: &PreviewNextLabelCodeInput,
    ) -> Result<PreviewNextLabelCodeResult> {
        if !session.has_permission(PERM_INVENTORY_READ)
            && !session.has_permission(PERM_SETTINGS_READ)
        {
            return Err(CoreError::Forbidden(
                "Permissão insuficiente para pré-visualizar códigos de etiquetas (requer 'inventory:read' ou 'settings:read')."
                    .to_string(),
            ));
        }

        let scheme = resolve_label_scheme(
            self.stores.settings.as_ref(),
            self.stores.catalog.as_ref(),
            &session.tenant_id,
            input.pattern.as_deref(),
            input.prefix.as_deref(),
            input.category_id.as_deref(),
            input.model_id.as_deref(),
            input.category_code_override.as_deref(),
            input.model_code_override.as_deref(),
        )
        .await?;

        let ctx = scheme.as_context();
        let current_seq = self
            .stores
            .inventory
            .peek_patrimony_counter(&session.tenant_id, &scheme.counter_key)
            .await?;
        let next_sequence = current_seq + 1;
        let next_code = scheme.parsed_pattern.render(next_sequence, &ctx)?;

        Ok(PreviewNextLabelCodeResult {
            counter_key: scheme.counter_key,
            resolved_pattern: scheme.parsed_pattern.raw,
            next_sequence,
            next_code,
        })
    }
}

/// Garante de forma idempotente a existência do depósito padrão ("Depósito principal", code = "PRINCIPAL")
/// para um tenant.
pub async fn ensure_default_inventory(
    tenant_id: &str,
    inventory: &dyn crate::store::InventoryStore,
) -> Result<Warehouse> {
    let warehouses = inventory.list_warehouses(tenant_id, true).await?;
    if let Some(default_wh) = warehouses
        .iter()
        .find(|w| w.is_default && w.deleted_at.is_none())
    {
        return Ok(default_wh.clone());
    }

    if let Some(wh_principal) = warehouses
        .iter()
        .find(|w| w.code == "PRINCIPAL" && w.deleted_at.is_none())
    {
        inventory
            .set_default_warehouse(tenant_id, &wh_principal.id)
            .await?;
        let mut wh = wh_principal.clone();
        wh.is_default = true;
        return Ok(wh);
    }

    let now = Utc::now().to_rfc3339();
    let warehouse = Warehouse {
        id: Uuid::now_v7().to_string(),
        tenant_id: tenant_id.to_string(),
        name: "Depósito principal".to_string(),
        code: "PRINCIPAL".to_string(),
        description: Some("Depósito padrão inicial da empresa".to_string()),
        address_line1: None,
        address_line2: None,
        city: None,
        state: None,
        postal_code: None,
        is_default: true,
        active: true,
        created_at: now.clone(),
        updated_at: now,
        deleted_at: None,
        created_by: None,
    };

    inventory.create_warehouse(&warehouse).await?;
    Ok(warehouse)
}
