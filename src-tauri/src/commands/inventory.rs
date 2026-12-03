use crate::guards::require_session;
use crate::AppState;
use eventrent_core::{
    AssignUnitToContainerInput, CreateEquipmentContainerInput, CreateEquipmentUnitInput,
    CreateLabelTemplateInput, CreateUnitBatchInput, CreateWarehouseInput,
    DecommissionEquipmentUnitInput, EquipmentContainer, EquipmentContainerWithCount, EquipmentUnit,
    EquipmentUnitDetails, EquipmentUnitFilter, EquipmentUnitListPage, GetLabelPayloadsInput,
    LabelPayloadItem, LabelPrintLog, LabelSettings, LabelTemplate, PreviewBatchResult,
    PreviewBatchUnitsInput, PreviewNextLabelCodeInput, PreviewNextLabelCodeResult,
    RecordLabelPrintLogInput, RecordStockMovementInput, StockBalance, StockMovement,
    StockMovementFilter, TransferContainerInput, UnitBatch, UnitBatchDetails, UnitBatchFilter,
    UpdateEquipmentContainerInput, UpdateEquipmentUnitInput, UpdateLabelSettingsInput,
    UpdateLabelTemplateInput, UpdateWarehouseInput, Warehouse,
};
use tauri::State;

// ==========================================
// 1. DEPÓSITOS (Warehouses)
// ==========================================

#[tauri::command]
pub async fn list_warehouses(
    state: State<'_, AppState>,
    include_inactive: Option<bool>,
) -> Result<Vec<Warehouse>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .list_warehouses(&session, include_inactive.unwrap_or(false))
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn get_warehouse(state: State<'_, AppState>, id: String) -> Result<Warehouse, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_warehouse(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn create_warehouse(
    state: State<'_, AppState>,
    input: CreateWarehouseInput,
) -> Result<Warehouse, String> {
    let session = require_session(&state).await?;
    state
        .services
        .create_warehouse(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn update_warehouse(
    state: State<'_, AppState>,
    id: String,
    input: UpdateWarehouseInput,
) -> Result<Warehouse, String> {
    let session = require_session(&state).await?;
    state
        .services
        .update_warehouse(&session, &id, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn set_default_warehouse(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let session = require_session(&state).await?;
    state
        .services
        .set_default_warehouse(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn delete_warehouse(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let session = require_session(&state).await?;
    state
        .services
        .delete_warehouse(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

// ==========================================
// 2. UNIDADES FÍSICAS (Equipment Units)
// ==========================================

#[tauri::command]
pub async fn list_equipment_units(
    state: State<'_, AppState>,
    filter: Option<EquipmentUnitFilter>,
) -> Result<EquipmentUnitListPage, String> {
    let session = require_session(&state).await?;
    let f = filter.unwrap_or_default();
    state
        .services
        .list_equipment_units(&session, &f)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn get_equipment_unit(
    state: State<'_, AppState>,
    id: String,
) -> Result<EquipmentUnitDetails, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_equipment_unit(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn create_equipment_unit(
    state: State<'_, AppState>,
    input: CreateEquipmentUnitInput,
) -> Result<EquipmentUnit, String> {
    let session = require_session(&state).await?;
    state
        .services
        .create_equipment_unit(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn update_equipment_unit(
    state: State<'_, AppState>,
    id: String,
    input: UpdateEquipmentUnitInput,
) -> Result<EquipmentUnit, String> {
    let session = require_session(&state).await?;
    state
        .services
        .update_equipment_unit(&session, &id, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn decommission_equipment_unit(
    state: State<'_, AppState>,
    id: String,
    input: DecommissionEquipmentUnitInput,
) -> Result<EquipmentUnit, String> {
    let session = require_session(&state).await?;
    state
        .services
        .decommission_equipment_unit(&session, &id, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn delete_equipment_unit(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let session = require_session(&state).await?;
    state
        .services
        .delete_equipment_unit(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

// ==========================================
// 3. ESTOQUE E SALDOS (Stock & Balances)
// ==========================================

#[tauri::command]
pub async fn get_stock_balance(
    state: State<'_, AppState>,
    warehouse_id: String,
    equipment_model_id: String,
) -> Result<StockBalance, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_stock_balance(&session, &warehouse_id, &equipment_model_id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn list_stock_balances(
    state: State<'_, AppState>,
    equipment_model_id: Option<String>,
    warehouse_id: Option<String>,
) -> Result<Vec<StockBalance>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .list_stock_balances(
            &session,
            equipment_model_id.as_deref(),
            warehouse_id.as_deref(),
        )
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn record_stock_movement(
    state: State<'_, AppState>,
    input: RecordStockMovementInput,
) -> Result<StockMovement, String> {
    let session = require_session(&state).await?;
    state
        .services
        .record_stock_movement(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn list_stock_movements(
    state: State<'_, AppState>,
    filter: Option<StockMovementFilter>,
) -> Result<Vec<StockMovement>, String> {
    let session = require_session(&state).await?;
    let f = filter.unwrap_or_default();
    state
        .services
        .list_stock_movements(&session, &f)
        .await
        .map_err(crate::map_core_err)
}

// ==========================================
// 4. LOTES DE TOMBAMENTO (Unit Batches)
// ==========================================

#[tauri::command]
pub async fn preview_batch_units(
    state: State<'_, AppState>,
    input: PreviewBatchUnitsInput,
) -> Result<PreviewBatchResult, String> {
    let session = require_session(&state).await?;
    state
        .services
        .preview_batch_units(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn create_unit_batch(
    state: State<'_, AppState>,
    input: CreateUnitBatchInput,
) -> Result<UnitBatch, String> {
    let session = require_session(&state).await?;
    state
        .services
        .create_unit_batch(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn list_unit_batches(
    state: State<'_, AppState>,
    filter: Option<UnitBatchFilter>,
) -> Result<Vec<UnitBatchDetails>, String> {
    let session = require_session(&state).await?;
    let f = filter.unwrap_or_default();
    state
        .services
        .list_unit_batches(&session, &f)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn get_unit_batch(
    state: State<'_, AppState>,
    id: String,
) -> Result<UnitBatchDetails, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_unit_batch(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

// ==========================================
// 5. CONTÊINERES / FLIGHT CASES (Equipment Containers)
// ==========================================

#[tauri::command]
pub async fn create_container(
    state: State<'_, AppState>,
    input: CreateEquipmentContainerInput,
) -> Result<EquipmentContainer, String> {
    let session = require_session(&state).await?;
    state
        .services
        .create_container(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn update_container(
    state: State<'_, AppState>,
    id: String,
    input: UpdateEquipmentContainerInput,
) -> Result<EquipmentContainer, String> {
    let session = require_session(&state).await?;
    state
        .services
        .update_container(&session, &id, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn delete_container(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let session = require_session(&state).await?;
    state
        .services
        .delete_container(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn list_containers(
    state: State<'_, AppState>,
    warehouse_id: Option<String>,
) -> Result<Vec<EquipmentContainerWithCount>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .list_containers(&session, warehouse_id.as_deref())
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn get_container(
    state: State<'_, AppState>,
    id: String,
) -> Result<EquipmentContainer, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_container(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn list_container_units(
    state: State<'_, AppState>,
    container_id: String,
) -> Result<Vec<EquipmentUnit>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .list_container_units(&session, &container_id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn transfer_container(
    state: State<'_, AppState>,
    input: TransferContainerInput,
) -> Result<EquipmentContainer, String> {
    let session = require_session(&state).await?;
    state
        .services
        .transfer_container(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn assign_unit_to_container(
    state: State<'_, AppState>,
    input: AssignUnitToContainerInput,
) -> Result<(), String> {
    let session = require_session(&state).await?;
    state
        .services
        .assign_unit_to_container(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

// ==========================================
// 6. MODELOS DE ETIQUETA E IMPRESSÃO (Labels & QR Code)
// ==========================================

#[tauri::command]
pub async fn create_label_template(
    state: State<'_, AppState>,
    input: CreateLabelTemplateInput,
) -> Result<LabelTemplate, String> {
    let session = require_session(&state).await?;
    state
        .services
        .create_label_template(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn update_label_template(
    state: State<'_, AppState>,
    id: String,
    input: UpdateLabelTemplateInput,
) -> Result<LabelTemplate, String> {
    let session = require_session(&state).await?;
    state
        .services
        .update_label_template(&session, &id, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn delete_label_template(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let session = require_session(&state).await?;
    state
        .services
        .delete_label_template(&session, &id)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn list_label_templates(
    state: State<'_, AppState>,
) -> Result<Vec<LabelTemplate>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .list_label_templates(&session)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn get_default_label_template(
    state: State<'_, AppState>,
) -> Result<Option<LabelTemplate>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_default_label_template(&session)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn record_label_print_log(
    state: State<'_, AppState>,
    input: RecordLabelPrintLogInput,
) -> Result<LabelPrintLog, String> {
    let session = require_session(&state).await?;
    state
        .services
        .record_label_print_log(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn list_label_print_logs(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<LabelPrintLog>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .list_label_print_logs(&session, limit.unwrap_or(50))
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn generate_qr_code_svg(
    state: State<'_, AppState>,
    payload: String,
) -> Result<String, String> {
    let _session = require_session(&state).await?;
    eventrent_core::generate_qr_code_svg(&payload).map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn get_label_payloads(
    state: State<'_, AppState>,
    input: GetLabelPayloadsInput,
) -> Result<Vec<LabelPayloadItem>, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_label_payloads(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn get_label_settings(state: State<'_, AppState>) -> Result<LabelSettings, String> {
    let session = require_session(&state).await?;
    state
        .services
        .get_label_settings(&session)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn update_label_settings(
    state: State<'_, AppState>,
    input: UpdateLabelSettingsInput,
) -> Result<LabelSettings, String> {
    let session = require_session(&state).await?;
    state
        .services
        .update_label_settings(&session, &input)
        .await
        .map_err(crate::map_core_err)
}

#[tauri::command]
pub async fn preview_next_label_code(
    state: State<'_, AppState>,
    input: PreviewNextLabelCodeInput,
) -> Result<PreviewNextLabelCodeResult, String> {
    let session = require_session(&state).await?;
    state
        .services
        .preview_next_label_code(&session, &input)
        .await
        .map_err(crate::map_core_err)
}
