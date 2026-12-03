use chrono::Utc;
use qrcode::render::svg;
use qrcode::{EcLevel, QrCode};
use serde::{Deserialize, Serialize};

use crate::domain::inventory::PhysicalCondition;
use crate::domain::validation::ensure_no_control_or_invisible_chars;
use crate::error::{CoreError, Result};

pub const MAX_CONTAINER_CODE_LEN: usize = 30;
pub const MAX_CONTAINER_NAME_LEN: usize = 120;
pub const MAX_TEMPLATE_NAME_LEN: usize = 120;
pub const MAX_LABEL_PATTERN_LEN: usize = 100;
pub const MAX_LABEL_CODE_LEN: usize = 8;
pub const MAX_BATCH_QUANTITY: i64 = 500;
pub const MAX_PRINT_LOG_UNIT_IDS: usize = 500;
pub const DEFAULT_CONTAINER_COUNTER_KEY: &str = "CASE";
pub const SETTING_LABEL_DEFAULT_PATTERN: &str = "labels.default_pattern";
pub const SETTING_LABEL_DEFAULT_PREFIX: &str = "labels.default_prefix";
pub const DEFAULT_COMPANY_LABEL_PATTERN: &str = "{PREFIXO}{SEQ:6}";
pub const DEFAULT_COMPANY_LABEL_PREFIX: &str = "EQ";

/// Valida código curto de etiqueta (`label_code`): 1 a 8 caracteres ASCII maiúsculos e dígitos [A-Z0-9].
pub fn validate_label_code(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure_no_control_or_invisible_chars("label_code", trimmed)?;
    if trimmed.is_empty() || trimmed.len() > MAX_LABEL_CODE_LEN {
        return Err(CoreError::Validation(format!(
            "Código curto de etiqueta (label_code) deve ter entre 1 e {MAX_LABEL_CODE_LEN} caracteres."
        )));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Err(CoreError::Validation(format!(
            "Código curto de etiqueta (label_code) inválido: '{trimmed}'. Use apenas letras maiúsculas (A-Z) e dígitos (0-9)."
        )));
    }
    Ok(trimmed.to_string())
}

/// Valida etiqueta/código de contêiner: 1 a 30 caracteres [A-Z0-9-].
pub fn validate_container_code(raw: &str) -> Result<String> {
    let trimmed = raw.trim().to_uppercase();
    ensure_no_control_or_invisible_chars("code", &trimmed)?;
    if trimmed.is_empty() || trimmed.len() > MAX_CONTAINER_CODE_LEN {
        return Err(CoreError::Validation(format!(
            "Etiqueta do contêiner deve ter entre 1 e {MAX_CONTAINER_CODE_LEN} caracteres."
        )));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(CoreError::Validation(format!(
            "Etiqueta do contêiner inválida: '{trimmed}'. Use apenas letras maiúsculas, dígitos e hífen (-)."
        )));
    }
    Ok(trimmed)
}

/// Divide o custo total de um lote (em centavos) entre `quantity` unidades com soma exata.
/// O resto (`total_cost_cents % quantity`) é distribuído (+1 centavo) nas primeiras unidades.
pub fn split_batch_cost_cents(total_cost_cents: i64, quantity: i64) -> Result<Vec<i64>> {
    if total_cost_cents < 0 {
        return Err(CoreError::Validation(
            "Custo total do lote não pode ser negativo.".into(),
        ));
    }
    if !(1..=MAX_BATCH_QUANTITY).contains(&quantity) {
        return Err(CoreError::Validation(format!(
            "Quantidade do lote deve estar entre 1 e {MAX_BATCH_QUANTITY}."
        )));
    }
    let base = total_cost_cents / quantity;
    let rem = total_cost_cents % quantity;
    let mut result = Vec::with_capacity(quantity as usize);
    for i in 0..quantity {
        if i < rem {
            result.push(base + 1);
        } else {
            result.push(base);
        }
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContainerStatus {
    #[default]
    Active,
    Decommissioned,
}

impl ContainerStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Decommissioned => "decommissioned",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "decommissioned" => Ok(Self::Decommissioned),
            other => Err(CoreError::Validation(format!(
                "Status de contêiner inválido: '{other}'. Valores permitidos: active, decommissioned."
            ))),
        }
    }
}

// ============================================================================
// Enums
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContainerType {
    #[default]
    FlightCase,
    Rack,
    Bag,
    Pallet,
    Custom,
}

impl ContainerType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::FlightCase => "flight_case",
            Self::Rack => "rack",
            Self::Bag => "bag",
            Self::Pallet => "pallet",
            Self::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "flight_case" | "flightcase" | "case" => Ok(Self::FlightCase),
            "rack" => Ok(Self::Rack),
            "bag" => Ok(Self::Bag),
            "pallet" => Ok(Self::Pallet),
            "custom" | "box" | "other" => Ok(Self::Custom),
            other => Err(CoreError::Validation(format!(
                "Tipo de contêiner inválido: '{other}'. Valores permitidos: flight_case, rack, bag, pallet, custom."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaType {
    #[default]
    Roll,
    SheetA4,
}

impl MediaType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Roll => "roll",
            Self::SheetA4 => "sheet_a4",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "roll" | "roll_thermal" => Ok(Self::Roll),
            "sheet_a4" | "sheet" | "a4" => Ok(Self::SheetA4),
            other => Err(CoreError::Validation(format!(
                "Tipo de mídia de etiqueta inválido: '{other}'. Valores permitidos: roll, sheet_a4."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BarcodeType {
    #[default]
    Code128,
    None,
}

impl BarcodeType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Code128 => "code128",
            Self::None => "none",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "code128" => Ok(Self::Code128),
            "none" => Ok(Self::None),
            other => Err(CoreError::Validation(format!(
                "Tipo de código de barras inválido: '{other}'. Valores permitidos: code128, none."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TargetPrintType {
    #[default]
    SingleUnit,
    Batch,
    Container,
    ModelStock,
}

impl TargetPrintType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SingleUnit => "single_unit",
            Self::Batch => "batch",
            Self::Container => "container",
            Self::ModelStock => "model_stock",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_lowercase().as_str() {
            "single_unit" | "unit" => Ok(Self::SingleUnit),
            "batch" => Ok(Self::Batch),
            "container" => Ok(Self::Container),
            "model_stock" | "model" => Ok(Self::ModelStock),
            other => Err(CoreError::Validation(format!(
                "Tipo de destino de impressão inválido: '{other}'. Valores permitidos: single_unit, batch, container, model_stock."
            ))),
        }
    }
}

// ============================================================================
// Motor de Esquema de Etiquetas (LabelPattern)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelPattern {
    pub raw: String,
    pub seq_width: usize,
    pub template_prefix: String,
    pub template_suffix: String,
}

#[derive(Debug, Clone, Default)]
pub struct LabelPatternContext<'a> {
    pub prefix: Option<&'a str>,
    pub category_code: Option<&'a str>,
    pub model_code: Option<&'a str>,
    pub year: Option<i32>,
}

impl LabelPattern {
    pub const DEFAULT_PATTERN: &'static str = "{CAT}-{ANO}-{SEQ:4}";
    pub const FALLBACK_PATTERN: &'static str = "EQ{SEQ:6}";

    /// Analisa e valida uma string de padrão de etiqueta.
    /// Exige exatamente um token `{SEQ:N}` onde `1 <= N <= 12`.
    pub fn parse(pattern: &str) -> Result<Self> {
        let trimmed = pattern.trim();
        ensure_no_control_or_invisible_chars("padrão de etiqueta", trimmed)?;

        if trimmed.is_empty() {
            return Err(CoreError::Validation(
                "Padrão de etiqueta não pode ser vazio.".into(),
            ));
        }
        if trimmed.len() > MAX_LABEL_PATTERN_LEN {
            return Err(CoreError::Validation(format!(
                "Padrão de etiqueta não pode exceder {MAX_LABEL_PATTERN_LEN} caracteres."
            )));
        }

        let seq_matches: Vec<(usize, usize, usize)> = {
            let mut matches = Vec::new();
            let mut cursor = 0;
            while let Some(start) = trimmed[cursor..].find("{SEQ:") {
                let abs_start = cursor + start;
                if let Some(end) = trimmed[abs_start..].find('}') {
                    let abs_end = abs_start + end;
                    let width_str = &trimmed[abs_start + 5..abs_end];
                    if let Ok(w) = width_str.parse::<usize>() {
                        matches.push((abs_start, abs_end, w));
                    } else {
                        return Err(CoreError::Validation(format!(
                            "Largura da sequência inválida em '{width_str}'. Deve ser um número de 1 a 12."
                        )));
                    }
                    cursor = abs_end + 1;
                } else {
                    return Err(CoreError::Validation(
                        "Marcador de sequência '{SEQ:' não foi fechado com '}'.".into(),
                    ));
                }
            }
            matches
        };

        if seq_matches.is_empty() {
            return Err(CoreError::Validation(
                "Padrão de etiqueta deve conter exatamente um marcador de sequência {SEQ:N} (ex: {SEQ:4}).".into(),
            ));
        }
        if seq_matches.len() > 1 {
            return Err(CoreError::Validation(
                "Padrão de etiqueta não pode conter múltiplos marcadores de sequência {SEQ:N}."
                    .into(),
            ));
        }

        let (seq_start, seq_end, seq_width) = seq_matches[0];
        if !(1..=12).contains(&seq_width) {
            return Err(CoreError::Validation(format!(
                "Largura da sequência deve estar entre 1 e 12 (recebido: {seq_width})."
            )));
        }

        let template_prefix = trimmed[..seq_start].to_string();
        let template_suffix = trimmed[seq_end + 1..].to_string();

        Ok(Self {
            raw: trimmed.to_string(),
            seq_width,
            template_prefix,
            template_suffix,
        })
    }

    pub fn uses_category_token(&self) -> bool {
        self.raw.contains("{CAT}") || self.raw.contains("{CATEGORIA}")
    }

    pub fn uses_model_token(&self) -> bool {
        self.raw.contains("{MODELO}") || self.raw.contains("{MODEL}")
    }

    pub fn uses_prefix_token(&self) -> bool {
        self.raw.contains("{PREFIXO}") || self.raw.contains("{PREFIX}")
    }

    fn replace_tokens(&self, template: &str, ctx: &LabelPatternContext) -> String {
        let current_year = ctx
            .year
            .unwrap_or_else(|| Utc::now().format("%Y").to_string().parse().unwrap_or(2026));
        let year_4 = format!("{current_year:04}");
        let year_2 = format!("{:02}", current_year % 100);

        let prefix_val = ctx.prefix.unwrap_or("EQ").trim();
        let cat_val = ctx.category_code.unwrap_or("GEN").trim();
        let model_val = ctx.model_code.unwrap_or("MOD").trim();

        template
            .replace("{PREFIXO}", prefix_val)
            .replace("{PREFIX}", prefix_val)
            .replace("{CAT}", cat_val)
            .replace("{CATEGORIA}", cat_val)
            .replace("{MODELO}", model_val)
            .replace("{MODEL}", model_val)
            .replace("{ANO}", &year_4)
            .replace("{YYYY}", &year_4)
            .replace("{YY}", &year_2)
    }

    /// Resolve a chave estática do contador atômico (`counter_key`).
    /// A chave é formada pelos tokens resolvidos em torno do marcador de sequência,
    /// limpando separadores pontuais extras.
    pub fn resolve_counter_key(&self, ctx: &LabelPatternContext) -> String {
        let prefix_part = self.replace_tokens(&self.template_prefix, ctx);
        let suffix_part = self.replace_tokens(&self.template_suffix, ctx);

        let raw_key = format!("{prefix_part}{suffix_part}");
        let cleaned = raw_key
            .trim_matches(|c: char| {
                c == '-' || c == '_' || c == '.' || c == '/' || c.is_whitespace()
            })
            .to_uppercase();

        if cleaned.is_empty() {
            "GLOBAL".to_string()
        } else {
            cleaned
        }
    }

    /// Renderiza uma tag patrimonial completa dado um sequencial numérico.
    /// Retorna erro claro de validação caso `seq` transborde a largura `{SEQ:N}` configurada
    /// (por exemplo, `seq = 1000` em `{SEQ:3}`).
    pub fn render(&self, seq: i64, ctx: &LabelPatternContext) -> Result<String> {
        if seq < 1 {
            return Err(CoreError::Validation(format!(
                "Número sequencial de etiqueta inválido ({seq}): deve ser maior ou igual a 1."
            )));
        }
        let max_seq = 10_i64
            .checked_pow(self.seq_width as u32)
            .map(|p| p - 1)
            .unwrap_or(i64::MAX);
        if seq > max_seq {
            return Err(CoreError::Validation(format!(
                "Sequência patrimonial ({seq}) excede a largura configurada {{SEQ:{}}} (máximo permitido: {max_seq}). Aumente a largura da sequência no padrão de etiqueta.",
                self.seq_width
            )));
        }

        let prefix_part = self.replace_tokens(&self.template_prefix, ctx);
        let suffix_part = self.replace_tokens(&self.template_suffix, ctx);

        let formatted_seq = format!("{:0width$}", seq, width = self.seq_width);
        Ok(format!("{prefix_part}{formatted_seq}{suffix_part}"))
    }
}

// ============================================================================
// Modelos de Domínio: Lotes (UnitBatch)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitBatch {
    pub id: String,
    pub tenant_id: String,
    pub request_id: String,
    pub equipment_model_id: String,
    pub supplier_id: Option<String>,
    pub invoice_number: Option<String>,
    pub acquisition_date: Option<String>,
    pub warranty_expires_at: Option<String>,
    pub total_cost_cents: Option<i64>,
    pub cost_price_cents: Option<i64>,
    pub quantity: i64,
    pub prefix_applied: String,
    pub notes: Option<String>,
    pub created_at: String,
    pub created_by: String,
    #[serde(default)]
    pub created_container_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitBatchDetails {
    pub batch: UnitBatch,
    pub model_name: String,
    pub supplier_name: Option<String>,
    pub units_count: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DistributeBatchIntoCasesInput {
    #[serde(default)]
    pub units_per_case: Option<i64>,
    #[serde(default)]
    pub container_type: Option<ContainerType>,
    #[serde(default)]
    pub name_prefix: Option<String>,
    #[serde(default)]
    pub existing_container_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateUnitBatchInput {
    pub request_id: String,
    pub equipment_model_id: String,
    pub warehouse_id: String,
    pub quantity: i64,
    #[serde(default)]
    pub total_cost_cents: Option<i64>,
    #[serde(default)]
    pub cost_price_cents: Option<i64>,
    pub supplier_id: Option<String>,
    pub invoice_number: Option<String>,
    pub acquisition_date: Option<String>,
    pub warranty_expires_at: Option<String>,
    pub notes: Option<String>,
    pub physical_condition: Option<PhysicalCondition>,
    #[serde(default, alias = "serial_numbers")]
    pub initial_serial_numbers: Option<Vec<String>>,
    pub custom_label_pattern: Option<String>,
    pub container_id: Option<String>,
    #[serde(default)]
    pub distribute_into_cases: Option<DistributeBatchIntoCasesInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewBatchUnitsInput {
    pub equipment_model_id: String,
    pub quantity: i64,
    pub custom_label_pattern: Option<String>,
    #[serde(default)]
    pub units_per_case: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchPreviewItem {
    pub sequence_number: i64,
    pub patrimony_tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchContainerPreview {
    pub cases_count: i64,
    pub units_per_case: i64,
    pub first_code: String,
    pub last_code: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewBatchResult {
    pub counter_key: String,
    pub current_seq: i64,
    pub resolved_pattern: String,
    pub tags: Vec<BatchPreviewItem>,
    #[serde(default)]
    pub container_preview: Option<BatchContainerPreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UnitBatchFilter {
    pub equipment_model_id: Option<String>,
    pub supplier_id: Option<String>,
    pub query: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

// ============================================================================
// Modelos de Domínio: Contêineres (EquipmentContainer)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipmentContainer {
    pub id: String,
    pub tenant_id: String,
    pub code: String,
    pub name: String,
    pub container_type: ContainerType,
    pub status: ContainerStatus,
    pub capacity: i64,
    pub current_warehouse_id: String,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    pub created_by: Option<String>,
}

impl EquipmentContainer {
    pub fn warehouse_id(&self) -> &str {
        &self.current_warehouse_id
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipmentContainerWithCount {
    pub container: EquipmentContainer,
    pub warehouse_name: String,
    pub units_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateEquipmentContainerInput {
    #[serde(default)]
    pub code: Option<String>,
    pub name: String,
    pub container_type: ContainerType,
    pub capacity: Option<i64>,
    pub current_warehouse_id: String,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateEquipmentContainerInput {
    pub expected_updated_at: String,
    pub code: String,
    pub name: String,
    pub container_type: ContainerType,
    pub capacity: Option<i64>,
    pub current_warehouse_id: String,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferContainerInput {
    pub container_id: String,
    pub destination_warehouse_id: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignUnitToContainerInput {
    pub unit_id: String,
    pub container_id: Option<String>,
}

// ============================================================================
// Modelos de Domínio: Modelos de Etiquetas (LabelTemplate)
// Lista fechada de campos — sem HTML livre, sem CSS livre, sem URL (R1)
// ============================================================================

pub const MIN_LABEL_DIMENSION_MM: f64 = 10.0;
pub const MAX_LABEL_DIMENSION_MM: f64 = 300.0;
pub const MIN_LABEL_FONT_PT: f64 = 4.0;
pub const MAX_LABEL_FONT_PT: f64 = 48.0;
pub const MAX_LAYOUT_FIELDS: usize = 30;

/// Lista fechada de campos permitidos em um modelo de etiqueta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelFieldName {
    PatrimonyTag,
    ModelName,
    CategoryName,
    SerialNumber,
    CompanyName,
    CompanyLogo,
    QrCode,
    Barcode,
    ContainerCode,
    BatchCode,
}

/// Alinhamento de texto permitido para campos da etiqueta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LabelTextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Campo estruturado do layout da etiqueta (sem HTML ou CSS arbitrário).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelLayoutField {
    pub field: LabelFieldName,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub font_size_pt: f64,
    #[serde(default)]
    pub align: LabelTextAlign,
    #[serde(default)]
    pub bold: bool,
}

const FORBIDDEN_LABEL_TOKENS: &[&str] = &[
    "<script",
    "</script",
    "<iframe",
    "<object",
    "<embed",
    "<svg",
    "<img",
    "<style",
    "<link",
    "url(",
    "javascript:",
    "vbscript:",
    "data:",
    "@import",
    "expression(",
    "onerror=",
    "onload=",
];

/// Rejeita qualquer tentativa de injeção HTML, CSS livre ou URL em textos de modelo de etiqueta.
pub fn validate_safe_label_text(field_name: &str, value: &str) -> Result<()> {
    ensure_no_control_or_invisible_chars(field_name, value)?;
    let lower = value.to_lowercase();
    for token in FORBIDDEN_LABEL_TOKENS {
        if lower.contains(token) {
            return Err(CoreError::Validation(format!(
                "O campo '{field_name}' contém conteúdo proibido ('{token}'). HTML, CSS livre e URLs não são permitidos."
            )));
        }
    }
    if value.contains('<') || value.contains('>') {
        return Err(CoreError::Validation(format!(
            "O campo '{field_name}' não pode conter marcação HTML ('<' ou '>')."
        )));
    }
    Ok(())
}

/// Valida dimensões físicas e grade de um modelo de etiqueta (10 mm a 300 mm).
#[allow(clippy::too_many_arguments)]
pub fn validate_label_template_dimensions(
    width_mm: f64,
    height_mm: f64,
    columns: i64,
    rows: i64,
    horizontal_pitch_mm: Option<f64>,
    vertical_pitch_mm: Option<f64>,
    top_margin_mm: f64,
    left_margin_mm: f64,
) -> Result<()> {
    if !width_mm.is_finite()
        || !(MIN_LABEL_DIMENSION_MM..=MAX_LABEL_DIMENSION_MM).contains(&width_mm)
    {
        return Err(CoreError::Validation(format!(
            "Largura da etiqueta deve estar entre {MIN_LABEL_DIMENSION_MM} e {MAX_LABEL_DIMENSION_MM} mm (recebido: {width_mm})."
        )));
    }
    if !height_mm.is_finite()
        || !(MIN_LABEL_DIMENSION_MM..=MAX_LABEL_DIMENSION_MM).contains(&height_mm)
    {
        return Err(CoreError::Validation(format!(
            "Altura da etiqueta deve estar entre {MIN_LABEL_DIMENSION_MM} e {MAX_LABEL_DIMENSION_MM} mm (recebido: {height_mm})."
        )));
    }
    if !(1..=20).contains(&columns) {
        return Err(CoreError::Validation(format!(
            "Número de colunas deve estar entre 1 e 20 (recebido: {columns})."
        )));
    }
    if !(1..=50).contains(&rows) {
        return Err(CoreError::Validation(format!(
            "Número de linhas deve estar entre 1 e 50 (recebido: {rows})."
        )));
    }
    if !top_margin_mm.is_finite() || !(0.0..=100.0).contains(&top_margin_mm) {
        return Err(CoreError::Validation(format!(
            "Margem superior deve estar entre 0 e 100 mm (recebido: {top_margin_mm})."
        )));
    }
    if !left_margin_mm.is_finite() || !(0.0..=100.0).contains(&left_margin_mm) {
        return Err(CoreError::Validation(format!(
            "Margem esquerda deve estar entre 0 e 100 mm (recebido: {left_margin_mm})."
        )));
    }
    if let Some(hp) = horizontal_pitch_mm {
        if !hp.is_finite() || hp <= 0.0 || hp > MAX_LABEL_DIMENSION_MM {
            return Err(CoreError::Validation(format!(
                "Passo horizontal inválido: {hp} mm."
            )));
        }
    }
    if let Some(vp) = vertical_pitch_mm {
        if !vp.is_finite() || vp <= 0.0 || vp > MAX_LABEL_DIMENSION_MM {
            return Err(CoreError::Validation(format!(
                "Passo vertical inválido: {vp} mm."
            )));
        }
    }
    Ok(())
}

/// Valida os campos de layout de uma etiqueta contra a lista fechada e faixas físicas/tipográficas.
pub fn validate_layout_fields(
    fields: &[LabelLayoutField],
    label_width_mm: f64,
    label_height_mm: f64,
) -> Result<()> {
    if fields.len() > MAX_LAYOUT_FIELDS {
        return Err(CoreError::Validation(format!(
            "Um modelo de etiqueta não pode conter mais de {MAX_LAYOUT_FIELDS} campos."
        )));
    }
    for (idx, f) in fields.iter().enumerate() {
        if !f.x_mm.is_finite() || f.x_mm < 0.0 || f.x_mm > label_width_mm {
            return Err(CoreError::Validation(format!(
                "Campo #{idx}: posição x_mm ({}) fora dos limites da etiqueta (0..={label_width_mm} mm).",
                f.x_mm
            )));
        }
        if !f.y_mm.is_finite() || f.y_mm < 0.0 || f.y_mm > label_height_mm {
            return Err(CoreError::Validation(format!(
                "Campo #{idx}: posição y_mm ({}) fora dos limites da etiqueta (0..={label_height_mm} mm).",
                f.y_mm
            )));
        }
        if !f.width_mm.is_finite() || f.width_mm <= 0.0 || f.width_mm > label_width_mm {
            return Err(CoreError::Validation(format!(
                "Campo #{idx}: largura width_mm ({}) fora da faixa válida (0 < w <= {label_width_mm} mm).",
                f.width_mm
            )));
        }
        if !f.height_mm.is_finite() || f.height_mm <= 0.0 || f.height_mm > label_height_mm {
            return Err(CoreError::Validation(format!(
                "Campo #{idx}: altura height_mm ({}) fora da faixa válida (0 < h <= {label_height_mm} mm).",
                f.height_mm
            )));
        }
        if !f.font_size_pt.is_finite()
            || !(MIN_LABEL_FONT_PT..=MAX_LABEL_FONT_PT).contains(&f.font_size_pt)
        {
            return Err(CoreError::Validation(format!(
                "Campo #{idx}: tamanho de fonte ({} pt) deve estar entre {MIN_LABEL_FONT_PT} e {MAX_LABEL_FONT_PT} pt.",
                f.font_size_pt
            )));
        }
    }
    Ok(())
}

/// Analisa e valida um JSON de layout de etiqueta rejeitando HTML, CSS livre, URLs e campos desconhecidos.
pub fn parse_and_validate_layout_fields_json(
    raw_json: &str,
    label_width_mm: f64,
    label_height_mm: f64,
) -> Result<Vec<LabelLayoutField>> {
    let lower = raw_json.to_lowercase();
    for token in FORBIDDEN_LABEL_TOKENS {
        if lower.contains(token) {
            return Err(CoreError::Validation(format!(
                "Layout de etiqueta rejeitado por conter padrão proibido ('{token}')."
            )));
        }
    }
    let fields: Vec<LabelLayoutField> = serde_json::from_str(raw_json).map_err(|e| {
        CoreError::Validation(format!(
            "Layout de etiqueta inválido (apenas campos da lista fechada são permitidos): {e}"
        ))
    })?;
    validate_layout_fields(&fields, label_width_mm, label_height_mm)?;
    Ok(fields)
}

/// Gera campos padrão seguros para uma etiqueta com as dimensões informadas.
pub fn default_layout_fields(width_mm: f64, height_mm: f64) -> Vec<LabelLayoutField> {
    let inner_w = (width_mm - 4.0).max(6.0);
    let qr_size = (height_mm * 0.5).clamp(8.0, 20.0).min(width_mm - 4.0);
    let code_x = (qr_size + 4.0).min(width_mm - 4.0);
    let code_w = (width_mm - code_x - 2.0).max(6.0).min(width_mm);
    vec![
        LabelLayoutField {
            field: LabelFieldName::CompanyName,
            x_mm: 2.0,
            y_mm: 1.5,
            width_mm: inner_w * 0.5,
            height_mm: 4.0_f64.min(height_mm),
            font_size_pt: 7.0,
            align: LabelTextAlign::Left,
            bold: true,
        },
        LabelLayoutField {
            field: LabelFieldName::ModelName,
            x_mm: (2.0 + inner_w * 0.5).min(width_mm),
            y_mm: 1.5,
            width_mm: (inner_w * 0.5).min(width_mm),
            height_mm: 4.0_f64.min(height_mm),
            font_size_pt: 6.5,
            align: LabelTextAlign::Right,
            bold: false,
        },
        LabelLayoutField {
            field: LabelFieldName::QrCode,
            x_mm: 2.0,
            y_mm: 6.5_f64.min(height_mm),
            width_mm: qr_size,
            height_mm: qr_size.min(height_mm),
            font_size_pt: 6.0,
            align: LabelTextAlign::Center,
            bold: false,
        },
        LabelLayoutField {
            field: LabelFieldName::Barcode,
            x_mm: code_x,
            y_mm: 6.5_f64.min(height_mm),
            width_mm: code_w,
            height_mm: (height_mm * 0.35).clamp(5.0, 14.0).min(height_mm),
            font_size_pt: 6.0,
            align: LabelTextAlign::Center,
            bold: false,
        },
        LabelLayoutField {
            field: LabelFieldName::PatrimonyTag,
            x_mm: code_x,
            y_mm: (height_mm * 0.65).min(height_mm),
            width_mm: code_w,
            height_mm: 5.0_f64.min(height_mm),
            font_size_pt: 9.0,
            align: LabelTextAlign::Center,
            bold: true,
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelTemplate {
    pub id: String,
    pub tenant_id: String,
    pub name: String,
    pub description: Option<String>,
    pub media_type: MediaType,
    pub width_mm: f64,
    pub height_mm: f64,
    pub columns: i64,
    pub rows: i64,
    pub horizontal_pitch_mm: Option<f64>,
    pub vertical_pitch_mm: Option<f64>,
    pub top_margin_mm: f64,
    pub left_margin_mm: f64,
    pub include_barcode: bool,
    pub barcode_type: BarcodeType,
    pub include_qr: bool,
    pub include_logo: bool,
    pub include_model_name: bool,
    pub include_serial_number: bool,
    pub layout_fields: Vec<LabelLayoutField>,
    pub is_default: bool,
    pub active: bool,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateLabelTemplateInput {
    pub name: String,
    pub description: Option<String>,
    pub media_type: MediaType,
    pub width_mm: f64,
    pub height_mm: f64,
    pub columns: Option<i64>,
    pub rows: Option<i64>,
    pub horizontal_pitch_mm: Option<f64>,
    pub vertical_pitch_mm: Option<f64>,
    pub top_margin_mm: Option<f64>,
    pub left_margin_mm: Option<f64>,
    pub include_barcode: Option<bool>,
    pub barcode_type: Option<BarcodeType>,
    pub include_qr: Option<bool>,
    pub include_logo: Option<bool>,
    pub include_model_name: Option<bool>,
    pub include_serial_number: Option<bool>,
    pub layout_fields: Option<Vec<LabelLayoutField>>,
    pub is_default: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateLabelTemplateInput {
    pub expected_updated_at: String,
    pub name: String,
    pub description: Option<String>,
    pub media_type: MediaType,
    pub width_mm: f64,
    pub height_mm: f64,
    pub columns: Option<i64>,
    pub rows: Option<i64>,
    pub horizontal_pitch_mm: Option<f64>,
    pub vertical_pitch_mm: Option<f64>,
    pub top_margin_mm: Option<f64>,
    pub left_margin_mm: Option<f64>,
    pub include_barcode: Option<bool>,
    pub barcode_type: Option<BarcodeType>,
    pub include_qr: Option<bool>,
    pub include_logo: Option<bool>,
    pub include_model_name: Option<bool>,
    pub include_serial_number: Option<bool>,
    pub layout_fields: Option<Vec<LabelLayoutField>>,
    pub is_default: Option<bool>,
}

// ============================================================================
// Modelos de Domínio: Log de Impressão (LabelPrintLog)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelPrintLog {
    pub id: String,
    pub tenant_id: String,
    pub template_id: Option<String>,
    pub unit_ids_json: String,
    pub batch_id: Option<String>,
    pub reprint_of: Option<String>,
    pub total_printed: i64,
    pub printed_by: String,
    pub printed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordLabelPrintLogInput {
    pub template_id: Option<String>,
    pub unit_ids: Vec<String>,
    pub batch_id: Option<String>,
    #[serde(default)]
    pub reprint_of: Option<String>,
    pub total_printed: i64,
}

// ============================================================================
// Payloads Canônicos de Impressão de Etiquetas (get_label_payloads)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelEntityKind {
    Unit,
    Container,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GetLabelPayloadsInput {
    #[serde(default)]
    pub unit_ids: Option<Vec<String>>,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub container_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelPayloadItem {
    pub kind: LabelEntityKind,
    pub entity_id: String,
    pub patrimony_tag: String,
    pub model_name: String,
    pub category_name: Option<String>,
    pub serial_number: Option<String>,
    pub company_name: String,
    pub company_logo_url: Option<String>,
    pub qr_text: String,
}

// ============================================================================
// Configurações Globais de Etiquetas (tenant_setting) e Prévia do Próximo Código
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelSettings {
    pub default_pattern: String,
    pub default_prefix: String,
    pub updated_at: Option<String>,
}

impl Default for LabelSettings {
    fn default() -> Self {
        Self {
            default_pattern: DEFAULT_COMPANY_LABEL_PATTERN.to_string(),
            default_prefix: DEFAULT_COMPANY_LABEL_PREFIX.to_string(),
            updated_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateLabelSettingsInput {
    #[serde(default)]
    pub expected_updated_at: Option<String>,
    pub default_pattern: String,
    pub default_prefix: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreviewNextLabelCodeInput {
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub category_code_override: Option<String>,
    #[serde(default)]
    pub model_code_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewNextLabelCodeResult {
    pub counter_key: String,
    pub resolved_pattern: String,
    pub next_sequence: i64,
    pub next_code: String,
}

// ============================================================================
// 7. Geração de QR Code Vetorial Puro (SVG - Nível M 15% ECC / ADR-0020)
// ============================================================================

/// Gera string SVG pura contendo QR Code com correção de erro nível M (Medium - 15% de recuperação).
/// Saída 100% vetorial sem dependências externas de renderização bitmap.
pub fn generate_qr_code_svg(payload: &str) -> Result<String> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Validation(
            "Payload para QR Code não pode ser vazio.".into(),
        ));
    }
    if trimmed.len() > 2048 {
        return Err(CoreError::Validation(
            "Payload para QR Code excede limite de 2048 caracteres.".into(),
        ));
    }

    let code = QrCode::with_error_correction_level(trimmed.as_bytes(), EcLevel::M)
        .map_err(|e| CoreError::Validation(format!("Falha ao gerar QR Code: {e}")))?;

    let svg_str = code
        .render::<svg::Color>()
        .quiet_zone(true)
        .module_dimensions(4, 4)
        .build();

    Ok(svg_str)
}

/// Retorna a matriz booleana canônica (dimensão, módulos escuros em row-major) para o QR Code ECC M.
pub fn generate_qr_code_matrix(payload: &str) -> Result<(usize, Vec<bool>)> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Validation(
            "Payload para QR Code não pode ser vazio.".into(),
        ));
    }
    let code = QrCode::with_error_correction_level(trimmed.as_bytes(), EcLevel::M)
        .map_err(|e| CoreError::Validation(format!("Falha ao gerar matriz QR Code: {e}")))?;
    let width = code.width();
    let modules: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Ok((width, modules))
}

/// Constrói o payload canônico para QR Code de etiqueta patrimonial conforme ADR-0019 / ADR-0020.
/// Conteúdo exato: `"ER1:<etiqueta>"` (sem dado pessoal nem financeiro).
pub fn build_canonical_qr_payload(patrimony_tag: &str) -> String {
    format!("ER1:{}", patrimony_tag.trim())
}

// ============================================================================
// Testes Unitários Puros
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_label_pattern_parsing_and_rendering() {
        let pattern = LabelPattern::parse("{CAT}-{ANO}-{SEQ:4}").expect("valid pattern");
        assert_eq!(pattern.seq_width, 4);

        let ctx = LabelPatternContext {
            prefix: None,
            category_code: Some("ILU"),
            model_code: Some("PAR64"),
            year: Some(2026),
        };

        assert_eq!(pattern.resolve_counter_key(&ctx), "ILU-2026");
        assert_eq!(pattern.render(1, &ctx).unwrap(), "ILU-2026-0001");
        assert_eq!(pattern.render(42, &ctx).unwrap(), "ILU-2026-0042");
        assert_eq!(pattern.render(9999, &ctx).unwrap(), "ILU-2026-9999");
        // Quando ultrapassa a largura configurada {SEQ:4}, gera erro claro de transbordo:
        assert!(pattern.render(10000, &ctx).is_err());

        // Transbordo em {SEQ:3} passando de 999
        let p3 = LabelPattern::parse("PLI-{SEQ:3}").expect("valid seq3");
        assert_eq!(p3.render(999, &ctx).unwrap(), "PLI-999");
        assert!(p3.render(1000, &ctx).is_err());
    }

    #[test]
    fn test_label_pattern_with_prefix_and_yy() {
        let pattern = LabelPattern::parse("{PREFIXO}-{YY}-{SEQ:6}").expect("valid pattern");
        let ctx = LabelPatternContext {
            prefix: Some("EVR"),
            category_code: None,
            model_code: None,
            year: Some(2026),
        };

        assert_eq!(pattern.resolve_counter_key(&ctx), "EVR-26");
        assert_eq!(pattern.render(5, &ctx).unwrap(), "EVR-26-000005");
    }

    #[test]
    fn test_label_pattern_pure_seq() {
        let pattern = LabelPattern::parse("{SEQ:6}").expect("valid pure seq");
        let ctx = LabelPatternContext::default();
        assert_eq!(pattern.resolve_counter_key(&ctx), "GLOBAL");
        assert_eq!(pattern.render(1, &ctx).unwrap(), "000001");
    }

    #[test]
    fn test_label_pattern_invalid_cases() {
        assert!(LabelPattern::parse("").is_err());
        assert!(LabelPattern::parse("ILU-2026").is_err(), "must have SEQ");
        assert!(
            LabelPattern::parse("{SEQ:4}-{SEQ:4}").is_err(),
            "multiple SEQ not allowed"
        );
        assert!(
            LabelPattern::parse("{SEQ:0}").is_err(),
            "seq width 0 invalid"
        );
        assert!(
            LabelPattern::parse("{SEQ:13}").is_err(),
            "seq width 13 invalid"
        );
        assert!(
            LabelPattern::parse("{SEQ:abc}").is_err(),
            "seq width non-numeric"
        );
        assert!(LabelPattern::parse("{SEQ:4").is_err(), "unclosed bracket");
    }

    #[test]
    fn test_enums_parsing_and_str() {
        assert_eq!(
            ContainerType::parse("flight_case").unwrap(),
            ContainerType::FlightCase
        );
        assert_eq!(
            ContainerType::parse("case").unwrap(),
            ContainerType::FlightCase
        );
        assert_eq!(ContainerType::parse("rack").unwrap(), ContainerType::Rack);
        assert!(ContainerType::parse("invalid").is_err());

        assert_eq!(MediaType::parse("roll").unwrap(), MediaType::Roll);
        assert_eq!(MediaType::parse("sheet_a4").unwrap(), MediaType::SheetA4);
        assert!(MediaType::parse("unknown").is_err());

        assert_eq!(BarcodeType::parse("code128").unwrap(), BarcodeType::Code128);
        assert_eq!(BarcodeType::parse("none").unwrap(), BarcodeType::None);
        assert!(BarcodeType::parse("unknown").is_err());

        assert_eq!(
            TargetPrintType::parse("single_unit").unwrap(),
            TargetPrintType::SingleUnit
        );
        assert_eq!(
            TargetPrintType::parse("batch").unwrap(),
            TargetPrintType::Batch
        );
        assert_eq!(
            TargetPrintType::parse("container").unwrap(),
            TargetPrintType::Container
        );
        assert!(TargetPrintType::parse("unknown").is_err());
    }

    #[test]
    fn test_qr_code_er1_payload_matrix_and_svg_verification() {
        // Payload canônico exato: "ER1:<etiqueta>" (sem dado pessoal nem financeiro)
        let payload = build_canonical_qr_payload("EQ000001");
        assert_eq!(payload, "ER1:EQ000001");
        assert_eq!(build_canonical_qr_payload("PLI-0001"), "ER1:PLI-0001");
        assert_eq!(build_canonical_qr_payload("CASE-0001"), "ER1:CASE-0001");

        // Valida rejeição de payload vazio
        assert!(generate_qr_code_svg("").is_err());
        assert!(generate_qr_code_svg("   ").is_err());

        // Matriz de referência ISO/IEC 18004 (Version 1-M = 21x21 módulos) para "ER1:EQ000001"
        let (width, ref_matrix) =
            generate_qr_code_matrix(&payload).expect("deve gerar matriz de referência");
        assert_eq!(
            width, 21,
            "ER1:EQ000001 (12 bytes) em ECC M deve produzir QR Version 1 (21x21)"
        );
        assert_eq!(ref_matrix.len(), width * width);

        // Verifica os 3 padrões localizadores 7x7 (top-left, top-right, bottom-left)
        let assert_finder_7x7 = |ox: usize, oy: usize| {
            for dy in 0..7 {
                for dx in 0..7 {
                    let expected_dark = dx == 0
                        || dx == 6
                        || dy == 0
                        || dy == 6
                        || ((2..=4).contains(&dx) && (2..=4).contains(&dy));
                    let actual = ref_matrix[(oy + dy) * width + (ox + dx)];
                    assert_eq!(
                        actual,
                        expected_dark,
                        "Divergência no finder pattern em ({}, {})",
                        ox + dx,
                        oy + dy
                    );
                }
            }
        };
        assert_finder_7x7(0, 0);
        assert_finder_7x7(width - 7, 0);
        assert_finder_7x7(0, width - 7);

        // Gera SVG e reconstrói a matriz decodificando todos os comandos "M<x> <y>h<w>v<h>" do <path>
        let svg = generate_qr_code_svg(&payload).expect("deve gerar SVG de QR Code");
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
        assert!(svg.contains("viewBox=\"0 0 116 116\"")); // (21 + 4*2 quiet zone) * 4px = 116

        let path_start = svg.find("d=\"").expect("SVG deve conter atributo d=") + 3;
        let path_end = svg[path_start..]
            .find('"')
            .expect("Atributo d= deve ser fechado")
            + path_start;
        let path_data = &svg[path_start..path_end];

        // Quiet zone padrão da crate qrcode é 4 módulos; module_dimensions é 4x4 => offset = 16px, step = 4px
        let mut decoded_matrix = vec![false; width * width];
        for segment in path_data.split('M').skip(1) {
            let mut coords_and_rest = segment.split('h');
            let coords = coords_and_rest.next().unwrap().trim();
            let mut xy = coords.split_whitespace();
            let px: usize = xy.next().unwrap().parse().unwrap();
            let py: usize = xy.next().unwrap().parse().unwrap();
            let h_rest = coords_and_rest.next().unwrap();
            let run_px: usize = h_rest.split('v').next().unwrap().parse().unwrap();

            let mx = (px - 16) / 4;
            let my = (py - 16) / 4;
            let run_modules = run_px / 4;
            for k in 0..run_modules {
                decoded_matrix[my * width + (mx + k)] = true;
            }
        }

        // Prova de equivalência 1:1 entre o SVG decodificado e a matriz QR de referência ECC M
        assert_eq!(
            decoded_matrix, ref_matrix,
            "A matriz decodificada do SVG deve coincidir módulo a módulo com a matriz de referência ECC M"
        );
    }

    #[test]
    fn test_label_template_rejects_injection_and_out_of_range() {
        // Rejeição de injeção HTML, CSS livre e URL em textos
        assert!(validate_safe_label_text("name", "<script>alert(1)</script>").is_err());
        assert!(validate_safe_label_text("name", "Etiqueta url(https://evil.test/x)").is_err());
        assert!(validate_safe_label_text("description", "javascript:alert(1)").is_err());
        assert!(validate_safe_label_text("description", "@import url('evil.css')").is_err());
        assert!(validate_safe_label_text("name", "<b>bold</b>").is_err());
        assert!(validate_safe_label_text("name", "Rolo Térmico 50x30 mm").is_ok());

        // Rejeição em JSON de layout para padrões proibidos e campos fora da lista fechada
        assert!(parse_and_validate_layout_fields_json(
            r#"[{"field":"<script>","x_mm":1,"y_mm":1,"width_mm":10,"height_mm":5,"font_size_pt":10}]"#,
            50.0,
            30.0
        )
        .is_err());
        assert!(parse_and_validate_layout_fields_json(
            r#"[{"field":"patrimony_tag","custom_css":"background:url(http://x)","x_mm":1,"y_mm":1,"width_mm":10,"height_mm":5,"font_size_pt":10}]"#,
            50.0,
            30.0
        )
        .is_err());
        assert!(parse_and_validate_layout_fields_json(
            r#"[{"field":"patrimony_tag","extra":"@import 'x.css'","x_mm":1,"y_mm":1,"width_mm":10,"height_mm":5,"font_size_pt":10}]"#,
            50.0,
            30.0
        )
        .is_err());
        assert!(parse_and_validate_layout_fields_json(
            r#"[{"field":"raw_html","x_mm":1,"y_mm":1,"width_mm":10,"height_mm":5,"font_size_pt":10}]"#,
            50.0,
            30.0
        )
        .is_err());

        // Rejeição de tamanho de fonte fora de [4, 48] pt
        let small_font = vec![LabelLayoutField {
            field: LabelFieldName::PatrimonyTag,
            x_mm: 2.0,
            y_mm: 2.0,
            width_mm: 20.0,
            height_mm: 8.0,
            font_size_pt: 3.5,
            align: LabelTextAlign::Center,
            bold: true,
        }];
        assert!(validate_layout_fields(&small_font, 50.0, 30.0).is_err());

        let huge_font = vec![LabelLayoutField {
            field: LabelFieldName::PatrimonyTag,
            x_mm: 2.0,
            y_mm: 2.0,
            width_mm: 20.0,
            height_mm: 8.0,
            font_size_pt: 48.5,
            align: LabelTextAlign::Center,
            bold: true,
        }];
        assert!(validate_layout_fields(&huge_font, 50.0, 30.0).is_err());

        // Rejeição de posição/dimensão fora de faixa
        let out_of_bounds = vec![LabelLayoutField {
            field: LabelFieldName::ModelName,
            x_mm: 55.0,
            y_mm: 2.0,
            width_mm: 20.0,
            height_mm: 8.0,
            font_size_pt: 10.0,
            align: LabelTextAlign::Left,
            bold: false,
        }];
        assert!(validate_layout_fields(&out_of_bounds, 50.0, 30.0).is_err());

        // Dimensões do template fora de [10, 300] mm
        assert!(validate_label_template_dimensions(9.0, 30.0, 1, 1, None, None, 0.0, 0.0).is_err());
        assert!(
            validate_label_template_dimensions(50.0, 301.0, 1, 1, None, None, 0.0, 0.0).is_err()
        );
        assert!(validate_label_template_dimensions(50.0, 30.0, 1, 1, None, None, 0.0, 0.0).is_ok());

        // Layout padrão válido
        let defaults = default_layout_fields(50.0, 30.0);
        assert!(validate_layout_fields(&defaults, 50.0, 30.0).is_ok());
    }
}
