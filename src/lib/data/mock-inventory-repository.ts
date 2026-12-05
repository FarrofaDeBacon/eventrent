import type { CatalogRepository } from "./catalog-repository";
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

export class MockInventoryRepository implements InventoryRepository {
  private readonly catalogProvider?: () => CatalogRepository;

  constructor(catalogProvider?: () => CatalogRepository) {
    this.catalogProvider = catalogProvider;
  }

  public warehouses: Warehouse[] = [
    {
      id: "wh_mock_01",
      tenant_id: "tenant_default",
      name: "Depósito principal",
      code: "PRINCIPAL",
      description: "Depósito central de equipamentos",
      address_line1: "Av. Industrial, 1000",
      address_line2: null,
      city: "São Paulo",
      state: "SP",
      postal_code: "01000-000",
      is_default: true,
      active: true,
      created_at: "2026-11-20T10:00:00Z",
      updated_at: "2026-11-20T10:00:00Z",
      deleted_at: null,
      created_by: "usr_mock",
    },
  ];

  public units: EquipmentUnit[] = [];
  public balances: StockBalance[] = [];
  public movements: StockMovement[] = [];
  public labelSettings: LabelSettings = {
    default_pattern: "{PREFIXO}{SEQ:6}",
    default_prefix: "EQ",
    updated_at: null,
  };
  public counters = new Map<string, number>();

  private patrimonySeq = 1;

  async listWarehouses(includeInactive?: boolean): Promise<Warehouse[]> {
    if (includeInactive) {
      return [...this.warehouses.filter((w) => !w.deleted_at)];
    }
    return [...this.warehouses.filter((w) => w.active && !w.deleted_at)];
  }

  async getWarehouse(id: string): Promise<Warehouse> {
    const wh = this.warehouses.find((w) => w.id === id && !w.deleted_at);
    if (!wh) throw new Error(`Depósito '${id}' não encontrado.`);
    return { ...wh };
  }

  async createWarehouse(input: CreateWarehouseInput): Promise<Warehouse> {
    const now = new Date().toISOString();
    if (input.is_default) {
      for (const w of this.warehouses) {
        w.is_default = false;
      }
    }
    const wh: Warehouse = {
      id: `wh_${Date.now()}_${Math.random().toString(36).substring(2, 7)}`,
      tenant_id: "tenant_default",
      name: input.name,
      code: input.code.toUpperCase(),
      description: input.description ?? null,
      address_line1: input.address_line1 ?? null,
      address_line2: input.address_line2 ?? null,
      city: input.city ?? null,
      state: input.state ?? null,
      postal_code: input.postal_code ?? null,
      is_default: input.is_default ?? false,
      active: true,
      created_at: now,
      updated_at: now,
      deleted_at: null,
      created_by: "usr_mock",
    };
    this.warehouses.push(wh);
    return { ...wh };
  }

  async updateWarehouse(
    id: string,
    input: UpdateWarehouseInput,
  ): Promise<Warehouse> {
    const idx = this.warehouses.findIndex((w) => w.id === id && !w.deleted_at);
    if (idx === -1) throw new Error(`Depósito '${id}' não encontrado.`);
    const wh = this.warehouses[idx];
    wh.name = input.name;
    wh.code = input.code.toUpperCase();
    wh.description = input.description ?? null;
    wh.address_line1 = input.address_line1 ?? null;
    wh.address_line2 = input.address_line2 ?? null;
    wh.city = input.city ?? null;
    wh.state = input.state ?? null;
    wh.postal_code = input.postal_code ?? null;
    if (input.active !== undefined) wh.active = input.active;
    wh.updated_at = new Date().toISOString();
    return { ...wh };
  }

  async setDefaultWarehouse(id: string): Promise<void> {
    const wh = this.warehouses.find((w) => w.id === id && !w.deleted_at);
    if (!wh) throw new Error(`Depósito '${id}' não encontrado.`);
    for (const w of this.warehouses) {
      w.is_default = w.id === id;
    }
  }

  async deleteWarehouse(id: string): Promise<void> {
    const idx = this.warehouses.findIndex((w) => w.id === id && !w.deleted_at);
    if (idx === -1) throw new Error(`Depósito '${id}' não encontrado.`);
    this.warehouses[idx].deleted_at = new Date().toISOString();
    this.warehouses[idx].active = false;
  }

  async listEquipmentUnits(
    filter?: EquipmentUnitFilter,
  ): Promise<EquipmentUnitListPage> {
    let list = this.units.filter((u) => !u.deleted_at);
    if (filter?.equipment_model_id) {
      list = list.filter(
        (u) => u.equipment_model_id === filter.equipment_model_id,
      );
    }
    if (filter?.warehouse_id) {
      list = list.filter((u) => u.warehouse_id === filter.warehouse_id);
    }
    if (filter?.status) {
      list = list.filter((u) => u.status === filter.status);
    }
    if (filter?.active_only) {
      list = list.filter((u) => u.active);
    }
    if (filter?.batch_id) {
      list = list.filter((u) => u.batch_id === filter.batch_id);
    }
    if (filter?.container_id) {
      list = list.filter((u) => u.container_id === filter.container_id);
    }
    if (filter?.search) {
      const q = filter.search.toLowerCase();
      list = list.filter(
        (u) =>
          u.patrimony_tag.toLowerCase().includes(q) ||
          (u.serial_number && u.serial_number.toLowerCase().includes(q)),
      );
    }

    const items: EquipmentUnitDetails[] = list.map((unit) => ({
      unit: { ...unit },
      model_name: "Modelo Mock",
      warehouse_name:
        this.warehouses.find((w) => w.id === unit.warehouse_id)?.name ??
        "Depósito Mock",
      model_thumbnail_url: null,
    }));

    return {
      items,
      next_cursor: null,
      has_more: false,
    };
  }

  async getEquipmentUnit(id: string): Promise<EquipmentUnitDetails> {
    const unit = this.units.find((u) => u.id === id && !u.deleted_at);
    if (!unit) throw new Error(`Unidade '${id}' não encontrada.`);
    return {
      unit: { ...unit },
      model_name: "Modelo Mock",
      warehouse_name:
        this.warehouses.find((w) => w.id === unit.warehouse_id)?.name ??
        "Depósito Mock",
      model_thumbnail_url: null,
    };
  }

  async createEquipmentUnit(
    input: CreateEquipmentUnitInput,
  ): Promise<EquipmentUnit> {
    const now = new Date().toISOString();
    const tagNum = this.patrimonySeq++;
    const patrimony_tag = `EQ${String(tagNum).padStart(6, "0")}`;
    const whId = input.warehouse_id ?? this.warehouses[0].id;

    const unit: EquipmentUnit = {
      id: `unit_${Date.now()}_${Math.random().toString(36).substring(2, 7)}`,
      tenant_id: "tenant_default",
      equipment_model_id: input.equipment_model_id,
      warehouse_id: whId,
      patrimony_tag,
      serial_number: input.serial_number ?? null,
      status: "available",
      physical_condition: input.physical_condition ?? "good",
      notes: input.notes ?? null,
      acquisition_date: input.acquisition_date ?? null,
      warranty_expires_at: input.warranty_expires_at ?? null,
      acquisition_cost_cents: input.acquisition_cost_cents ?? null,
      supplier_id: input.supplier_id ?? null,
      invoice_number: input.invoice_number ?? null,
      origin: input.origin ?? "own",
      return_by: input.return_by ?? null,
      usage_hours: input.usage_hours ?? 0,
      location_note: input.location_note ?? null,
      active: true,
      created_at: now,
      updated_at: now,
      deleted_at: null,
      created_by: "usr_mock",
    };
    this.units.push(unit);

    const mov: StockMovement = {
      id: `mov_${Date.now()}_${Math.random().toString(36).substring(2, 7)}`,
      tenant_id: "tenant_default",
      equipment_model_id: unit.equipment_model_id,
      equipment_unit_id: unit.id,
      from_warehouse_id: null,
      to_warehouse_id: whId,
      movement_type: "purchase_in",
      quantity: 1,
      reason: `Tombamento patrimonial ${patrimony_tag}`,
      reference_id: null,
      performed_by_user_id: "usr_mock",
      created_at: now,
    };
    this.movements.push(mov);

    let toBal = this.balances.find(
      (b) =>
        b.warehouse_id === whId &&
        b.equipment_model_id === unit.equipment_model_id,
    );
    if (!toBal) {
      toBal = {
        id: `sb_${Date.now()}_${Math.random()}`,
        tenant_id: "tenant_default",
        warehouse_id: whId,
        equipment_model_id: unit.equipment_model_id,
        quantity_on_hand: 0,
        quantity_maintenance: 0,
        min_quantity: 0,
        updated_at: now,
      };
      this.balances.push(toBal);
    }
    toBal.quantity_on_hand += 1;
    toBal.updated_at = now;

    return { ...unit };
  }

  async updateEquipmentUnit(
    id: string,
    input: UpdateEquipmentUnitInput,
  ): Promise<EquipmentUnit> {
    const unit = this.units.find((u) => u.id === id && !u.deleted_at);
    if (!unit) throw new Error(`Unidade '${id}' não encontrada.`);

    if (input.warehouse_id !== undefined && input.warehouse_id !== null) {
      unit.warehouse_id = input.warehouse_id;
    }
    if (input.serial_number !== undefined)
      unit.serial_number = input.serial_number;
    if (input.status !== undefined) unit.status = input.status;
    if (input.physical_condition !== undefined)
      unit.physical_condition = input.physical_condition;
    if (input.notes !== undefined) unit.notes = input.notes;
    if (input.acquisition_date !== undefined)
      unit.acquisition_date = input.acquisition_date;
    if (input.warranty_expires_at !== undefined)
      unit.warranty_expires_at = input.warranty_expires_at;
    if (input.acquisition_cost_cents !== undefined)
      unit.acquisition_cost_cents = input.acquisition_cost_cents;
    if (input.supplier_id !== undefined) unit.supplier_id = input.supplier_id;
    if (input.invoice_number !== undefined)
      unit.invoice_number = input.invoice_number;
    if (input.origin !== undefined) unit.origin = input.origin;
    if (input.return_by !== undefined) unit.return_by = input.return_by;
    if (input.usage_hours !== undefined) unit.usage_hours = input.usage_hours;
    if (input.location_note !== undefined)
      unit.location_note = input.location_note;
    if (input.active !== undefined) unit.active = input.active;
    unit.updated_at = new Date().toISOString();

    return { ...unit };
  }

  async decommissionEquipmentUnit(
    id: string,
    input: DecommissionEquipmentUnitInput,
  ): Promise<EquipmentUnit> {
    const unit = this.units.find((u) => u.id === id && !u.deleted_at);
    if (!unit) throw new Error(`Unidade '${id}' não encontrada.`);
    if (
      input.expected_updated_at &&
      unit.updated_at !== input.expected_updated_at
    ) {
      throw new Error("Conflito de versão ao baixar unidade.");
    }
    unit.status = "decommissioned";
    unit.active = false;
    unit.notes = input.reason;
    unit.updated_at = new Date().toISOString();
    return { ...unit };
  }

  async deleteEquipmentUnit(id: string): Promise<void> {
    const unit = this.units.find((u) => u.id === id && !u.deleted_at);
    if (!unit) throw new Error(`Unidade '${id}' não encontrada.`);
    unit.deleted_at = new Date().toISOString();
    unit.active = false;
  }

  async getStockBalance(
    warehouseId: string,
    equipmentModelId: string,
  ): Promise<StockBalance> {
    let bal = this.balances.find(
      (b) =>
        b.warehouse_id === warehouseId &&
        b.equipment_model_id === equipmentModelId,
    );
    if (!bal) {
      bal = {
        id: `sb_${Date.now()}`,
        tenant_id: "tenant_default",
        warehouse_id: warehouseId,
        equipment_model_id: equipmentModelId,
        quantity_on_hand: 0,
        quantity_maintenance: 0,
        min_quantity: 0,
        updated_at: new Date().toISOString(),
      };
      this.balances.push(bal);
    }
    return { ...bal };
  }

  async listStockBalances(
    equipmentModelId?: string,
    warehouseId?: string,
  ): Promise<StockBalance[]> {
    let list = this.balances;
    if (equipmentModelId) {
      list = list.filter((b) => b.equipment_model_id === equipmentModelId);
    }
    if (warehouseId) {
      list = list.filter((b) => b.warehouse_id === warehouseId);
    }
    return list.map((b) => ({ ...b }));
  }

  async recordStockMovement(
    input: RecordStockMovementInput,
  ): Promise<StockMovement> {
    const now = new Date().toISOString();
    const mov: StockMovement = {
      id: `mov_${Date.now()}_${Math.random().toString(36).substring(2, 7)}`,
      tenant_id: "tenant_default",
      equipment_model_id: input.equipment_model_id,
      equipment_unit_id: null,
      from_warehouse_id: input.from_warehouse_id ?? null,
      to_warehouse_id: input.to_warehouse_id ?? null,
      movement_type: input.movement_type,
      quantity: input.quantity,
      reason: input.reason,
      reference_id: input.reference_id ?? null,
      performed_by_user_id: "usr_mock",
      created_at: now,
    };
    this.movements.push(mov);

    if (input.from_warehouse_id) {
      let fromBal = this.balances.find(
        (b) =>
          b.warehouse_id === input.from_warehouse_id &&
          b.equipment_model_id === input.equipment_model_id,
      );
      if (!fromBal) {
        fromBal = {
          id: `sb_${Date.now()}_${Math.random()}`,
          tenant_id: "tenant_default",
          warehouse_id: input.from_warehouse_id,
          equipment_model_id: input.equipment_model_id,
          quantity_on_hand: 0,
          quantity_maintenance: 0,
          min_quantity: 0,
          updated_at: now,
        };
        this.balances.push(fromBal);
      }
      fromBal.quantity_on_hand = Math.max(
        0,
        fromBal.quantity_on_hand - input.quantity,
      );
      fromBal.updated_at = now;
    }
    if (input.to_warehouse_id) {
      let toBal = this.balances.find(
        (b) =>
          b.warehouse_id === input.to_warehouse_id &&
          b.equipment_model_id === input.equipment_model_id,
      );
      if (!toBal) {
        toBal = {
          id: `sb_${Date.now()}_${Math.random()}`,
          tenant_id: "tenant_default",
          warehouse_id: input.to_warehouse_id,
          equipment_model_id: input.equipment_model_id,
          quantity_on_hand: 0,
          quantity_maintenance: 0,
          min_quantity: 0,
          updated_at: now,
        };
        this.balances.push(toBal);
      }
      toBal.quantity_on_hand += input.quantity;
      toBal.updated_at = now;
    }

    return { ...mov };
  }

  async listStockMovements(
    filter?: StockMovementFilter,
  ): Promise<StockMovement[]> {
    let list = this.movements;
    if (filter?.equipment_model_id) {
      list = list.filter(
        (m) => m.equipment_model_id === filter.equipment_model_id,
      );
    }
    if (filter?.equipment_unit_id) {
      list = list.filter(
        (m) => m.equipment_unit_id === filter.equipment_unit_id,
      );
    }
    if (filter?.warehouse_id) {
      list = list.filter(
        (m) =>
          m.from_warehouse_id === filter.warehouse_id ||
          m.to_warehouse_id === filter.warehouse_id,
      );
    }
    if (filter?.movement_type) {
      list = list.filter((m) => m.movement_type === filter.movement_type);
    }
    return list.map((m) => ({ ...m }));
  }

  // Unit Batches (Lotes de Tombamento)
  public batches: UnitBatch[] = [];

  private async resolveMockScheme(opts: {
    patternOverride?: string | null;
    prefixOverride?: string | null;
    categoryId?: string | null;
    modelId?: string | null;
    categoryCodeOverride?: string | null;
    modelCodeOverride?: string | null;
  }): Promise<{
    pattern: string;
    counterKey: string;
    render: (seq: number) => string;
  }> {
    let modelPattern: string | null = null;
    let modelCode: string | null = null;
    let catId = opts.categoryId?.trim() || null;

    const catalogRepo = this.catalogProvider?.();
    if (catalogRepo && opts.modelId) {
      try {
        const mRes = await catalogRepo.getEquipmentModel(opts.modelId);
        modelPattern = mRes.model.label_pattern?.trim() || null;
        modelCode = mRes.model.label_code?.trim().toUpperCase() || null;
        if (!catId) catId = mRes.model.category_id;
      } catch {
        // ignore
      }
    }

    let catPattern: string | null = null;
    let catCode: string | null = null;
    if (catalogRepo && catId) {
      try {
        const tree = await catalogRepo.listCategoriesTree(true);
        const byId = new Map(tree.map((t) => [t.category.id, t.category]));
        let cursor: string | null = catId;
        const visited = new Set<string>();
        while (cursor && !visited.has(cursor)) {
          visited.add(cursor);
          const node = byId.get(cursor);
          if (!node) break;
          if (!catPattern && node.label_pattern?.trim()) {
            catPattern = node.label_pattern.trim();
          }
          if (!catCode && node.label_code?.trim()) {
            catCode = node.label_code.trim().toUpperCase();
          }
          if (catPattern && catCode) break;
          cursor = node.parent_id;
        }
      } catch {
        // ignore
      }
    }

    const raw = (
      opts.patternOverride?.trim() ||
      modelPattern ||
      catPattern ||
      this.labelSettings.default_pattern
    ).trim();

    const match = raw.match(/\{SEQ:(\d+)\}/);
    if (!match) {
      throw new Error(
        "Padrão de etiqueta deve conter exatamente um marcador de sequência {SEQ:N}.",
      );
    }
    const width = Number(match[1]);
    if (width < 1 || width > 12) {
      throw new Error("Largura da sequência deve estar entre 1 e 12.");
    }

    const prefix = (
      opts.prefixOverride?.trim() || this.labelSettings.default_prefix
    ).toUpperCase();
    const resolvedCatCode =
      opts.categoryCodeOverride?.trim().toUpperCase() || catCode;
    const resolvedModCode =
      opts.modelCodeOverride?.trim().toUpperCase() || modelCode;

    if (
      (raw.includes("{CAT}") || raw.includes("{CATEGORIA}")) &&
      !resolvedCatCode
    ) {
      throw new Error(
        "O padrão de etiqueta usa {CAT}, mas não há código curto (label_code) definido na categoria.",
      );
    }
    if (
      (raw.includes("{MODELO}") || raw.includes("{MODEL}")) &&
      !resolvedModCode
    ) {
      throw new Error(
        "O padrão de etiqueta usa {MODELO}, mas não há código curto (label_code) definido no modelo.",
      );
    }

    const year = String(new Date().getFullYear());
    const replaced = raw
      .replaceAll("{PREFIXO}", prefix)
      .replaceAll("{PREFIX}", prefix)
      .replaceAll("{CAT}", resolvedCatCode ?? "")
      .replaceAll("{CATEGORIA}", resolvedCatCode ?? "")
      .replaceAll("{MODELO}", resolvedModCode ?? "")
      .replaceAll("{MODEL}", resolvedModCode ?? "")
      .replaceAll("{ANO}", year)
      .replaceAll("{YYYY}", year)
      .replaceAll("{YY}", year.slice(-2));

    const counterKey =
      replaced
        .replace(/\{SEQ:\d+\}/, "")
        .replace(/^[-_./\s]+|[-_./\s]+$/g, "")
        .toUpperCase() || "GLOBAL";

    return {
      pattern: raw,
      counterKey,
      render: (seq: number) =>
        replaced.replace(/\{SEQ:\d+\}/, String(seq).padStart(width, "0")),
    };
  }

  async previewBatchUnits(
    input: PreviewBatchUnitsInput,
  ): Promise<PreviewBatchResult> {
    const { pattern, counterKey, render } = await this.resolveMockScheme({
      patternOverride: input.custom_label_pattern,
      modelId: input.equipment_model_id,
    });
    const currentSeq = this.counters.get(counterKey) ?? 0;
    const tags = Array.from({ length: input.quantity }, (_, i) => ({
      sequence_number: currentSeq + i + 1,
      patrimony_tag: render(currentSeq + i + 1),
    }));

    let container_preview: PreviewBatchResult["container_preview"] = null;
    if (input.units_per_case && input.units_per_case >= 1) {
      const upc = input.units_per_case;
      const casesCount = Math.ceil(input.quantity / upc);
      const caseStart = this.containerSeq;
      const caseEnd = caseStart + casesCount - 1;
      const firstCode = `CASE-${String(caseStart).padStart(4, "0")}`;
      const lastCode = `CASE-${String(caseEnd).padStart(4, "0")}`;
      const firstTag = tags[0]?.patrimony_tag ?? "";
      const lastTag = tags[tags.length - 1]?.patrimony_tag ?? "";
      const unitRange =
        firstTag === lastTag ? firstTag : `${firstTag} a ${lastTag}`;
      const caseRange =
        firstCode === lastCode ? firstCode : `${firstCode} a ${lastCode}`;
      container_preview = {
        cases_count: casesCount,
        units_per_case: upc,
        first_code: firstCode,
        last_code: lastCode,
        summary: `${unitRange} em ${caseRange}`,
      };
    }

    return {
      counter_key: counterKey,
      current_seq: currentSeq,
      resolved_pattern: pattern,
      tags,
      container_preview,
    };
  }

  private containerSeq = 1;

  async createUnitBatch(input: CreateUnitBatchInput): Promise<UnitBatch> {
    const existing = this.batches.find(
      (b) => b.request_id === input.request_id,
    );
    if (existing) {
      return { ...existing };
    }

    const totalCost =
      input.total_cost_cents ??
      (input.cost_price_cents !== null && input.cost_price_cents !== undefined
        ? input.cost_price_cents * input.quantity
        : null);
    const baseCost =
      totalCost !== null ? Math.floor(totalCost / input.quantity) : null;
    const rem = totalCost !== null ? totalCost % input.quantity : 0;

    const { pattern, counterKey, render } = await this.resolveMockScheme({
      patternOverride: input.custom_label_pattern,
      modelId: input.equipment_model_id,
    });
    const currentSeq = this.counters.get(counterKey) ?? 0;
    this.counters.set(counterKey, currentSeq + input.quantity);

    const now = new Date().toISOString();
    const batchId = `batch_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
    const unitContainerAssignments: Array<string | null> = Array.from(
      { length: input.quantity },
      () => input.container_id ?? null,
    );
    const createdContainerIds: string[] = [];

    if (input.distribute_into_cases) {
      const dist = input.distribute_into_cases;
      if (
        dist.existing_container_ids &&
        dist.existing_container_ids.length > 0
      ) {
        let idx = 0;
        for (const cid of dist.existing_container_ids) {
          if (idx >= input.quantity) break;
          const cont = this.containers.find(
            (c) => c.id === cid && !c.deleted_at,
          );
          if (!cont) continue;
          const occupied = this.units.filter(
            (u) => !u.deleted_at && u.container_id === cid,
          ).length;
          const free = Math.max(0, cont.capacity - occupied);
          const toPlace = Math.min(free, input.quantity - idx);
          for (let k = 0; k < toPlace; k++) {
            unitContainerAssignments[idx + k] = cid;
          }
          idx += toPlace;
          if (toPlace > 0) createdContainerIds.push(cid);
        }
        if (idx < input.quantity) {
          throw new Error(
            "Capacidade livre insuficiente nos contêineres selecionados.",
          );
        }
      } else if (dist.units_per_case && dist.units_per_case >= 1) {
        const upc = dist.units_per_case;
        const casesCount = Math.ceil(input.quantity / upc);
        const prefixName = dist.name_prefix?.trim() || "Case Lote";
        for (let cIdx = 0; cIdx < casesCount; cIdx++) {
          const code = `CASE-${String(this.containerSeq++).padStart(4, "0")}`;
          const cont: EquipmentContainer = {
            id: `cont_${Date.now()}_${cIdx}_${Math.random().toString(36).slice(2, 5)}`,
            tenant_id: "tenant_default",
            code,
            name: `${prefixName} #${cIdx + 1}`,
            container_type: dist.container_type ?? "flight_case",
            status: "active",
            capacity: upc,
            current_warehouse_id: input.warehouse_id,
            notes: `Criado automaticamente no lote ${batchId}`,
            created_at: now,
            updated_at: now,
            deleted_at: null,
            created_by: "usr_mock",
          };
          this.containers.push(cont);
          createdContainerIds.push(cont.id);
        }
        for (let i = 0; i < input.quantity; i++) {
          unitContainerAssignments[i] =
            createdContainerIds[Math.floor(i / upc)];
        }
      }
    }

    const batch: UnitBatch = {
      id: batchId,
      tenant_id: "tenant_default",
      request_id: input.request_id,
      equipment_model_id: input.equipment_model_id,
      supplier_id: input.supplier_id ?? null,
      invoice_number: input.invoice_number ?? null,
      acquisition_date: input.acquisition_date ?? null,
      warranty_expires_at: input.warranty_expires_at ?? null,
      total_cost_cents: totalCost,
      cost_price_cents: baseCost,
      quantity: input.quantity,
      prefix_applied: pattern,
      notes: input.notes ?? null,
      created_at: now,
      created_by: "usr_mock",
      created_container_ids: createdContainerIds,
    };
    this.batches.push(batch);

    // Criar as unidades correspondentes no mock para consistência
    for (let i = 0; i < input.quantity; i++) {
      const seq = currentSeq + i + 1;
      const tag = render(seq);
      const serial = input.serial_numbers?.[i] ?? null;
      const unitCost =
        baseCost !== null ? (i < rem ? baseCost + 1 : baseCost) : null;
      this.units.push({
        id: `unit_${Date.now()}_${i}_${Math.random().toString(36).slice(2, 5)}`,
        tenant_id: "tenant_default",
        equipment_model_id: input.equipment_model_id,
        warehouse_id: input.warehouse_id,
        patrimony_tag: tag,
        serial_number: serial,
        status: "available",
        physical_condition: "new",
        notes: null,
        acquisition_date: input.acquisition_date ?? null,
        warranty_expires_at: input.warranty_expires_at ?? null,
        acquisition_cost_cents: unitCost,
        supplier_id: input.supplier_id ?? null,
        invoice_number: input.invoice_number ?? null,
        origin: "own",
        return_by: null,
        usage_hours: 0,
        location_note: null,
        batch_id: batch.id,
        container_id: unitContainerAssignments[i],
        active: true,
        created_at: now,
        updated_at: now,
        deleted_at: null,
        created_by: "usr_mock",
      });
    }

    return { ...batch };
  }

  async listUnitBatches(filter?: UnitBatchFilter): Promise<UnitBatchDetails[]> {
    let list = this.batches;
    if (filter?.equipment_model_id) {
      list = list.filter(
        (b) => b.equipment_model_id === filter.equipment_model_id,
      );
    }
    return list.map((batch) => ({
      batch: { ...batch },
      model_name: "Modelo Mock",
      supplier_name: null,
      first_tag: "EQ000001",
      last_tag: `EQ${String(batch.quantity).padStart(6, "0")}`,
    }));
  }

  async getUnitBatch(id: string): Promise<UnitBatchDetails> {
    const batch = this.batches.find((b) => b.id === id);
    if (!batch) throw new Error("Lote não encontrado");
    return {
      batch: { ...batch },
      model_name: "Modelo Mock",
      supplier_name: null,
      first_tag: "EQ000001",
      last_tag: `EQ${String(batch.quantity).padStart(6, "0")}`,
    };
  }

  // Equipment Containers (Contêineres e Flight Cases)
  public containers: EquipmentContainer[] = [
    {
      id: "cont_mock_01",
      tenant_id: "tenant_default",
      code: "FC-001",
      name: "Flight Case Padrão",
      container_type: "flight_case",
      status: "active",
      capacity: 10,
      current_warehouse_id: "wh_mock_01",
      notes: "Mock container",
      created_at: "2026-11-20T10:00:00Z",
      updated_at: "2026-11-20T10:00:00Z",
      deleted_at: null,
      created_by: "usr_mock",
    },
  ];

  async createContainer(
    input: CreateEquipmentContainerInput,
  ): Promise<EquipmentContainer> {
    const rawCode = input.code?.trim();
    const code = rawCode
      ? rawCode.toUpperCase()
      : `CASE-${String(this.containerSeq++).padStart(4, "0")}`;
    const container: EquipmentContainer = {
      id: `cont_${Date.now()}`,
      tenant_id: "tenant_default",
      code,
      name: input.name,
      container_type: input.container_type,
      status: "active",
      capacity: input.capacity ?? 1,
      current_warehouse_id: input.current_warehouse_id,
      notes: input.notes ?? null,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
      deleted_at: null,
      created_by: "usr_mock",
    };
    this.containers.push(container);
    return { ...container };
  }

  async updateContainer(
    id: string,
    input: UpdateEquipmentContainerInput,
  ): Promise<EquipmentContainer> {
    const c = this.containers.find((item) => item.id === id);
    if (!c) throw new Error("Contêiner não encontrado");
    c.code = input.code;
    c.name = input.name;
    c.container_type = input.container_type;
    c.capacity = input.capacity ?? 0;
    c.current_warehouse_id = input.current_warehouse_id;
    c.notes = input.notes ?? null;
    c.updated_at = new Date().toISOString();
    return { ...c };
  }

  async deleteContainer(id: string): Promise<void> {
    const idx = this.containers.findIndex((c) => c.id === id);
    if (idx !== -1) {
      this.containers.splice(idx, 1);
    }
  }

  async listContainers(
    warehouseId?: string,
  ): Promise<EquipmentContainerWithCount[]> {
    let list = this.containers.filter(
      (c) => c.status === "active" && !c.deleted_at,
    );
    if (warehouseId) {
      list = list.filter((c) => c.current_warehouse_id === warehouseId);
    }
    return list.map((container) => ({
      container: { ...container },
      warehouse_name: "Depósito Principal",
      units_count: this.units.filter((u) => u.container_id === container.id)
        .length,
    }));
  }

  async getContainer(id: string): Promise<EquipmentContainer> {
    const c = this.containers.find((item) => item.id === id);
    if (!c) throw new Error("Contêiner não encontrado");
    return { ...c };
  }

  async listContainerUnits(containerId: string): Promise<EquipmentUnit[]> {
    return this.units.filter((u) => u.container_id === containerId);
  }

  async transferContainer(
    input: TransferContainerInput,
  ): Promise<EquipmentContainer> {
    const c = this.containers.find((item) => item.id === input.container_id);
    if (!c) throw new Error("Contêiner não encontrado");
    c.current_warehouse_id = input.destination_warehouse_id;
    c.updated_at = new Date().toISOString();
    for (const u of this.units) {
      if (u.container_id === c.id) {
        u.warehouse_id = input.destination_warehouse_id;
      }
    }
    return { ...c };
  }

  async assignUnitToContainer(
    input: AssignUnitToContainerInput,
  ): Promise<void> {
    const u = this.units.find((item) => item.id === input.unit_id);
    if (!u) throw new Error("Unidade não encontrada");
    u.container_id = input.container_id ?? null;
  }

  // Label Templates & Printing (Modelos e Impressão de Etiquetas)
  public templates: LabelTemplate[] = [
    {
      id: "tpl_mock_01",
      tenant_id: "tenant_default",
      name: "Padrão Rolo Térmico 50x30",
      description: "Etiqueta 50x30mm",
      media_type: "roll",
      width_mm: 50,
      height_mm: 30,
      columns: 1,
      rows: 1,
      horizontal_pitch_mm: null,
      vertical_pitch_mm: null,
      top_margin_mm: 0,
      left_margin_mm: 0,
      include_barcode: true,
      barcode_type: "code128",
      include_qr: true,
      include_logo: true,
      include_model_name: true,
      include_serial_number: true,
      layout_fields: [
        {
          field: "patrimony_tag",
          x_mm: 2,
          y_mm: 18,
          width_mm: 46,
          height_mm: 6,
          font_size_pt: 10,
          align: "center",
          bold: true,
        },
      ],
      is_default: true,
      active: true,
      created_at: "2026-11-20T10:00:00Z",
      updated_at: "2026-11-20T10:00:00Z",
      deleted_at: null,
    },
  ];

  public printLogs: LabelPrintLog[] = [];

  async createLabelTemplate(
    input: CreateLabelTemplateInput,
  ): Promise<LabelTemplate> {
    const tpl: LabelTemplate = {
      id: `tpl_${Date.now()}`,
      tenant_id: "tenant_default",
      name: input.name,
      description: input.description ?? null,
      media_type: input.media_type,
      width_mm: input.width_mm,
      height_mm: input.height_mm,
      columns: input.columns ?? 1,
      rows: input.rows ?? 1,
      horizontal_pitch_mm: input.horizontal_pitch_mm ?? null,
      vertical_pitch_mm: input.vertical_pitch_mm ?? null,
      top_margin_mm: input.top_margin_mm ?? 0,
      left_margin_mm: input.left_margin_mm ?? 0,
      include_barcode: input.include_barcode ?? true,
      barcode_type: input.barcode_type ?? "code128",
      include_qr: input.include_qr ?? true,
      include_logo: input.include_logo ?? true,
      include_model_name: input.include_model_name ?? true,
      include_serial_number: input.include_serial_number ?? true,
      layout_fields: input.layout_fields ?? [],
      is_default: input.is_default ?? false,
      active: true,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
      deleted_at: null,
    };
    this.templates.push(tpl);
    return { ...tpl };
  }

  async updateLabelTemplate(
    id: string,
    input: UpdateLabelTemplateInput,
  ): Promise<LabelTemplate> {
    const t = this.templates.find((item) => item.id === id);
    if (!t) throw new Error("Modelo não encontrado");
    t.name = input.name;
    t.description = input.description ?? null;
    t.media_type = input.media_type;
    t.width_mm = input.width_mm;
    t.height_mm = input.height_mm;
    t.columns = input.columns ?? 1;
    t.rows = input.rows ?? 1;
    t.horizontal_pitch_mm = input.horizontal_pitch_mm ?? null;
    t.vertical_pitch_mm = input.vertical_pitch_mm ?? null;
    t.top_margin_mm = input.top_margin_mm ?? 0;
    t.left_margin_mm = input.left_margin_mm ?? 0;
    t.include_barcode = input.include_barcode ?? true;
    t.barcode_type = input.barcode_type ?? "code128";
    t.include_qr = input.include_qr ?? true;
    t.include_logo = input.include_logo ?? true;
    t.include_model_name = input.include_model_name ?? true;
    t.include_serial_number = input.include_serial_number ?? true;
    t.layout_fields = input.layout_fields ?? t.layout_fields;
    if (input.is_default !== undefined) t.is_default = input.is_default;
    t.updated_at = new Date().toISOString();
    return { ...t };
  }

  async deleteLabelTemplate(id: string): Promise<void> {
    const idx = this.templates.findIndex((t) => t.id === id);
    if (idx !== -1) {
      this.templates.splice(idx, 1);
    }
  }

  async listLabelTemplates(): Promise<LabelTemplate[]> {
    return this.templates
      .filter((t) => t.active && !t.deleted_at)
      .map((t) => ({ ...t }));
  }

  async getDefaultLabelTemplate(): Promise<LabelTemplate | null> {
    const def = this.templates.find(
      (t) => t.is_default && t.active && !t.deleted_at,
    );
    return def ? { ...def } : null;
  }

  async recordLabelPrintLog(
    input: RecordLabelPrintLogInput,
  ): Promise<LabelPrintLog> {
    if (input.unit_ids.length > 500 || input.total_printed > 500) {
      throw new Error("Limite máximo de 500 etiquetas por registro.");
    }
    const log: LabelPrintLog = {
      id: `log_${Date.now()}`,
      tenant_id: "tenant_default",
      template_id: input.template_id ?? null,
      unit_ids_json: JSON.stringify(input.unit_ids),
      batch_id: input.batch_id ?? null,
      reprint_of: input.reprint_of ?? null,
      total_printed: input.total_printed,
      printed_by: "usr_mock",
      printed_at: new Date().toISOString(),
    };
    this.printLogs.push(log);
    return { ...log };
  }

  async listLabelPrintLogs(limit?: number): Promise<LabelPrintLog[]> {
    let list = this.printLogs;
    if (limit) list = list.slice(0, limit);
    return list.map((l) => ({ ...l }));
  }

  async generateQrCodeSvg(payload: string): Promise<string> {
    return `<svg viewBox="0 0 120 120" xmlns="http://www.w3.org/2000/svg" data-payload="${payload}"></svg>`;
  }

  async getLabelPayloads(
    input: GetLabelPayloadsInput,
  ): Promise<LabelPayloadItem[]> {
    const payloads: LabelPayloadItem[] = [];
    const seenUnits = new Set<string>();

    const addUnit = (u: EquipmentUnit) => {
      if (seenUnits.has(u.id)) return;
      seenUnits.add(u.id);
      payloads.push({
        kind: "unit",
        entity_id: u.id,
        patrimony_tag: u.patrimony_tag,
        model_name: `Modelo ${u.equipment_model_id}`,
        category_name: "Equipamento",
        serial_number: u.serial_number ?? null,
        company_name: "EventRent",
        company_logo_url: null,
        qr_text: `ER1:${u.patrimony_tag}`,
      });
    };

    if (input.batch_id) {
      for (const u of this.units) {
        if (!u.deleted_at && u.batch_id === input.batch_id) {
          addUnit(u);
        }
      }
    }

    if (input.unit_ids) {
      for (const uid of input.unit_ids) {
        const u = this.units.find(
          (item) => item.id === uid && !item.deleted_at,
        );
        if (u) addUnit(u);
      }
    }

    if (input.container_ids) {
      const seenContainers = new Set<string>();
      for (const cid of input.container_ids) {
        if (seenContainers.has(cid)) continue;
        seenContainers.add(cid);
        const c = this.containers.find(
          (item) => item.id === cid && !item.deleted_at,
        );
        if (c) {
          payloads.push({
            kind: "container",
            entity_id: c.id,
            patrimony_tag: c.code,
            model_name: c.name,
            category_name: "Flight Case",
            serial_number: null,
            company_name: "EventRent",
            company_logo_url: null,
            qr_text: `ER1:${c.code}`,
          });
        }
      }
    }

    return payloads;
  }

  async getLabelSettings(): Promise<LabelSettings> {
    return { ...this.labelSettings };
  }

  async updateLabelSettings(
    input: UpdateLabelSettingsInput,
  ): Promise<LabelSettings> {
    const pattern = input.default_pattern.trim();
    const prefix = input.default_prefix.trim().toUpperCase();
    if (!/\{SEQ:([1-9]|1[0-2])\}/.test(pattern)) {
      throw new Error(
        "Padrão de etiqueta deve conter exatamente um marcador de sequência {SEQ:N} (1 a 12).",
      );
    }
    if (!/^[A-Z0-9]{1,8}$/.test(prefix)) {
      throw new Error(
        "Prefixo padrão inválido: use 1 a 8 letras maiúsculas (A-Z) ou dígitos (0-9).",
      );
    }
    if (
      input.expected_updated_at &&
      this.labelSettings.updated_at !== input.expected_updated_at
    ) {
      throw new Error(
        "As configurações de etiquetas foram alteradas por outro usuário. Recarregue e tente novamente.",
      );
    }
    this.labelSettings = {
      default_pattern: pattern,
      default_prefix: prefix,
      updated_at: new Date().toISOString(),
    };
    return { ...this.labelSettings };
  }

  async previewNextLabelCode(
    input: PreviewNextLabelCodeInput,
  ): Promise<PreviewNextLabelCodeResult> {
    const { pattern, counterKey, render } = await this.resolveMockScheme({
      patternOverride: input.pattern,
      prefixOverride: input.prefix,
      categoryId: input.category_id,
      modelId: input.model_id,
      categoryCodeOverride: input.category_code_override,
      modelCodeOverride: input.model_code_override,
    });
    const current = this.counters.get(counterKey) ?? 0;
    const nextSeq = current + 1;
    return {
      counter_key: counterKey,
      resolved_pattern: pattern,
      next_sequence: nextSeq,
      next_code: render(nextSeq),
    };
  }
}
