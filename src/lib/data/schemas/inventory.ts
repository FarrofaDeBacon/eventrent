import { z } from "zod";

// ==========================================
// ENUMS & LITERALS
// ==========================================

export const UnitStatusSchema = z.enum([
  "available",
  "maintenance",
  "damaged",
  "lost",
  "decommissioned",
]);
export type UnitStatus = z.infer<typeof UnitStatusSchema>;

export const UnitOriginSchema = z.enum(["own", "third_party"]);
export type UnitOrigin = z.infer<typeof UnitOriginSchema>;

export const PhysicalConditionSchema = z.enum([
  "new",
  "good",
  "fair",
  "poor",
  "damaged",
]);
export type PhysicalCondition = z.infer<typeof PhysicalConditionSchema>;

export const StockMovementTypeSchema = z.enum([
  "purchase_in",
  "return_in",
  "transfer_out",
  "transfer_in",
  "status_change",
  "loss_out",
  "decommission_out",
  "adjustment_in",
  "adjustment_out",
  "recovery_in",
]);
export type StockMovementType = z.infer<typeof StockMovementTypeSchema>;

// ==========================================
// 1. WAREHOUSES (Depósitos)
// ==========================================

export const WarehouseSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  name: z.string(),
  code: z.string(),
  description: z.string().nullable().optional(),
  address_line1: z.string().nullable().optional(),
  address_line2: z.string().nullable().optional(),
  city: z.string().nullable().optional(),
  state: z.string().nullable().optional(),
  postal_code: z.string().nullable().optional(),
  is_default: z.boolean(),
  active: z.boolean(),
  created_at: z.string(),
  updated_at: z.string(),
  deleted_at: z.string().nullable().optional(),
  created_by: z.string().nullable().optional(),
});
export type Warehouse = z.infer<typeof WarehouseSchema>;

export const CreateWarehouseInputSchema = z.object({
  name: z.string().min(1, "Nome do depósito é obrigatório"),
  code: z.string().min(1, "Código do depósito é obrigatório"),
  description: z.string().nullable().optional(),
  address_line1: z.string().nullable().optional(),
  address_line2: z.string().nullable().optional(),
  city: z.string().nullable().optional(),
  state: z.string().nullable().optional(),
  postal_code: z.string().nullable().optional(),
  is_default: z.boolean().optional(),
});
export type CreateWarehouseInput = z.infer<typeof CreateWarehouseInputSchema>;

export const UpdateWarehouseInputSchema = z.object({
  expected_updated_at: z.string(),
  name: z.string().min(1, "Nome do depósito é obrigatório"),
  code: z.string().min(1, "Código do depósito é obrigatório"),
  description: z.string().nullable().optional(),
  address_line1: z.string().nullable().optional(),
  address_line2: z.string().nullable().optional(),
  city: z.string().nullable().optional(),
  state: z.string().nullable().optional(),
  postal_code: z.string().nullable().optional(),
  active: z.boolean().optional(),
});
export type UpdateWarehouseInput = z.infer<typeof UpdateWarehouseInputSchema>;

// ==========================================
// 2. EQUIPMENT UNITS (Unidades Físicas)
// ==========================================

export const EquipmentUnitSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  equipment_model_id: z.string(),
  warehouse_id: z.string(),
  patrimony_tag: z.string(),
  serial_number: z.string().nullable().optional(),
  status: UnitStatusSchema,
  physical_condition: PhysicalConditionSchema,
  notes: z.string().nullable().optional(),
  acquisition_date: z.string().nullable().optional(),
  warranty_expires_at: z.string().nullable().optional(),
  acquisition_cost_cents: z.number().int().nonnegative().nullable().optional(),
  supplier_id: z.string().nullable().optional(),
  invoice_number: z.string().nullable().optional(),
  origin: UnitOriginSchema,
  return_by: z.string().nullable().optional(),
  usage_hours: z.number().int().nonnegative(),
  location_note: z.string().nullable().optional(),
  batch_id: z.string().nullable().optional(),
  container_id: z.string().nullable().optional(),
  active: z.boolean(),
  created_at: z.string(),
  updated_at: z.string(),
  deleted_at: z.string().nullable().optional(),
  created_by: z.string().nullable().optional(),
});
export type EquipmentUnit = z.infer<typeof EquipmentUnitSchema>;

export const EquipmentUnitDetailsSchema = z.object({
  unit: EquipmentUnitSchema,
  model_name: z.string(),
  warehouse_name: z.string(),
  model_thumbnail_url: z.string().nullable().optional(),
});
export type EquipmentUnitDetails = z.infer<typeof EquipmentUnitDetailsSchema>;

export const EquipmentUnitListPageSchema = z.object({
  items: z.array(EquipmentUnitDetailsSchema),
  next_cursor: z.string().nullable().optional(),
  has_more: z.boolean(),
});
export type EquipmentUnitListPage = z.infer<typeof EquipmentUnitListPageSchema>;

export const CreateEquipmentUnitInputSchema = z.object({
  equipment_model_id: z.string().min(1, "Modelo é obrigatório"),
  warehouse_id: z.string().nullable().optional(),
  serial_number: z.string().nullable().optional(),
  physical_condition: PhysicalConditionSchema.optional(),
  notes: z.string().nullable().optional(),
  acquisition_date: z.string().nullable().optional(),
  warranty_expires_at: z.string().nullable().optional(),
  acquisition_cost_cents: z.number().int().nonnegative().nullable().optional(),
  supplier_id: z.string().nullable().optional(),
  invoice_number: z.string().nullable().optional(),
  origin: UnitOriginSchema.optional(),
  return_by: z.string().nullable().optional(),
  usage_hours: z.number().int().nonnegative().optional(),
  location_note: z.string().nullable().optional(),
});
export type CreateEquipmentUnitInput = z.infer<
  typeof CreateEquipmentUnitInputSchema
>;

export const UpdateEquipmentUnitInputSchema = z.object({
  expected_updated_at: z.string(),
  warehouse_id: z.string().nullable().optional(),
  serial_number: z.string().nullable().optional(),
  status: UnitStatusSchema.optional(),
  physical_condition: PhysicalConditionSchema.optional(),
  notes: z.string().nullable().optional(),
  acquisition_date: z.string().nullable().optional(),
  warranty_expires_at: z.string().nullable().optional(),
  acquisition_cost_cents: z.number().int().nonnegative().nullable().optional(),
  supplier_id: z.string().nullable().optional(),
  invoice_number: z.string().nullable().optional(),
  origin: UnitOriginSchema.optional(),
  return_by: z.string().nullable().optional(),
  usage_hours: z.number().int().nonnegative().optional(),
  location_note: z.string().nullable().optional(),
  active: z.boolean().optional(),
  status_change_reason: z.string().nullable().optional(),
});
export type UpdateEquipmentUnitInput = z.infer<
  typeof UpdateEquipmentUnitInputSchema
>;

export const DecommissionEquipmentUnitInputSchema = z.object({
  expected_updated_at: z.string(),
  reason: z.string().min(1, "Motivo da baixa é obrigatório"),
});
export type DecommissionEquipmentUnitInput = z.infer<
  typeof DecommissionEquipmentUnitInputSchema
>;

export const EquipmentUnitFilterSchema = z.object({
  equipment_model_id: z.string().optional(),
  warehouse_id: z.string().optional(),
  status: UnitStatusSchema.optional(),
  active_only: z.boolean().optional(),
  batch_id: z.string().optional(),
  container_id: z.string().optional(),
  search: z.string().optional(),
  cursor: z.string().optional(),
  limit: z.number().int().positive().optional(),
});
export type EquipmentUnitFilter = z.infer<typeof EquipmentUnitFilterSchema>;

// ==========================================
// 3. STOCK & MOVEMENTS (Estoque e Saldos)
// ==========================================

export const StockBalanceSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  warehouse_id: z.string(),
  equipment_model_id: z.string(),
  quantity_on_hand: z.number().int().nonnegative(),
  quantity_maintenance: z.number().int().nonnegative(),
  min_quantity: z.number().int().nonnegative(),
  updated_at: z.string(),
});
export type StockBalance = z.infer<typeof StockBalanceSchema>;

export const StockMovementSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  equipment_model_id: z.string(),
  equipment_unit_id: z.string().nullable().optional(),
  from_warehouse_id: z.string().nullable().optional(),
  to_warehouse_id: z.string().nullable().optional(),
  movement_type: StockMovementTypeSchema,
  quantity: z.number().int().positive(),
  previous_unit_status: UnitStatusSchema.nullable().optional(),
  new_unit_status: UnitStatusSchema.nullable().optional(),
  reason: z.string(),
  reference_id: z.string().nullable().optional(),
  performed_by_user_id: z.string(),
  created_at: z.string(),
});
export type StockMovement = z.infer<typeof StockMovementSchema>;

export const RecordStockMovementInputSchema = z.object({
  equipment_model_id: z.string().min(1, "Modelo é obrigatório"),
  from_warehouse_id: z.string().nullable().optional(),
  to_warehouse_id: z.string().nullable().optional(),
  movement_type: StockMovementTypeSchema,
  quantity: z.number().int().positive("Quantidade deve ser maior que zero"),
  reason: z.string().min(1, "Motivo é obrigatório"),
  reference_id: z.string().nullable().optional(),
});
export type RecordStockMovementInput = z.infer<
  typeof RecordStockMovementInputSchema
>;

export const StockMovementFilterSchema = z.object({
  equipment_model_id: z.string().optional(),
  equipment_unit_id: z.string().optional(),
  warehouse_id: z.string().optional(),
  movement_type: StockMovementTypeSchema.optional(),
  limit: z.number().int().positive().optional(),
});
export type StockMovementFilter = z.infer<typeof StockMovementFilterSchema>;

// ==========================================
// 4. LOTES DE TOMBAMENTO (Unit Batches)
// ==========================================

export const ContainerTypeSchema = z.enum([
  "flight_case",
  "rack",
  "bag",
  "pallet",
  "custom",
]);
export type ContainerType = z.infer<typeof ContainerTypeSchema>;

export const UnitBatchSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  request_id: z.string(),
  equipment_model_id: z.string(),
  supplier_id: z.string().nullable().optional(),
  invoice_number: z.string().nullable().optional(),
  acquisition_date: z.string().nullable().optional(),
  warranty_expires_at: z.string().nullable().optional(),
  total_cost_cents: z.number().int().nonnegative().nullable().optional(),
  cost_price_cents: z.number().int().nonnegative().nullable().optional(),
  quantity: z.number().int().min(1).max(500),
  prefix_applied: z.string().nullable().optional(),
  notes: z.string().nullable().optional(),
  created_at: z.string(),
  created_by: z.string().nullable().optional(),
  created_container_ids: z.array(z.string()).optional().default([]),
});
export type UnitBatch = z.infer<typeof UnitBatchSchema>;

export const UnitBatchDetailsSchema = z.object({
  batch: UnitBatchSchema,
  model_name: z.string(),
  supplier_name: z.string().nullable().optional(),
  first_tag: z.string().nullable().optional(),
  last_tag: z.string().nullable().optional(),
});
export type UnitBatchDetails = z.infer<typeof UnitBatchDetailsSchema>;

export const DistributeBatchIntoCasesInputSchema = z.object({
  units_per_case: z.number().int().min(1).max(500).nullable().optional(),
  container_type: ContainerTypeSchema.nullable().optional(),
  name_prefix: z.string().nullable().optional(),
  existing_container_ids: z.array(z.string()).nullable().optional(),
});
export type DistributeBatchIntoCasesInput = z.infer<
  typeof DistributeBatchIntoCasesInputSchema
>;

export const CreateUnitBatchInputSchema = z.object({
  request_id: z.string().min(1, "Identificador de requisição é obrigatório"),
  equipment_model_id: z.string().min(1, "Modelo é obrigatório"),
  warehouse_id: z.string().min(1, "Depósito é obrigatório"),
  quantity: z
    .number()
    .int()
    .min(1)
    .max(500, "Limite máximo de 500 unidades por lote"),
  supplier_id: z.string().nullable().optional(),
  invoice_number: z.string().nullable().optional(),
  acquisition_date: z.string().nullable().optional(),
  warranty_expires_at: z.string().nullable().optional(),
  total_cost_cents: z.number().int().nonnegative().nullable().optional(),
  cost_price_cents: z.number().int().nonnegative().nullable().optional(),
  custom_label_pattern: z.string().nullable().optional(),
  serial_numbers: z.array(z.string()).optional(),
  notes: z.string().nullable().optional(),
  container_id: z.string().nullable().optional(),
  distribute_into_cases:
    DistributeBatchIntoCasesInputSchema.nullable().optional(),
});
export type CreateUnitBatchInput = z.infer<typeof CreateUnitBatchInputSchema>;

export const UnitBatchFilterSchema = z.object({
  equipment_model_id: z.string().optional(),
  supplier_id: z.string().optional(),
  query: z.string().optional(),
  limit: z.number().int().positive().optional(),
  offset: z.number().int().nonnegative().optional(),
});
export type UnitBatchFilter = z.infer<typeof UnitBatchFilterSchema>;

export const PreviewBatchUnitsInputSchema = z.object({
  equipment_model_id: z.string().min(1),
  quantity: z.number().int().positive(),
  custom_label_pattern: z.string().nullable().optional(),
  units_per_case: z.number().int().min(1).max(500).nullable().optional(),
});
export type PreviewBatchUnitsInput = z.infer<
  typeof PreviewBatchUnitsInputSchema
>;

export const BatchPreviewItemSchema = z.object({
  sequence_number: z.number().int(),
  patrimony_tag: z.string(),
});
export type BatchPreviewItem = z.infer<typeof BatchPreviewItemSchema>;

export const BatchContainerPreviewSchema = z.object({
  cases_count: z.number().int().positive(),
  units_per_case: z.number().int().positive(),
  first_code: z.string(),
  last_code: z.string(),
  summary: z.string(),
});
export type BatchContainerPreview = z.infer<typeof BatchContainerPreviewSchema>;

export const PreviewBatchResultSchema = z.object({
  counter_key: z.string(),
  current_seq: z.number().int(),
  resolved_pattern: z.string(),
  tags: z.array(BatchPreviewItemSchema),
  container_preview: BatchContainerPreviewSchema.nullable().optional(),
});
export type PreviewBatchResult = z.infer<typeof PreviewBatchResultSchema>;

// ==========================================
// 5. CONTÊINERES / FLIGHT CASES (Equipment Containers)
// ==========================================

export const ContainerStatusSchema = z.enum(["active", "decommissioned"]);
export type ContainerStatus = z.infer<typeof ContainerStatusSchema>;

export const EquipmentContainerSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  code: z.string(),
  name: z.string(),
  container_type: ContainerTypeSchema,
  status: ContainerStatusSchema.default("active"),
  capacity: z.number().int().nonnegative(),
  current_warehouse_id: z.string(),
  notes: z.string().nullable().optional(),
  created_at: z.string(),
  updated_at: z.string(),
  deleted_at: z.string().nullable().optional(),
  created_by: z.string().nullable().optional(),
});
export type EquipmentContainer = z.infer<typeof EquipmentContainerSchema>;

export const EquipmentContainerWithCountSchema = z.object({
  container: EquipmentContainerSchema,
  warehouse_name: z.string(),
  units_count: z.number().int().nonnegative(),
});
export type EquipmentContainerWithCount = z.infer<
  typeof EquipmentContainerWithCountSchema
>;

export const CreateEquipmentContainerInputSchema = z.object({
  code: z.string().nullable().optional(),
  name: z.string().min(1, "Nome do contêiner é obrigatório"),
  container_type: ContainerTypeSchema,
  capacity: z.number().int().nonnegative().optional(),
  current_warehouse_id: z.string().min(1, "Depósito é obrigatório"),
  notes: z.string().nullable().optional(),
});
export type CreateEquipmentContainerInput = z.infer<
  typeof CreateEquipmentContainerInputSchema
>;

export const UpdateEquipmentContainerInputSchema = z.object({
  expected_updated_at: z.string(),
  code: z.string().min(1),
  name: z.string().min(1),
  container_type: ContainerTypeSchema,
  capacity: z.number().int().nonnegative().optional(),
  current_warehouse_id: z.string().min(1),
  notes: z.string().nullable().optional(),
});
export type UpdateEquipmentContainerInput = z.infer<
  typeof UpdateEquipmentContainerInputSchema
>;

export const TransferContainerInputSchema = z.object({
  container_id: z.string().min(1),
  destination_warehouse_id: z.string().min(1),
  reason: z.string().nullable().optional(),
});
export type TransferContainerInput = z.infer<
  typeof TransferContainerInputSchema
>;

export const AssignUnitToContainerInputSchema = z.object({
  unit_id: z.string().min(1),
  container_id: z.string().nullable().optional(),
});
export type AssignUnitToContainerInput = z.infer<
  typeof AssignUnitToContainerInputSchema
>;

// ==========================================
// 6. MODELOS DE ETIQUETA E IMPRESSÃO (Labels & QR Code)
// ==========================================

export const MediaTypeSchema = z.enum(["roll", "sheet_a4"]);
export type MediaType = z.infer<typeof MediaTypeSchema>;

export const BarcodeTypeSchema = z.enum(["code128", "none"]);
export type BarcodeType = z.infer<typeof BarcodeTypeSchema>;

export const LabelFieldNameSchema = z.enum([
  "patrimony_tag",
  "model_name",
  "category_name",
  "serial_number",
  "company_name",
  "company_logo",
  "qr_code",
  "barcode",
  "container_code",
  "batch_code",
]);
export type LabelFieldName = z.infer<typeof LabelFieldNameSchema>;

export const LabelTextAlignSchema = z.enum(["left", "center", "right"]);
export type LabelTextAlign = z.infer<typeof LabelTextAlignSchema>;

export const LabelLayoutFieldSchema = z
  .object({
    field: LabelFieldNameSchema,
    x_mm: z.number().nonnegative(),
    y_mm: z.number().nonnegative(),
    width_mm: z.number().positive(),
    height_mm: z.number().positive(),
    font_size_pt: z.number().min(4).max(48),
    align: LabelTextAlignSchema.default("left"),
    bold: z.boolean().default(false),
  })
  .strict();
export type LabelLayoutField = z.infer<typeof LabelLayoutFieldSchema>;

export const LabelTemplateSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  name: z.string(),
  description: z.string().nullable().optional(),
  media_type: MediaTypeSchema,
  width_mm: z.number().min(10).max(300),
  height_mm: z.number().min(10).max(300),
  columns: z.number().int().min(1).max(20),
  rows: z.number().int().min(1).max(50),
  horizontal_pitch_mm: z.number().nullable().optional(),
  vertical_pitch_mm: z.number().nullable().optional(),
  top_margin_mm: z.number().nonnegative(),
  left_margin_mm: z.number().nonnegative(),
  include_barcode: z.boolean(),
  barcode_type: BarcodeTypeSchema,
  include_qr: z.boolean(),
  include_logo: z.boolean(),
  include_model_name: z.boolean(),
  include_serial_number: z.boolean(),
  layout_fields: z.array(LabelLayoutFieldSchema),
  is_default: z.boolean(),
  active: z.boolean(),
  created_at: z.string(),
  updated_at: z.string(),
  deleted_at: z.string().nullable().optional(),
});
export type LabelTemplate = z.infer<typeof LabelTemplateSchema>;

export const CreateLabelTemplateInputSchema = z.object({
  name: z.string().min(1, "Nome do modelo é obrigatório"),
  description: z.string().nullable().optional(),
  media_type: MediaTypeSchema,
  width_mm: z.number().min(10).max(300),
  height_mm: z.number().min(10).max(300),
  columns: z.number().int().min(1).max(20).optional(),
  rows: z.number().int().min(1).max(50).optional(),
  horizontal_pitch_mm: z.number().optional(),
  vertical_pitch_mm: z.number().optional(),
  top_margin_mm: z.number().nonnegative().optional(),
  left_margin_mm: z.number().nonnegative().optional(),
  include_barcode: z.boolean().optional(),
  barcode_type: BarcodeTypeSchema.optional(),
  include_qr: z.boolean().optional(),
  include_logo: z.boolean().optional(),
  include_model_name: z.boolean().optional(),
  include_serial_number: z.boolean().optional(),
  layout_fields: z.array(LabelLayoutFieldSchema).optional(),
  is_default: z.boolean().optional(),
});
export type CreateLabelTemplateInput = z.infer<
  typeof CreateLabelTemplateInputSchema
>;

export const UpdateLabelTemplateInputSchema = z.object({
  expected_updated_at: z.string(),
  name: z.string().min(1),
  description: z.string().nullable().optional(),
  media_type: MediaTypeSchema,
  width_mm: z.number().min(10).max(300),
  height_mm: z.number().min(10).max(300),
  columns: z.number().int().min(1).max(20).optional(),
  rows: z.number().int().min(1).max(50).optional(),
  horizontal_pitch_mm: z.number().optional(),
  vertical_pitch_mm: z.number().optional(),
  top_margin_mm: z.number().nonnegative().optional(),
  left_margin_mm: z.number().nonnegative().optional(),
  include_barcode: z.boolean().optional(),
  barcode_type: BarcodeTypeSchema.optional(),
  include_qr: z.boolean().optional(),
  include_logo: z.boolean().optional(),
  include_model_name: z.boolean().optional(),
  include_serial_number: z.boolean().optional(),
  layout_fields: z.array(LabelLayoutFieldSchema).optional(),
  is_default: z.boolean().optional(),
});
export type UpdateLabelTemplateInput = z.infer<
  typeof UpdateLabelTemplateInputSchema
>;

export const LabelPrintLogSchema = z.object({
  id: z.string(),
  tenant_id: z.string(),
  template_id: z.string().nullable().optional(),
  unit_ids_json: z.string(),
  batch_id: z.string().nullable().optional(),
  reprint_of: z.string().nullable().optional(),
  total_printed: z.number().int().min(1).max(500),
  printed_by: z.string(),
  printed_at: z.string(),
});
export type LabelPrintLog = z.infer<typeof LabelPrintLogSchema>;

export const RecordLabelPrintLogInputSchema = z.object({
  template_id: z.string().nullable().optional(),
  unit_ids: z.array(z.string()).max(500),
  batch_id: z.string().nullable().optional(),
  reprint_of: z.string().nullable().optional(),
  total_printed: z.number().int().min(1).max(500),
});
export type RecordLabelPrintLogInput = z.infer<
  typeof RecordLabelPrintLogInputSchema
>;

export const LabelEntityKindSchema = z.enum(["unit", "container"]);
export type LabelEntityKind = z.infer<typeof LabelEntityKindSchema>;

export const GetLabelPayloadsInputSchema = z.object({
  unit_ids: z.array(z.string()).max(500).nullable().optional(),
  batch_id: z.string().nullable().optional(),
  container_ids: z.array(z.string()).max(500).nullable().optional(),
});
export type GetLabelPayloadsInput = z.infer<typeof GetLabelPayloadsInputSchema>;

export const LabelPayloadItemSchema = z.object({
  kind: LabelEntityKindSchema,
  entity_id: z.string(),
  patrimony_tag: z.string(),
  model_name: z.string(),
  category_name: z.string().nullable().optional(),
  serial_number: z.string().nullable().optional(),
  company_name: z.string(),
  company_logo_url: z.string().nullable().optional(),
  qr_text: z.string(),
});
export type LabelPayloadItem = z.infer<typeof LabelPayloadItemSchema>;

export const LabelSettingsSchema = z.object({
  default_pattern: z.string().min(1).max(100),
  default_prefix: z.string().min(1).max(8),
  updated_at: z.string().nullable().optional(),
});
export type LabelSettings = z.infer<typeof LabelSettingsSchema>;

export const UpdateLabelSettingsInputSchema = z.object({
  expected_updated_at: z.string().nullable().optional(),
  default_pattern: z.string().min(1).max(100),
  default_prefix: z.string().min(1).max(8),
});
export type UpdateLabelSettingsInput = z.infer<
  typeof UpdateLabelSettingsInputSchema
>;

export const PreviewNextLabelCodeInputSchema = z.object({
  pattern: z.string().nullable().optional(),
  prefix: z.string().nullable().optional(),
  category_id: z.string().nullable().optional(),
  model_id: z.string().nullable().optional(),
  category_code_override: z.string().nullable().optional(),
  model_code_override: z.string().nullable().optional(),
});
export type PreviewNextLabelCodeInput = z.infer<
  typeof PreviewNextLabelCodeInputSchema
>;

export const PreviewNextLabelCodeResultSchema = z.object({
  counter_key: z.string(),
  resolved_pattern: z.string(),
  next_sequence: z.number().int().positive(),
  next_code: z.string(),
});
export type PreviewNextLabelCodeResult = z.infer<
  typeof PreviewNextLabelCodeResultSchema
>;
