import { invoke } from "@tauri-apps/api/core";
import type { InventoryRepository } from "./inventory-repository";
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

export class TauriInventoryRepository implements InventoryRepository {
  async listWarehouses(includeInactive?: boolean): Promise<Warehouse[]> {
    return invoke<Warehouse[]>("list_warehouses", {
      includeInactive: includeInactive ?? false,
    });
  }

  async getWarehouse(id: string): Promise<Warehouse> {
    return invoke<Warehouse>("get_warehouse", { id });
  }

  async createWarehouse(input: CreateWarehouseInput): Promise<Warehouse> {
    return invoke<Warehouse>("create_warehouse", { input });
  }

  async updateWarehouse(
    id: string,
    input: UpdateWarehouseInput,
  ): Promise<Warehouse> {
    return invoke<Warehouse>("update_warehouse", { id, input });
  }

  async setDefaultWarehouse(id: string): Promise<void> {
    return invoke<void>("set_default_warehouse", { id });
  }

  async deleteWarehouse(id: string): Promise<void> {
    return invoke<void>("delete_warehouse", { id });
  }

  async listEquipmentUnits(
    filter?: EquipmentUnitFilter,
  ): Promise<EquipmentUnitListPage> {
    return invoke<EquipmentUnitListPage>("list_equipment_units", {
      filter: filter ?? null,
    });
  }

  async getEquipmentUnit(id: string): Promise<EquipmentUnitDetails> {
    return invoke<EquipmentUnitDetails>("get_equipment_unit", { id });
  }

  async createEquipmentUnit(
    input: CreateEquipmentUnitInput,
  ): Promise<EquipmentUnit> {
    return invoke<EquipmentUnit>("create_equipment_unit", { input });
  }

  async updateEquipmentUnit(
    id: string,
    input: UpdateEquipmentUnitInput,
  ): Promise<EquipmentUnit> {
    return invoke<EquipmentUnit>("update_equipment_unit", { id, input });
  }

  async decommissionEquipmentUnit(
    id: string,
    input: DecommissionEquipmentUnitInput,
  ): Promise<EquipmentUnit> {
    return invoke<EquipmentUnit>("decommission_equipment_unit", { id, input });
  }

  async deleteEquipmentUnit(id: string): Promise<void> {
    return invoke<void>("delete_equipment_unit", { id });
  }

  async getStockBalance(
    warehouseId: string,
    equipmentModelId: string,
  ): Promise<StockBalance> {
    return invoke<StockBalance>("get_stock_balance", {
      warehouseId,
      equipmentModelId,
    });
  }

  async listStockBalances(
    equipmentModelId?: string,
    warehouseId?: string,
  ): Promise<StockBalance[]> {
    return invoke<StockBalance[]>("list_stock_balances", {
      equipmentModelId: equipmentModelId ?? null,
      warehouseId: warehouseId ?? null,
    });
  }

  async recordStockMovement(
    input: RecordStockMovementInput,
  ): Promise<StockMovement> {
    return invoke<StockMovement>("record_stock_movement", { input });
  }

  async listStockMovements(
    filter?: StockMovementFilter,
  ): Promise<StockMovement[]> {
    return invoke<StockMovement[]>("list_stock_movements", {
      filter: filter ?? null,
    });
  }

  // Unit Batches (Lotes de Tombamento)
  async previewBatchUnits(
    input: PreviewBatchUnitsInput,
  ): Promise<PreviewBatchResult> {
    return invoke<PreviewBatchResult>("preview_batch_units", { input });
  }

  async createUnitBatch(input: CreateUnitBatchInput): Promise<UnitBatch> {
    return invoke<UnitBatch>("create_unit_batch", { input });
  }

  async listUnitBatches(filter?: UnitBatchFilter): Promise<UnitBatchDetails[]> {
    return invoke<UnitBatchDetails[]>("list_unit_batches", {
      filter: filter ?? null,
    });
  }

  async getUnitBatch(id: string): Promise<UnitBatchDetails> {
    return invoke<UnitBatchDetails>("get_unit_batch", { id });
  }

  // Equipment Containers (Contêineres e Flight Cases)
  async createContainer(
    input: CreateEquipmentContainerInput,
  ): Promise<EquipmentContainer> {
    return invoke<EquipmentContainer>("create_container", { input });
  }

  async updateContainer(
    id: string,
    input: UpdateEquipmentContainerInput,
  ): Promise<EquipmentContainer> {
    return invoke<EquipmentContainer>("update_container", { id, input });
  }

  async deleteContainer(id: string): Promise<void> {
    return invoke<void>("delete_container", { id });
  }

  async listContainers(
    warehouseId?: string,
  ): Promise<EquipmentContainerWithCount[]> {
    return invoke<EquipmentContainerWithCount[]>("list_containers", {
      warehouseId: warehouseId ?? null,
    });
  }

  async getContainer(id: string): Promise<EquipmentContainer> {
    return invoke<EquipmentContainer>("get_container", { id });
  }

  async listContainerUnits(containerId: string): Promise<EquipmentUnit[]> {
    return invoke<EquipmentUnit[]>("list_container_units", { containerId });
  }

  async transferContainer(
    input: TransferContainerInput,
  ): Promise<EquipmentContainer> {
    return invoke<EquipmentContainer>("transfer_container", { input });
  }

  async assignUnitToContainer(
    input: AssignUnitToContainerInput,
  ): Promise<void> {
    return invoke<void>("assign_unit_to_container", { input });
  }

  // Label Templates & Printing (Modelos e Impressão de Etiquetas)
  async createLabelTemplate(
    input: CreateLabelTemplateInput,
  ): Promise<LabelTemplate> {
    return invoke<LabelTemplate>("create_label_template", { input });
  }

  async updateLabelTemplate(
    id: string,
    input: UpdateLabelTemplateInput,
  ): Promise<LabelTemplate> {
    return invoke<LabelTemplate>("update_label_template", { id, input });
  }

  async deleteLabelTemplate(id: string): Promise<void> {
    return invoke<void>("delete_label_template", { id });
  }

  async listLabelTemplates(): Promise<LabelTemplate[]> {
    return invoke<LabelTemplate[]>("list_label_templates");
  }

  async getDefaultLabelTemplate(): Promise<LabelTemplate | null> {
    return invoke<LabelTemplate | null>("get_default_label_template");
  }

  async recordLabelPrintLog(
    input: RecordLabelPrintLogInput,
  ): Promise<LabelPrintLog> {
    return invoke<LabelPrintLog>("record_label_print_log", { input });
  }

  async listLabelPrintLogs(limit?: number): Promise<LabelPrintLog[]> {
    return invoke<LabelPrintLog[]>("list_label_print_logs", {
      limit: limit ?? null,
    });
  }

  async generateQrCodeSvg(payload: string): Promise<string> {
    return invoke<string>("generate_qr_code_svg", { payload });
  }

  async getLabelPayloads(
    input: GetLabelPayloadsInput,
  ): Promise<LabelPayloadItem[]> {
    return invoke<LabelPayloadItem[]>("get_label_payloads", { input });
  }

  async getLabelSettings(): Promise<LabelSettings> {
    return invoke<LabelSettings>("get_label_settings");
  }

  async updateLabelSettings(
    input: UpdateLabelSettingsInput,
  ): Promise<LabelSettings> {
    return invoke<LabelSettings>("update_label_settings", { input });
  }

  async previewNextLabelCode(
    input: PreviewNextLabelCodeInput,
  ): Promise<PreviewNextLabelCodeResult> {
    return invoke<PreviewNextLabelCodeResult>("preview_next_label_code", {
      input,
    });
  }
}
