use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::domain::user::SessionInfo;
use crate::domain::validation::ensure_no_control_or_invisible_chars;
use crate::error::{CoreError, Result};

pub const MAX_WAREHOUSE_NAME_LEN: usize = 120;
pub const MAX_WAREHOUSE_CODE_LEN: usize = 30;
pub const MAX_SERIAL_NUMBER_LEN: usize = 80;
pub const MAX_PATRIMONY_TAG_LEN: usize = 30;
pub const MAX_NOTES_LEN: usize = 2000;
pub const MAX_REASON_LEN: usize = 500;
pub const MAX_LOCATION_NOTE_LEN: usize = 250;
pub const MAX_INVOICE_NUMBER_LEN: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitStatus {
    Available,
    Maintenance,
    Damaged,
    Lost,
    Decommissioned,
}

impl UnitStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Maintenance => "maintenance",
            Self::Damaged => "damaged",
            Self::Lost => "lost",
            Self::Decommissioned => "decommissioned",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "available" => Ok(Self::Available),
            "maintenance" => Ok(Self::Maintenance),
            "damaged" => Ok(Self::Damaged),
            "lost" => Ok(Self::Lost),
            "decommissioned" => Ok(Self::Decommissioned),
            other => Err(CoreError::Validation(format!(
                "Status de unidade inválido: '{other}'. Valores permitidos: available, maintenance, damaged, lost, decommissioned."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UnitOrigin {
    #[default]
    Own,
    ThirdParty,
}

impl UnitOrigin {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::ThirdParty => "third_party",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "own" => Ok(Self::Own),
            "third_party" => Ok(Self::ThirdParty),
            other => Err(CoreError::Validation(format!(
                "Origem de unidade inválida: '{other}'. Valores permitidos: own, third_party."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicalCondition {
    New,
    Good,
    Fair,
    Poor,
    Damaged,
}

impl PhysicalCondition {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Good => "good",
            Self::Fair => "fair",
            Self::Poor => "poor",
            Self::Damaged => "damaged",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "new" => Ok(Self::New),
            "good" => Ok(Self::Good),
            "fair" => Ok(Self::Fair),
            "poor" => Ok(Self::Poor),
            "damaged" => Ok(Self::Damaged),
            other => Err(CoreError::Validation(format!(
                "Condição física inválida: '{other}'. Valores permitidos: new, good, fair, poor, damaged."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StockMovementType {
    #[default]
    PurchaseIn,
    ReturnIn,
    TransferOut,
    TransferIn,
    StatusChange,
    LossOut,
    DecommissionOut,
    AdjustmentIn,
    AdjustmentOut,
    RecoveryIn,
}

impl StockMovementType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PurchaseIn => "purchase_in",
            Self::ReturnIn => "return_in",
            Self::TransferOut => "transfer_out",
            Self::TransferIn => "transfer_in",
            Self::StatusChange => "status_change",
            Self::LossOut => "loss_out",
            Self::DecommissionOut => "decommission_out",
            Self::AdjustmentIn => "adjustment_in",
            Self::AdjustmentOut => "adjustment_out",
            Self::RecoveryIn => "recovery_in",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "purchase_in" => Ok(Self::PurchaseIn),
            "return_in" => Ok(Self::ReturnIn),
            "transfer_out" => Ok(Self::TransferOut),
            "transfer_in" => Ok(Self::TransferIn),
            "status_change" => Ok(Self::StatusChange),
            "loss_out" => Ok(Self::LossOut),
            "decommission_out" => Ok(Self::DecommissionOut),
            "adjustment_in" => Ok(Self::AdjustmentIn),
            "adjustment_out" => Ok(Self::AdjustmentOut),
            "recovery_in" => Ok(Self::RecoveryIn),
            other => Err(CoreError::Validation(format!(
                "Tipo de movimentação de estoque inválido: '{other}'."
            ))),
        }
    }
}

/// Efeitos calculados no saldo agregado (`stock_balance`) de origem e destino.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BalanceEffect {
    /// Efeito no saldo físico (`quantity_on_hand`) do depósito de origem
    pub from_on_hand_delta: i64,
    /// Efeito no saldo em manutenção (`quantity_maintenance`) do depósito de origem
    pub from_maintenance_delta: i64,
    /// Efeito no saldo físico (`quantity_on_hand`) do depósito de destino
    pub to_on_hand_delta: i64,
    /// Efeito no saldo em manutenção (`quantity_maintenance`) do depósito de destino
    pub to_maintenance_delta: i64,
}

/// Função pura canônica documentada no ADR-0018:
/// Mapeia o tipo de movimento e contexto para deltas exatos de saldo físico (`quantity_on_hand`)
/// e de manutenção (`quantity_maintenance`) tanto no depósito de origem quanto no depósito de destino.
pub fn calculate_stock_balance_effect(
    movement_type: StockMovementType,
    quantity: i64,
    has_from_wh: bool,
    has_to_wh: bool,
    prev_status: Option<UnitStatus>,
    new_status: Option<UnitStatus>,
) -> BalanceEffect {
    let mut effect = BalanceEffect::default();
    let qty = quantity.max(0);

    match movement_type {
        StockMovementType::PurchaseIn
        | StockMovementType::ReturnIn
        | StockMovementType::RecoveryIn => {
            if has_to_wh {
                effect.to_on_hand_delta = qty;
            }
        }
        StockMovementType::TransferOut => {
            if has_from_wh {
                effect.from_on_hand_delta = -qty;
                if prev_status == Some(UnitStatus::Maintenance) {
                    effect.from_maintenance_delta = -qty;
                }
            }
            if has_to_wh {
                effect.to_on_hand_delta = qty;
                let is_maint_in_dest = new_status == Some(UnitStatus::Maintenance)
                    || (new_status.is_none() && prev_status == Some(UnitStatus::Maintenance));
                if is_maint_in_dest {
                    effect.to_maintenance_delta = qty;
                }
            }
        }
        StockMovementType::TransferIn => {
            if has_to_wh {
                effect.to_on_hand_delta = qty;
                let is_maint_in_dest = new_status == Some(UnitStatus::Maintenance)
                    || (new_status.is_none() && prev_status == Some(UnitStatus::Maintenance));
                if is_maint_in_dest {
                    effect.to_maintenance_delta = qty;
                }
            }
        }
        StockMovementType::LossOut | StockMovementType::DecommissionOut => {
            if has_from_wh {
                effect.from_on_hand_delta = -qty;
                if prev_status == Some(UnitStatus::Maintenance) {
                    effect.from_maintenance_delta = -qty;
                }
            }
        }
        StockMovementType::AdjustmentIn => {
            if has_to_wh {
                effect.to_on_hand_delta = qty;
            }
        }
        StockMovementType::AdjustmentOut => {
            if has_from_wh {
                effect.from_on_hand_delta = -qty;
            }
        }
        StockMovementType::StatusChange => {
            let entering_maintenance = new_status == Some(UnitStatus::Maintenance)
                && prev_status != Some(UnitStatus::Maintenance);
            let leaving_maintenance = prev_status == Some(UnitStatus::Maintenance)
                && new_status != Some(UnitStatus::Maintenance);

            let m_delta = if entering_maintenance {
                qty
            } else if leaving_maintenance {
                -qty
            } else {
                0
            };

            if m_delta != 0 {
                if has_from_wh {
                    effect.from_maintenance_delta = m_delta;
                } else if has_to_wh {
                    effect.to_maintenance_delta = m_delta;
                }
            }
        }
    }

    effect
}

pub trait PatrimonyTagFormatter: Send + Sync {
    fn format_patrimony_tag(&self, number: i64) -> String;
    fn parse_patrimony_number(&self, tag: &str) -> Option<i64>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultPatrimonyTagFormatter;

impl PatrimonyTagFormatter for DefaultPatrimonyTagFormatter {
    fn format_patrimony_tag(&self, number: i64) -> String {
        format_patrimony_tag(number)
    }

    fn parse_patrimony_number(&self, tag: &str) -> Option<i64> {
        parse_patrimony_number(tag)
    }
}

pub fn format_patrimony_tag(number: i64) -> String {
    format!("EQ{:06}", number.max(0))
}

pub fn parse_patrimony_number(tag: &str) -> Option<i64> {
    let trimmed = tag.trim();
    if trimmed.len() >= 3 && trimmed.starts_with("EQ") {
        trimmed[2..].parse::<i64>().ok()
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warehouse {
    pub id: String,
    pub tenant_id: String,
    pub name: String,
    pub code: String,
    pub description: Option<String>,
    pub address_line1: Option<String>,
    pub address_line2: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
    pub is_default: bool,
    pub active: bool,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    pub created_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipmentUnit {
    pub id: String,
    pub tenant_id: String,
    pub equipment_model_id: String,
    pub warehouse_id: String,
    pub patrimony_tag: String,
    pub serial_number: Option<String>,
    pub status: UnitStatus,
    pub physical_condition: PhysicalCondition,
    pub notes: Option<String>,
    pub acquisition_date: Option<String>,
    pub warranty_expires_at: Option<String>,
    pub acquisition_cost_cents: Option<i64>,
    pub supplier_id: Option<String>,
    pub invoice_number: Option<String>,
    pub origin: UnitOrigin,
    pub return_by: Option<String>,
    pub usage_hours: i64,
    pub location_note: Option<String>,
    pub active: bool,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    pub created_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockBalance {
    pub id: String,
    pub tenant_id: String,
    pub warehouse_id: String,
    pub equipment_model_id: String,
    pub quantity_on_hand: i64,
    pub quantity_maintenance: i64,
    pub min_quantity: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockMovement {
    pub id: String,
    pub tenant_id: String,
    pub equipment_model_id: String,
    pub equipment_unit_id: Option<String>,
    pub from_warehouse_id: Option<String>,
    pub to_warehouse_id: Option<String>,
    pub movement_type: StockMovementType,
    pub quantity: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_unit_status: Option<UnitStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_unit_status: Option<UnitStatus>,
    pub reason: String,
    pub reference_id: Option<String>,
    pub performed_by_user_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateWarehouseInput {
    pub name: String,
    pub code: String,
    pub description: Option<String>,
    pub address_line1: Option<String>,
    pub address_line2: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
    pub is_default: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateWarehouseInput {
    pub expected_updated_at: String,
    pub name: String,
    pub code: String,
    pub description: Option<String>,
    pub address_line1: Option<String>,
    pub address_line2: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateEquipmentUnitInput {
    pub equipment_model_id: String,
    pub warehouse_id: Option<String>,
    pub serial_number: Option<String>,
    pub physical_condition: Option<PhysicalCondition>,
    pub notes: Option<String>,
    pub acquisition_date: Option<String>,
    pub warranty_expires_at: Option<String>,
    pub acquisition_cost_cents: Option<i64>,
    pub supplier_id: Option<String>,
    pub invoice_number: Option<String>,
    pub origin: Option<UnitOrigin>,
    pub return_by: Option<String>,
    pub usage_hours: Option<i64>,
    pub location_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateEquipmentUnitInput {
    pub expected_updated_at: String,
    pub warehouse_id: Option<String>,
    pub serial_number: Option<String>,
    pub status: Option<UnitStatus>,
    pub physical_condition: Option<PhysicalCondition>,
    pub notes: Option<String>,
    pub acquisition_date: Option<String>,
    pub warranty_expires_at: Option<String>,
    pub acquisition_cost_cents: Option<i64>,
    pub supplier_id: Option<String>,
    pub invoice_number: Option<String>,
    pub origin: Option<UnitOrigin>,
    pub return_by: Option<String>,
    pub usage_hours: Option<i64>,
    pub location_note: Option<String>,
    pub active: Option<bool>,
    pub status_change_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecommissionEquipmentUnitInput {
    pub expected_updated_at: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecordStockMovementInput {
    pub equipment_model_id: String,
    pub equipment_unit_id: Option<String>,
    pub from_warehouse_id: Option<String>,
    pub to_warehouse_id: Option<String>,
    pub movement_type: StockMovementType,
    pub quantity: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_unit_status: Option<UnitStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_unit_status: Option<UnitStatus>,
    pub reason: String,
    pub reference_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EquipmentUnitFilter {
    pub equipment_model_id: Option<String>,
    pub warehouse_id: Option<String>,
    pub status: Option<UnitStatus>,
    pub search: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub active_only: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StockMovementFilter {
    pub equipment_model_id: Option<String>,
    pub equipment_unit_id: Option<String>,
    pub warehouse_id: Option<String>,
    pub movement_type: Option<StockMovementType>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipmentUnitDetails {
    pub unit: EquipmentUnit,
    pub model_name: String,
    pub warehouse_name: String,
    pub model_thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipmentUnitListPage {
    pub items: Vec<EquipmentUnitDetails>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EquipmentUnitCursor {
    pub patrimony_tag: String,
    pub id: String,
}

impl EquipmentUnitCursor {
    pub fn new(patrimony_tag: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            patrimony_tag: patrimony_tag.into(),
            id: id.into(),
        }
    }

    pub fn encode(&self) -> Result<String> {
        let json = serde_json::to_string(self).map_err(|e| {
            CoreError::Internal(format!("Falha ao codificar cursor de paginação: {e}"))
        })?;
        Ok(URL_SAFE_NO_PAD.encode(json.as_bytes()))
    }

    pub fn decode(cursor_str: &str) -> Result<Self> {
        let trimmed = cursor_str.trim();
        if trimmed.is_empty() {
            return Err(CoreError::Validation(
                "Cursor de paginação inválido ou vazio.".to_string(),
            ));
        }
        let bytes = URL_SAFE_NO_PAD.decode(trimmed).map_err(|_| {
            CoreError::Validation("Cursor de paginação inválido ou adulterado.".to_string())
        })?;
        let decoded: Self = serde_json::from_slice(&bytes)
            .map_err(|_| CoreError::Validation("Cursor de paginação malformado.".to_string()))?;
        if decoded.id.trim().is_empty() || decoded.patrimony_tag.trim().is_empty() {
            return Err(CoreError::Validation(
                "Cursor de paginação inválido: identificador ausente.".to_string(),
            ));
        }
        Ok(decoded)
    }
}

// ==========================================
// REDAÇÃO FINANCEIRA CENTRALIZADA (R5)
// ==========================================

pub fn can_view_financials(session: &SessionInfo) -> bool {
    session.has_permission("finance:read")
}

pub fn can_manage_financials(session: &SessionInfo) -> bool {
    session.has_permission("finance:manage")
}

pub fn sanitize_unit_financials(unit: &mut EquipmentUnit, session: &SessionInfo) {
    if !can_view_financials(session) {
        unit.acquisition_cost_cents = None;
        unit.supplier_id = None;
        unit.invoice_number = None;
    }
}

pub fn validate_financial_mutation_permissions(
    session: &SessionInfo,
    cost: Option<i64>,
    supplier_id: Option<&str>,
    invoice_number: Option<&str>,
) -> Result<()> {
    if !can_manage_financials(session) {
        let has_cost = cost.is_some();
        let has_supplier = supplier_id.map(|s| !s.trim().is_empty()).unwrap_or(false);
        let has_invoice = invoice_number
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if has_cost || has_supplier || has_invoice {
            return Err(CoreError::Forbidden(
                "Permissão insuficiente para alterar campos financeiros da unidade (requer 'finance:manage').".to_string(),
            ));
        }
    }
    Ok(())
}

// ==========================================
// TRANSIÇÃO DE ESTADOS DA UNIDADE (R3)
// ==========================================

pub fn validate_status_transition(
    current: UnitStatus,
    next: UnitStatus,
    reason: Option<&str>,
) -> Result<()> {
    if current == next {
        return Ok(());
    }
    if current == UnitStatus::Decommissioned {
        return Err(CoreError::Conflict(
            "Unidade baixada (decommissioned) é terminal e não pode ter seu status alterado."
                .to_string(),
        ));
    }
    if current == UnitStatus::Lost && next != UnitStatus::Available {
        return Err(CoreError::Validation(
            "Unidade com status 'lost' só permite transição para 'available' (recuperação)."
                .to_string(),
        ));
    }
    if current == UnitStatus::Lost && next == UnitStatus::Available {
        let r = reason.unwrap_or("").trim();
        if r.is_empty() {
            return Err(CoreError::Validation(
                "Reativação de unidade com status 'lost' para 'available' exige justificativa obrigatória.".to_string(),
            ));
        }
    }
    Ok(())
}

pub fn parse_iso_date(field_name: &str, raw: &str) -> Result<chrono::NaiveDate> {
    let trimmed = raw.trim();
    if trimmed.chars().count() != 10 {
        return Err(CoreError::Validation(format!(
            "O campo '{field_name}' deve estar no formato AAAA-MM-DD (ex: 2026-11-20)."
        )));
    }
    chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").map_err(|_| {
        CoreError::Validation(format!(
            "O campo '{field_name}' possui uma data de calendário inválida ou fora do formato AAAA-MM-DD: '{raw}'."
        ))
    })
}

pub fn validate_inventory_dates(
    acquisition_date: Option<&str>,
    warranty_expires_at: Option<&str>,
    return_by: Option<&str>,
) -> Result<()> {
    let acq = if let Some(ad) = acquisition_date {
        let trimmed = ad.trim();
        if !trimmed.is_empty() {
            ensure_no_control_or_invisible_chars("Data de aquisição", trimmed)?;
            Some(parse_iso_date("Data de aquisição", trimmed)?)
        } else {
            None
        }
    } else {
        None
    };

    let war = if let Some(we) = warranty_expires_at {
        let trimmed = we.trim();
        if !trimmed.is_empty() {
            ensure_no_control_or_invisible_chars("Data de garantia", trimmed)?;
            Some(parse_iso_date("Data de término da garantia", trimmed)?)
        } else {
            None
        }
    } else {
        None
    };

    let ret = if let Some(rb) = return_by {
        let trimmed = rb.trim();
        if !trimmed.is_empty() {
            ensure_no_control_or_invisible_chars("Data de devolução", trimmed)?;
            Some(parse_iso_date("Data prevista de devolução", trimmed)?)
        } else {
            None
        }
    } else {
        None
    };

    if let (Some(a), Some(w)) = (acq, war) {
        if w < a {
            return Err(CoreError::Validation(
                "A data de garantia não pode ser anterior à data de aquisição.".to_string(),
            ));
        }
    }

    if let (Some(a), Some(r)) = (acq, ret) {
        if r < a {
            return Err(CoreError::Validation(
                "A data de devolução não pode ser anterior à data de aquisição.".to_string(),
            ));
        }
    }

    Ok(())
}

pub fn validate_warehouse_input(name: &str, code: &str) -> Result<()> {
    let name_trimmed = name.trim();
    if name_trimmed.is_empty() {
        return Err(CoreError::Validation(
            "Nome do depósito é obrigatório.".to_string(),
        ));
    }
    ensure_no_control_or_invisible_chars("Nome do depósito", name_trimmed)?;
    if name_trimmed.chars().count() > MAX_WAREHOUSE_NAME_LEN {
        return Err(CoreError::Validation(format!(
            "Nome do depósito não pode exceder {MAX_WAREHOUSE_NAME_LEN} caracteres."
        )));
    }
    let code_trimmed = code.trim();
    if code_trimmed.is_empty() {
        return Err(CoreError::Validation(
            "Código do depósito é obrigatório.".to_string(),
        ));
    }
    ensure_no_control_or_invisible_chars("Código do depósito", code_trimmed)?;
    if code_trimmed.chars().count() > MAX_WAREHOUSE_CODE_LEN {
        return Err(CoreError::Validation(format!(
            "Código do depósito não pode exceder {MAX_WAREHOUSE_CODE_LEN} caracteres."
        )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn validate_equipment_unit_input(
    model_id: &str,
    serial_number: Option<&str>,
    notes: Option<&str>,
    origin: UnitOrigin,
    supplier_id: Option<&str>,
    acquisition_date: Option<&str>,
    warranty_expires_at: Option<&str>,
    return_by: Option<&str>,
    cost: Option<i64>,
    location_note: Option<&str>,
    invoice_number: Option<&str>,
) -> Result<()> {
    if model_id.trim().is_empty() {
        return Err(CoreError::Validation(
            "ID do modelo é obrigatório.".to_string(),
        ));
    }
    if let Some(sn) = serial_number {
        let trimmed = sn.trim();
        ensure_no_control_or_invisible_chars("Número de série", trimmed)?;
        if trimmed.chars().count() > MAX_SERIAL_NUMBER_LEN {
            return Err(CoreError::Validation(format!(
                "Número de série não pode exceder {MAX_SERIAL_NUMBER_LEN} caracteres."
            )));
        }
    }
    if let Some(n) = notes {
        let trimmed = n.trim();
        ensure_no_control_or_invisible_chars("Observações", trimmed)?;
        if trimmed.chars().count() > MAX_NOTES_LEN {
            return Err(CoreError::Validation(format!(
                "Observações não podem exceder {MAX_NOTES_LEN} caracteres."
            )));
        }
    }
    if let Some(c) = cost {
        if c < 0 {
            return Err(CoreError::Validation(
                "Custo de aquisição não pode ser negativo.".to_string(),
            ));
        }
    }
    if let Some(loc) = location_note {
        let trimmed = loc.trim();
        ensure_no_control_or_invisible_chars("Nota de localização", trimmed)?;
        if trimmed.chars().count() > MAX_LOCATION_NOTE_LEN {
            return Err(CoreError::Validation(format!(
                "Nota de localização não pode exceder {MAX_LOCATION_NOTE_LEN} caracteres."
            )));
        }
    }
    if let Some(inv) = invoice_number {
        let trimmed = inv.trim();
        ensure_no_control_or_invisible_chars("Número da nota fiscal", trimmed)?;
        if trimmed.chars().count() > MAX_INVOICE_NUMBER_LEN {
            return Err(CoreError::Validation(format!(
                "Número da nota fiscal não pode exceder {MAX_INVOICE_NUMBER_LEN} caracteres."
            )));
        }
    }
    if origin == UnitOrigin::ThirdParty {
        let has_supplier = supplier_id.map(|s| !s.trim().is_empty()).unwrap_or(false);
        if !has_supplier {
            return Err(CoreError::Validation(
                "Unidade de terceiro (third_party) exige vincular fornecedor (supplier_id)."
                    .to_string(),
            ));
        }
        let has_return = return_by.map(|r| !r.trim().is_empty()).unwrap_or(false);
        if !has_return {
            return Err(CoreError::Validation(
                "Unidade de terceiro (third_party) exige data limite de devolução (return_by)."
                    .to_string(),
            ));
        }
    }

    validate_inventory_dates(acquisition_date, warranty_expires_at, return_by)?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn validate_stock_movement_input(
    model_id: &str,
    quantity: i64,
    reason: &str,
    from_wh: Option<&str>,
    to_wh: Option<&str>,
    m_type: StockMovementType,
    equipment_unit_id: Option<&str>,
    previous_unit_status: Option<UnitStatus>,
    new_unit_status: Option<UnitStatus>,
) -> Result<()> {
    if model_id.trim().is_empty() {
        return Err(CoreError::Validation(
            "ID do modelo é obrigatório.".to_string(),
        ));
    }
    if quantity <= 0 {
        return Err(CoreError::Validation(
            "Quantidade movimentada deve ser maior que zero.".to_string(),
        ));
    }
    let reason_trimmed = reason.trim();
    if reason_trimmed.is_empty() {
        return Err(CoreError::Validation(
            "Motivo da movimentação de estoque é obrigatório.".to_string(),
        ));
    }
    ensure_no_control_or_invisible_chars("Motivo da movimentação", reason_trimmed)?;
    if reason_trimmed.chars().count() > MAX_REASON_LEN {
        return Err(CoreError::Validation(format!(
            "Motivo não pode exceder {MAX_REASON_LEN} caracteres."
        )));
    }

    match m_type {
        StockMovementType::TransferOut | StockMovementType::TransferIn => {
            if from_wh.is_none() || to_wh.is_none() {
                return Err(CoreError::Validation(
                    "Transferências exigem depósito de origem e depósito de destino.".to_string(),
                ));
            }
            if from_wh == to_wh {
                return Err(CoreError::Validation(
                    "Depósito de origem e destino não podem ser iguais em transferência."
                        .to_string(),
                ));
            }
        }
        StockMovementType::PurchaseIn => {
            if to_wh.is_none() {
                return Err(CoreError::Validation(
                    "Entrada por compra exige especificação do depósito de destino.".to_string(),
                ));
            }
        }
        StockMovementType::ReturnIn => {
            if to_wh.is_none() {
                return Err(CoreError::Validation(
                    "Retorno de locação ou terceiros exige depósito de destino.".to_string(),
                ));
            }
        }
        StockMovementType::LossOut => {
            if from_wh.is_none() {
                return Err(CoreError::Validation(
                    "Baixa por perda/extravio exige depósito de origem.".to_string(),
                ));
            }
            if equipment_unit_id.is_some()
                && (previous_unit_status.is_none() || new_unit_status.is_none())
            {
                return Err(CoreError::Validation(
                    "Movimentação de baixa de unidade por perda/extravio (LossOut) exige status anterior (previous_unit_status) e novo status (new_unit_status).".to_string(),
                ));
            }
            if previous_unit_status.is_some() != new_unit_status.is_some() {
                return Err(CoreError::Validation(
                    "Para movimentações LossOut, status anterior e novo status devem ser fornecidos em conjunto.".to_string(),
                ));
            }
        }
        StockMovementType::DecommissionOut => {
            if from_wh.is_none() {
                return Err(CoreError::Validation(
                    "Baixa por descarte/sucateamento exige depósito de origem.".to_string(),
                ));
            }
            if equipment_unit_id.is_some()
                && (previous_unit_status.is_none() || new_unit_status.is_none())
            {
                return Err(CoreError::Validation(
                    "Movimentação de baixa patrimonial de unidade (DecommissionOut) exige status anterior (previous_unit_status) e novo status (new_unit_status).".to_string(),
                ));
            }
            if previous_unit_status.is_some() != new_unit_status.is_some() {
                return Err(CoreError::Validation(
                    "Para movimentações DecommissionOut, status anterior e novo status devem ser fornecidos em conjunto.".to_string(),
                ));
            }
        }
        StockMovementType::StatusChange => {
            if previous_unit_status.is_none() || new_unit_status.is_none() {
                return Err(CoreError::Validation(
                    "Movimentação do tipo StatusChange exige o preenchimento obrigatório de status anterior (previous_unit_status) e novo status (new_unit_status).".to_string(),
                ));
            }
            if previous_unit_status == new_unit_status {
                return Err(CoreError::Validation(
                    "Status anterior e novo status não podem ser iguais em StatusChange."
                        .to_string(),
                ));
            }
        }
        StockMovementType::AdjustmentIn => {
            if to_wh.is_none() {
                return Err(CoreError::Validation(
                    "Ajuste de entrada (AdjustmentIn) exige depósito de destino.".to_string(),
                ));
            }
        }
        StockMovementType::AdjustmentOut => {
            if from_wh.is_none() {
                return Err(CoreError::Validation(
                    "Ajuste de saída (AdjustmentOut) exige depósito de origem.".to_string(),
                ));
            }
        }
        StockMovementType::RecoveryIn => {
            if to_wh.is_none() {
                return Err(CoreError::Validation(
                    "Recuperação de unidade perdida (RecoveryIn) exige depósito de destino."
                        .to_string(),
                ));
            }
            if previous_unit_status.is_none() || new_unit_status.is_none() {
                return Err(CoreError::Validation(
                    "Movimentação do tipo RecoveryIn exige o preenchimento obrigatório de status anterior (previous_unit_status) e novo status (new_unit_status).".to_string(),
                ));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_patrimony_tag_formatting_and_parsing() {
        assert_eq!(format_patrimony_tag(1), "EQ000001");
        assert_eq!(format_patrimony_tag(42), "EQ000042");
        assert_eq!(format_patrimony_tag(999999), "EQ999999");

        assert_eq!(parse_patrimony_number("EQ000001"), Some(1));
        assert_eq!(parse_patrimony_number("EQ000042"), Some(42));
        assert_eq!(parse_patrimony_number("EQ999999"), Some(999999));
        assert_eq!(parse_patrimony_number("INVALID"), None);

        // Teste da trait PatrimonyTagFormatter
        let formatter = DefaultPatrimonyTagFormatter;
        assert_eq!(formatter.format_patrimony_tag(7), "EQ000007");
        assert_eq!(formatter.parse_patrimony_number("EQ000007"), Some(7));
        assert_eq!(formatter.parse_patrimony_number("NOT_EQ"), None);
    }

    #[test]
    fn test_unit_status_parsing() {
        assert_eq!(
            UnitStatus::parse("available").unwrap(),
            UnitStatus::Available
        );
        assert_eq!(
            UnitStatus::parse("maintenance").unwrap(),
            UnitStatus::Maintenance
        );
        assert_eq!(UnitStatus::parse("damaged").unwrap(), UnitStatus::Damaged);
        assert_eq!(UnitStatus::parse("lost").unwrap(), UnitStatus::Lost);
        assert_eq!(
            UnitStatus::parse("decommissioned").unwrap(),
            UnitStatus::Decommissioned
        );
        assert!(UnitStatus::parse("allocated").is_err());
        assert!(UnitStatus::parse("in_transit").is_err());
        assert!(UnitStatus::parse("retired").is_err());
    }

    #[test]
    fn test_unit_origin_parsing() {
        assert_eq!(UnitOrigin::parse("own").unwrap(), UnitOrigin::Own);
        assert_eq!(
            UnitOrigin::parse("third_party").unwrap(),
            UnitOrigin::ThirdParty
        );
        assert!(UnitOrigin::parse("invalid").is_err());
    }

    #[test]
    fn test_status_transitions() {
        assert!(
            validate_status_transition(UnitStatus::Available, UnitStatus::Maintenance, None)
                .is_ok()
        );
        assert!(
            validate_status_transition(UnitStatus::Maintenance, UnitStatus::Available, None)
                .is_ok()
        );
        // Decommissioned é terminal
        assert!(validate_status_transition(
            UnitStatus::Decommissioned,
            UnitStatus::Available,
            None
        )
        .is_err());
        // Lost para Available exige justificativa
        assert!(validate_status_transition(UnitStatus::Lost, UnitStatus::Available, None).is_err());
        assert!(
            validate_status_transition(UnitStatus::Lost, UnitStatus::Available, Some("")).is_err()
        );
        assert!(validate_status_transition(
            UnitStatus::Lost,
            UnitStatus::Available,
            Some("Achado")
        )
        .is_ok());

        // Lost para qualquer outro status diferente de Available é proibido
        assert!(
            validate_status_transition(UnitStatus::Lost, UnitStatus::Maintenance, None).is_err()
        );
        assert!(validate_status_transition(UnitStatus::Lost, UnitStatus::Damaged, None).is_err());
        assert!(
            validate_status_transition(UnitStatus::Lost, UnitStatus::Decommissioned, None).is_err()
        );
    }

    #[test]
    fn test_stock_movement_validation() {
        assert!(validate_stock_movement_input(
            "mod_1",
            10,
            "Compra",
            None,
            Some("wh_1"),
            StockMovementType::PurchaseIn,
            None,
            None,
            None
        )
        .is_ok());
        assert!(validate_stock_movement_input(
            "mod_1",
            0,
            "Compra",
            None,
            Some("wh_1"),
            StockMovementType::PurchaseIn,
            None,
            None,
            None
        )
        .is_err());
        assert!(validate_stock_movement_input(
            "mod_1",
            5,
            "",
            None,
            Some("wh_1"),
            StockMovementType::PurchaseIn,
            None,
            None,
            None
        )
        .is_err());
        // Transferência com mesma origem e destino deve falhar
        assert!(validate_stock_movement_input(
            "mod_1",
            5,
            "Transferência",
            Some("wh_1"),
            Some("wh_1"),
            StockMovementType::TransferOut,
            None,
            None,
            None
        )
        .is_err());

        // StatusChange exige obrigatoriamente previous_unit_status e new_unit_status distintos
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Mudança status",
            Some("wh_1"),
            None,
            StockMovementType::StatusChange,
            Some("unit_1"),
            None,
            None
        )
        .is_err());
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Mudança status",
            Some("wh_1"),
            None,
            StockMovementType::StatusChange,
            Some("unit_1"),
            Some(UnitStatus::Available),
            Some(UnitStatus::Available)
        )
        .is_err());
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Mudança status",
            Some("wh_1"),
            None,
            StockMovementType::StatusChange,
            Some("unit_1"),
            Some(UnitStatus::Available),
            Some(UnitStatus::Maintenance)
        )
        .is_ok());

        // RecoveryIn exige status anterior e novo status
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Recuperação",
            None,
            Some("wh_1"),
            StockMovementType::RecoveryIn,
            Some("unit_1"),
            None,
            None
        )
        .is_err());
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Recuperação",
            None,
            Some("wh_1"),
            StockMovementType::RecoveryIn,
            Some("unit_1"),
            Some(UnitStatus::Lost),
            Some(UnitStatus::Available)
        )
        .is_ok());

        // LossOut e DecommissionOut com unidade exigem status anterior e novo status
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Perda",
            Some("wh_1"),
            None,
            StockMovementType::LossOut,
            Some("unit_1"),
            None,
            None
        )
        .is_err());
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Perda",
            Some("wh_1"),
            None,
            StockMovementType::LossOut,
            Some("unit_1"),
            Some(UnitStatus::Available),
            Some(UnitStatus::Lost)
        )
        .is_ok());

        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Baixa definitiva",
            Some("wh_1"),
            None,
            StockMovementType::DecommissionOut,
            Some("unit_1"),
            None,
            None
        )
        .is_err());
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Baixa definitiva",
            Some("wh_1"),
            None,
            StockMovementType::DecommissionOut,
            Some("unit_1"),
            Some(UnitStatus::Maintenance),
            Some(UnitStatus::Decommissioned)
        )
        .is_ok());
    }

    #[test]
    fn test_calculate_stock_balance_effect_all_types_and_transitions() {
        // PurchaseIn
        let eff = calculate_stock_balance_effect(
            StockMovementType::PurchaseIn,
            10,
            false,
            true,
            None,
            None,
        );
        assert_eq!(eff.to_on_hand_delta, 10);
        assert_eq!(eff.from_on_hand_delta, 0);

        // ReturnIn
        let eff =
            calculate_stock_balance_effect(StockMovementType::ReturnIn, 3, false, true, None, None);
        assert_eq!(eff.to_on_hand_delta, 3);

        // RecoveryIn (lost -> available)
        let eff = calculate_stock_balance_effect(
            StockMovementType::RecoveryIn,
            1,
            false,
            true,
            Some(UnitStatus::Lost),
            Some(UnitStatus::Available),
        );
        assert_eq!(eff.to_on_hand_delta, 1);
        assert_eq!(eff.to_maintenance_delta, 0);

        // TransferOut atômico (origem e destino)
        let eff = calculate_stock_balance_effect(
            StockMovementType::TransferOut,
            4,
            true,
            true,
            None,
            None,
        );
        assert_eq!(eff.from_on_hand_delta, -4);
        assert_eq!(eff.to_on_hand_delta, 4);

        // TransferIn isolado
        let eff = calculate_stock_balance_effect(
            StockMovementType::TransferIn,
            2,
            false,
            true,
            None,
            None,
        );
        assert_eq!(eff.to_on_hand_delta, 2);

        // LossOut
        let eff = calculate_stock_balance_effect(
            StockMovementType::LossOut,
            1,
            true,
            false,
            Some(UnitStatus::Available),
            Some(UnitStatus::Lost),
        );
        assert_eq!(eff.from_on_hand_delta, -1);
        assert_eq!(eff.from_maintenance_delta, 0);

        // LossOut de item que estava em manutenção
        let eff = calculate_stock_balance_effect(
            StockMovementType::LossOut,
            1,
            true,
            false,
            Some(UnitStatus::Maintenance),
            Some(UnitStatus::Lost),
        );
        assert_eq!(eff.from_on_hand_delta, -1);
        assert_eq!(eff.from_maintenance_delta, -1);

        // DecommissionOut
        let eff = calculate_stock_balance_effect(
            StockMovementType::DecommissionOut,
            1,
            true,
            false,
            Some(UnitStatus::Available),
            Some(UnitStatus::Decommissioned),
        );
        assert_eq!(eff.from_on_hand_delta, -1);
        assert_eq!(eff.from_maintenance_delta, 0);

        // DecommissionOut de item em manutenção
        let eff = calculate_stock_balance_effect(
            StockMovementType::DecommissionOut,
            1,
            true,
            false,
            Some(UnitStatus::Maintenance),
            Some(UnitStatus::Decommissioned),
        );
        assert_eq!(eff.from_on_hand_delta, -1);
        assert_eq!(eff.from_maintenance_delta, -1);

        // AdjustmentIn e AdjustmentOut
        let eff = calculate_stock_balance_effect(
            StockMovementType::AdjustmentIn,
            8,
            false,
            true,
            None,
            None,
        );
        assert_eq!(eff.to_on_hand_delta, 8);
        let eff = calculate_stock_balance_effect(
            StockMovementType::AdjustmentOut,
            5,
            true,
            false,
            None,
            None,
        );
        assert_eq!(eff.from_on_hand_delta, -5);

        // StatusChange: entrar em manutenção
        let eff = calculate_stock_balance_effect(
            StockMovementType::StatusChange,
            1,
            true,
            false,
            Some(UnitStatus::Available),
            Some(UnitStatus::Maintenance),
        );
        assert_eq!(eff.from_on_hand_delta, 0);
        assert_eq!(eff.from_maintenance_delta, 1);

        // StatusChange: sair de manutenção
        let eff = calculate_stock_balance_effect(
            StockMovementType::StatusChange,
            1,
            true,
            false,
            Some(UnitStatus::Maintenance),
            Some(UnitStatus::Available),
        );
        assert_eq!(eff.from_on_hand_delta, 0);
        assert_eq!(eff.from_maintenance_delta, -1);

        // StatusChange: manutenção para avaria
        let eff = calculate_stock_balance_effect(
            StockMovementType::StatusChange,
            1,
            true,
            false,
            Some(UnitStatus::Maintenance),
            Some(UnitStatus::Damaged),
        );
        assert_eq!(eff.from_on_hand_delta, 0);
        assert_eq!(eff.from_maintenance_delta, -1);

        // StatusChange: avaria para manutenção
        let eff = calculate_stock_balance_effect(
            StockMovementType::StatusChange,
            1,
            true,
            false,
            Some(UnitStatus::Damaged),
            Some(UnitStatus::Maintenance),
        );
        assert_eq!(eff.from_on_hand_delta, 0);
        assert_eq!(eff.from_maintenance_delta, 1);

        // StatusChange: avaria para disponível
        let eff = calculate_stock_balance_effect(
            StockMovementType::StatusChange,
            1,
            true,
            false,
            Some(UnitStatus::Damaged),
            Some(UnitStatus::Available),
        );
        assert_eq!(eff.from_on_hand_delta, 0);
        assert_eq!(eff.from_maintenance_delta, 0);

        // Parsing de tipos de movimento: adjustment legado é rejeitado
        assert!(StockMovementType::parse("adjustment").is_err());
        assert_eq!(
            StockMovementType::parse("adjustment_in").unwrap(),
            StockMovementType::AdjustmentIn
        );
        assert_eq!(
            StockMovementType::parse("adjustment_out").unwrap(),
            StockMovementType::AdjustmentOut
        );

        // Teste de codificação e decodificação do cursor de paginação
        let cursor = EquipmentUnitCursor::new("EQ000123", "unit-uuid-456");
        let encoded = cursor
            .encode()
            .expect("Codificação do cursor deve retornar Result::Ok");
        assert!(!encoded.is_empty());
        let decoded =
            EquipmentUnitCursor::decode(&encoded).expect("Decodificação do cursor deve ser válida");
        assert_eq!(decoded.patrimony_tag, "EQ000123");
        assert_eq!(decoded.id, "unit-uuid-456");
    }

    #[test]
    fn test_inventory_date_and_invisible_chars_validation() {
        // Validação de datas válidas
        assert!(validate_inventory_dates(
            Some("2026-01-15"),
            Some("2027-01-15"),
            Some("2026-06-15")
        )
        .is_ok());

        // Validação de formatos e calendário inválidos
        assert!(validate_inventory_dates(Some("2026/01/15"), None, None).is_err());
        assert!(validate_inventory_dates(Some("15-01-2026"), None, None).is_err());
        assert!(validate_inventory_dates(Some("2026-1-1"), None, None).is_err());
        assert!(validate_inventory_dates(Some("2026-02-30"), None, None).is_err());
        assert!(validate_inventory_dates(Some("2026-13-01"), None, None).is_err());

        // Coerência temporal: garantia antes de aquisição
        assert!(validate_inventory_dates(Some("2026-06-01"), Some("2026-05-31"), None).is_err());

        // Coerência temporal: devolução antes de aquisição
        assert!(validate_inventory_dates(Some("2026-06-01"), None, Some("2026-05-31")).is_err());

        // Caracteres invisíveis em datas
        assert!(validate_inventory_dates(Some("2026-01-15\u{200B}"), None, None).is_err());

        // Depósito com caracteres de controle ou invisíveis
        assert!(validate_warehouse_input("Depósito\u{200B} Central", "DC01").is_err());
        assert!(validate_warehouse_input("Depósito Central", "DC\u{0000}01").is_err());

        // Unidade com caracteres invisíveis
        assert!(validate_equipment_unit_input(
            "model-1",
            Some("SN\u{200E}123"),
            None,
            UnitOrigin::Own,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .is_err());

        assert!(validate_equipment_unit_input(
            "model-1",
            Some("SN123"),
            Some("Obs\u{200B}"),
            UnitOrigin::Own,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .is_err());

        assert!(validate_equipment_unit_input(
            "model-1",
            Some("SN123"),
            None,
            UnitOrigin::Own,
            None,
            None,
            None,
            None,
            None,
            Some("Prateleira\u{FEFF}"),
            None,
        )
        .is_err());

        assert!(validate_equipment_unit_input(
            "model-1",
            Some("SN123"),
            None,
            UnitOrigin::Own,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("NF\u{0007}123"),
        )
        .is_err());

        // Movimentação de estoque com caractere invisível no motivo
        assert!(validate_stock_movement_input(
            "mod_1",
            1,
            "Motivo\u{200B} com zero-width",
            None,
            Some("wh_1"),
            StockMovementType::PurchaseIn,
            None,
            None,
            None,
        )
        .is_err());
    }
}
