import type {
  Warehouse,
  CreateWarehouseInput,
  UpdateWarehouseInput,
  EquipmentUnit,
  EquipmentUnitDetails,
  EquipmentUnitListPage,
  CreateEquipmentUnitInput,
  UpdateEquipmentUnitInput,
  DecommissionEquipmentUnitInput,
  EquipmentUnitFilter,
  StockBalance,
  StockMovement,
  RecordStockMovementInput,
  StockMovementFilter,
  UnitBatch,
  UnitBatchDetails,
  CreateUnitBatchInput,
  UnitBatchFilter,
  PreviewBatchUnitsInput,
  PreviewBatchResult,
  EquipmentContainer,
  EquipmentContainerWithCount,
  CreateEquipmentContainerInput,
  UpdateEquipmentContainerInput,
  TransferContainerInput,
  AssignUnitToContainerInput,
  LabelTemplate,
  CreateLabelTemplateInput,
  UpdateLabelTemplateInput,
  LabelPrintLog,
  RecordLabelPrintLogInput,
  GetLabelPayloadsInput,
  LabelPayloadItem,
  LabelSettings,
  UpdateLabelSettingsInput,
  PreviewNextLabelCodeInput,
  PreviewNextLabelCodeResult,
} from "./schemas/inventory";

export interface InventoryRepository {
  // Warehouses (Depósitos)
  listWarehouses(includeInactive?: boolean): Promise<Warehouse[]>;
  getWarehouse(id: string): Promise<Warehouse>;
  createWarehouse(input: CreateWarehouseInput): Promise<Warehouse>;
  updateWarehouse(id: string, input: UpdateWarehouseInput): Promise<Warehouse>;
  setDefaultWarehouse(id: string): Promise<void>;
  deleteWarehouse(id: string): Promise<void>;

  // Equipment Units (Unidades Físicas)
  listEquipmentUnits(
    filter?: EquipmentUnitFilter,
  ): Promise<EquipmentUnitListPage>;
  getEquipmentUnit(id: string): Promise<EquipmentUnitDetails>;
  createEquipmentUnit(input: CreateEquipmentUnitInput): Promise<EquipmentUnit>;
  updateEquipmentUnit(
    id: string,
    input: UpdateEquipmentUnitInput,
  ): Promise<EquipmentUnit>;
  decommissionEquipmentUnit(
    id: string,
    input: DecommissionEquipmentUnitInput,
  ): Promise<EquipmentUnit>;
  deleteEquipmentUnit(id: string): Promise<void>;

  // Stock & Balances (Estoque e Saldos)
  getStockBalance(
    warehouseId: string,
    equipmentModelId: string,
  ): Promise<StockBalance>;
  listStockBalances(
    equipmentModelId?: string,
    warehouseId?: string,
  ): Promise<StockBalance[]>;
  recordStockMovement(input: RecordStockMovementInput): Promise<StockMovement>;
  listStockMovements(filter?: StockMovementFilter): Promise<StockMovement[]>;

  // Unit Batches (Lotes de Tombamento)
  previewBatchUnits(input: PreviewBatchUnitsInput): Promise<PreviewBatchResult>;
  createUnitBatch(input: CreateUnitBatchInput): Promise<UnitBatch>;
  listUnitBatches(filter?: UnitBatchFilter): Promise<UnitBatchDetails[]>;
  getUnitBatch(id: string): Promise<UnitBatchDetails>;

  // Equipment Containers (Contêineres e Flight Cases)
  createContainer(
    input: CreateEquipmentContainerInput,
  ): Promise<EquipmentContainer>;
  updateContainer(
    id: string,
    input: UpdateEquipmentContainerInput,
  ): Promise<EquipmentContainer>;
  deleteContainer(id: string): Promise<void>;
  listContainers(warehouseId?: string): Promise<EquipmentContainerWithCount[]>;
  getContainer(id: string): Promise<EquipmentContainer>;
  listContainerUnits(containerId: string): Promise<EquipmentUnit[]>;
  transferContainer(input: TransferContainerInput): Promise<EquipmentContainer>;
  assignUnitToContainer(input: AssignUnitToContainerInput): Promise<void>;

  // Label Templates & Printing (Modelos e Impressão de Etiquetas)
  createLabelTemplate(input: CreateLabelTemplateInput): Promise<LabelTemplate>;
  updateLabelTemplate(
    id: string,
    input: UpdateLabelTemplateInput,
  ): Promise<LabelTemplate>;
  deleteLabelTemplate(id: string): Promise<void>;
  listLabelTemplates(): Promise<LabelTemplate[]>;
  getDefaultLabelTemplate(): Promise<LabelTemplate | null>;
  recordLabelPrintLog(input: RecordLabelPrintLogInput): Promise<LabelPrintLog>;
  listLabelPrintLogs(limit?: number): Promise<LabelPrintLog[]>;
  generateQrCodeSvg(payload: string): Promise<string>;
  getLabelPayloads(input: GetLabelPayloadsInput): Promise<LabelPayloadItem[]>;
  getLabelSettings(): Promise<LabelSettings>;
  updateLabelSettings(input: UpdateLabelSettingsInput): Promise<LabelSettings>;
  previewNextLabelCode(
    input: PreviewNextLabelCodeInput,
  ): Promise<PreviewNextLabelCodeResult>;
}
