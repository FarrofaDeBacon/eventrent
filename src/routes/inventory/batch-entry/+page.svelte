<script lang="ts">
  import { onMount } from "svelte";
  import {
    Boxes,
    CheckCircle2,
    Eye,
    FileText,
    Layers,
    Plus,
    Printer,
    Sparkles,
    Truck,
  } from "lucide-svelte";
  import { toast } from "svelte-sonner";
  import {
    appSession,
    getCatalogRepository,
    getCustomerRepository,
    getInventoryRepository,
    hasPermission,
    PERMISSIONS,
    type ContainerType,
    type EquipmentContainerWithCount,
    type EquipmentModel,
    type PreviewBatchResult,
    type UnitBatchDetails,
    type Warehouse,
  } from "$lib/data";
  import { Badge } from "$lib/ui/badge";
  import { Button } from "$lib/ui/button";
  import {
    Card,
    CardContent,
    CardDescription,
    CardHeader,
    CardTitle,
  } from "$lib/ui/card";
  import { Input } from "$lib/ui/input";
  import InventoryNav from "$lib/components/inventory-nav.svelte";

  const repo = getInventoryRepository();
  const catalogRepo = getCatalogRepository();
  const customerRepo = getCustomerRepository();

  let canManage = $derived(
    hasPermission(appSession.session, PERMISSIONS.INVENTORY_MANAGE),
  );
  let canFinance = $derived(
    hasPermission(appSession.session, PERMISSIONS.FINANCE_READ),
  );

  let loading = $state(true);
  let error = $state<string | null>(null);

  // Dados carregados
  let models = $state<EquipmentModel[]>([]);
  let warehouses = $state<Warehouse[]>([]);
  let suppliers = $state<Array<{ id: string; name: string }>>([]);
  let containers = $state<EquipmentContainerWithCount[]>([]);
  let recentBatches = $state<UnitBatchDetails[]>([]);

  // Formulário de Entrada em Lote
  let selectedModelId = $state("");
  let selectedWarehouseId = $state("");
  let quantity = $state(10);
  let customLabelPattern = $state("");
  let selectedSupplierId = $state("");
  let invoiceNumber = $state("");
  let acquisitionDate = $state(new Date().toISOString().slice(0, 10));
  let warrantyExpiresAt = $state("");
  let costPriceReais = $state("");
  let serialNumbersRaw = $state("");
  let notes = $state("");

  // Passo "Distribuir em cases"
  let caseDistributionMode = $state<"none" | "auto" | "existing">("none");
  let unitsPerCase = $state(10);
  let caseContainerType = $state<ContainerType>("flight_case");
  let caseNamePrefix = $state("");
  let selectedExistingContainerIds = $state<string[]>([]);

  // Estado de Pré-visualização
  let previewLoading = $state(false);
  let previewResult = $state<PreviewBatchResult | null>(null);
  let submitting = $state(false);
  let lastCreatedBatchId = $state<string | null>(null);
  let lastCreatedContainerIds = $state<string[]>([]);
  let pendingRequestId = $state(
    typeof crypto !== "undefined" && "randomUUID" in crypto
      ? crypto.randomUUID()
      : `req-${Date.now()}-${Math.random().toString(36).slice(2)}`,
  );

  async function loadInitialData() {
    loading = true;
    error = null;
    try {
      const [modelsRes, whList, suppRes, batchesRes, contList] =
        await Promise.all([
          catalogRepo
            .listEquipmentModels({ limit: 500 })
            .catch(() => ({ items: [] })),
          repo.listWarehouses(false).catch(() => []),
          customerRepo
            .listCustomers({ role_filter: "supplier", limit: 300 })
            .catch(() => ({ items: [] })),
          repo.listUnitBatches({ limit: 20 }).catch(() => []),
          repo.listContainers().catch(() => []),
        ]);

      // Apenas modelos serializados podem ter unidades/tombamento
      models = modelsRes.items
        .map((i) => i.model)
        .filter((m) => m.control_mode === "serialized");
      warehouses = whList;
      suppliers = suppRes.items.map((s) => ({ id: s.id, name: s.name }));
      recentBatches = batchesRes;
      containers = contList;

      if (warehouses.length > 0 && !selectedWarehouseId) {
        selectedWarehouseId = warehouses[0].id;
      }
      if (models.length > 0 && !selectedModelId) {
        selectedModelId = models[0].id;
      }
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  let warehouseContainers = $derived(
    containers.filter(
      (c) =>
        c.container.status === "active" &&
        (!selectedWarehouseId ||
          c.container.current_warehouse_id === selectedWarehouseId),
    ),
  );

  function toggleExistingContainer(id: string) {
    if (selectedExistingContainerIds.includes(id)) {
      selectedExistingContainerIds = selectedExistingContainerIds.filter(
        (x) => x !== id,
      );
    } else {
      selectedExistingContainerIds = [...selectedExistingContainerIds, id];
    }
  }

  async function updatePreview() {
    const numQty =
      typeof quantity === "number" ? quantity : parseInt(String(quantity), 10);
    if (!selectedModelId || isNaN(numQty) || numQty < 1) {
      previewResult = null;
      return;
    }

    const numUpc =
      caseDistributionMode === "auto"
        ? Math.max(1, parseInt(String(unitsPerCase), 10) || 1)
        : undefined;

    previewLoading = true;
    try {
      const res = await repo.previewBatchUnits({
        equipment_model_id: selectedModelId,
        quantity: Math.min(Math.max(1, numQty), 500),
        custom_label_pattern: customLabelPattern.trim() || undefined,
        units_per_case: numUpc,
      });
      previewResult = res;
    } catch (err) {
      console.error("Erro na pré-visualização:", err);
    } finally {
      previewLoading = false;
    }
  }

  $effect(() => {
    void selectedModelId;
    void quantity;
    void customLabelPattern;
    void caseDistributionMode;
    void unitsPerCase;
    if (selectedModelId && quantity >= 1) {
      updatePreview();
    }
  });

  async function handleCreateBatch() {
    if (!selectedModelId) {
      toast.error("Selecione um modelo de equipamento.");
      return;
    }
    if (!selectedWarehouseId) {
      toast.error("Selecione um depósito de destino.");
      return;
    }
    const numQty =
      typeof quantity === "number" ? quantity : parseInt(String(quantity), 10);
    if (isNaN(numQty) || numQty < 1 || numQty > 500) {
      toast.error("Quantidade deve ser entre 1 e 500 unidades.");
      return;
    }

    submitting = true;
    try {
      // Processar números de série
      const serials = serialNumbersRaw
        .split(/[\n,;]+/)
        .map((s) => s.trim())
        .filter(Boolean);

      // Processar custo unitário em centavos
      let costCents: number | undefined = undefined;
      if (canFinance && costPriceReais.trim()) {
        const parsed = parseFloat(costPriceReais.replace(",", "."));
        if (!isNaN(parsed) && parsed >= 0) {
          costCents = Math.round(parsed * 100);
        }
      }

      let distributeIntoCases:
        | {
            units_per_case?: number;
            container_type?: ContainerType;
            name_prefix?: string;
            existing_container_ids?: string[];
          }
        | undefined = undefined;

      if (caseDistributionMode === "auto") {
        const upc = parseInt(String(unitsPerCase), 10);
        if (isNaN(upc) || upc < 1 || upc > 500) {
          toast.error("Unidades por case deve estar entre 1 e 500.");
          submitting = false;
          return;
        }
        distributeIntoCases = {
          units_per_case: upc,
          container_type: caseContainerType,
          name_prefix: caseNamePrefix.trim() || undefined,
        };
      } else if (caseDistributionMode === "existing") {
        if (selectedExistingContainerIds.length === 0) {
          toast.error("Selecione ao menos um case existente no depósito.");
          submitting = false;
          return;
        }
        distributeIntoCases = {
          existing_container_ids: selectedExistingContainerIds,
        };
      }

      const res = await repo.createUnitBatch({
        request_id: pendingRequestId,
        equipment_model_id: selectedModelId,
        warehouse_id: selectedWarehouseId,
        quantity: numQty,
        custom_label_pattern: customLabelPattern.trim() || undefined,
        supplier_id: selectedSupplierId || undefined,
        invoice_number: invoiceNumber.trim() || undefined,
        acquisition_date: acquisitionDate || undefined,
        warranty_expires_at: warrantyExpiresAt || undefined,
        total_cost_cents:
          costCents !== undefined ? costCents * numQty : undefined,
        cost_price_cents: costCents,
        serial_numbers: serials.length > 0 ? serials : undefined,
        notes: notes.trim() || undefined,
        distribute_into_cases: distributeIntoCases,
      });

      lastCreatedBatchId = res.id;
      lastCreatedContainerIds = res.created_container_ids ?? [];
      pendingRequestId =
        typeof crypto !== "undefined" && "randomUUID" in crypto
          ? crypto.randomUUID()
          : `req-${Date.now()}-${Math.random().toString(36).slice(2)}`;
      toast.success(
        lastCreatedContainerIds.length > 0
          ? `Lote de ${numQty} unidades criado e distribuído em ${lastCreatedContainerIds.length} case(s)!`
          : `Lote de ${numQty} unidades criado com sucesso!`,
      );

      // Recarregar lotes recentes e contêineres
      const [newBatches, newContainers] = await Promise.all([
        repo.listUnitBatches({ limit: 20 }).catch(() => []),
        repo.listContainers().catch(() => []),
      ]);
      recentBatches = newBatches;
      containers = newContainers;
      serialNumbersRaw = "";
      updatePreview();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      submitting = false;
    }
  }

  onMount(() => {
    loadInitialData();
  });
</script>

<div class="mx-auto max-w-7xl space-y-6 p-6">
  <!-- Cabeçalho -->
  <div class="flex flex-wrap items-center justify-between gap-4">
    <div>
      <h1
        class="flex items-center gap-2 text-2xl font-bold tracking-tight text-foreground"
      >
        <Layers class="h-6 w-6 text-primary" />
        Entrada em Lote de Patrimônio
      </h1>
      <p class="text-sm text-muted-foreground">
        Tombamento ágil de múltiplas unidades físicas com reserva atômica de
        etiquetas e auditoria completa.
      </p>
    </div>
  </div>

  <InventoryNav />

  {#if loading}
    <div
      class="rounded-xl border border-border bg-card p-12 text-center text-sm text-muted-foreground"
    >
      Carregando dados para entrada em lote...
    </div>
  {:else if error}
    <div
      role="alert"
      class="rounded-xl border border-destructive/40 bg-destructive/10 p-6 text-sm text-destructive"
    >
      {error}
    </div>
  {:else}
    <div class="grid grid-cols-1 gap-6 lg:grid-cols-3">
      <!-- Formulário de Entrada (2 Colunas) -->
      <div class="space-y-6 lg:col-span-2">
        <Card>
          <CardHeader>
            <CardTitle class="flex items-center gap-2 text-lg">
              <Boxes class="h-5 w-5 text-primary" />
              Dados do Lote e Equipamento
            </CardTitle>
            <CardDescription>
              Defina o modelo, depósito de entrada e quantidade para geração
              sequencial das etiquetas de patrimônio.
            </CardDescription>
          </CardHeader>
          <CardContent class="space-y-4">
            <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div>
                <label
                  for="batch-model-select"
                  class="block text-sm font-medium text-foreground mb-1"
                >
                  Modelo Serializado *
                </label>
                <select
                  id="batch-model-select"
                  data-testid="select-batch-model"
                  bind:value={selectedModelId}
                  class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
                >
                  {#if models.length === 0}
                    <option value=""
                      >Nenhum modelo serializado cadastrado</option
                    >
                  {:else}
                    {#each models as m (m.id)}
                      <option value={m.id}>{m.name} ({m.model_code})</option>
                    {/each}
                  {/if}
                </select>
              </div>

              <div>
                <label
                  for="batch-warehouse-select"
                  class="block text-sm font-medium text-foreground mb-1"
                >
                  Depósito de Destino *
                </label>
                <select
                  id="batch-warehouse-select"
                  data-testid="select-batch-warehouse"
                  bind:value={selectedWarehouseId}
                  class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
                >
                  {#each warehouses as w (w.id)}
                    <option value={w.id}>{w.name} ({w.code})</option>
                  {/each}
                </select>
              </div>
            </div>

            <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div>
                <label
                  for="batch-quantity-input"
                  class="block text-sm font-medium text-foreground mb-1"
                >
                  Quantidade de Unidades (1 a 500) *
                </label>
                <Input
                  id="batch-quantity-input"
                  data-testid="input-batch-quantity"
                  type="number"
                  min="1"
                  max="500"
                  bind:value={quantity}
                />
              </div>

              <div>
                <label
                  for="batch-custom-pattern"
                  class="block text-sm font-medium text-foreground mb-1"
                >
                  Padrão Customizado de Etiqueta (opcional)
                </label>
                <Input
                  id="batch-custom-pattern"
                  data-testid="input-batch-pattern"
                  placeholder="Ex: &#123;CAT&#125;-&#123;ANO&#125;-&#123;SEQ:4&#125;"
                  bind:value={customLabelPattern}
                />
                <span class="text-xs text-muted-foreground">
                  Tokens aceitos: &#123;CAT&#125;, &#123;MODELO&#125;,
                  &#123;ANO&#125;, &#123;PREFIXO&#125;, &#123;SEQ:N&#125;
                </span>
              </div>
            </div>

            <!-- Passo: Distribuir em Cases (Contêineres) -->
            <div
              class="border-t border-border pt-4 space-y-3"
              data-testid="section-distribute-cases"
            >
              <h3
                class="flex items-center gap-2 text-sm font-semibold text-foreground"
              >
                <Boxes class="h-4 w-4 text-primary" />
                Distribuir em Cases / Flight Cases (Mesma Transação)
              </h3>
              <div class="grid grid-cols-1 gap-2 sm:grid-cols-3 text-xs">
                <label
                  class="flex items-center gap-2 rounded-lg border p-2.5 cursor-pointer {caseDistributionMode ===
                  'none'
                    ? 'border-primary bg-primary/10 font-medium text-foreground'
                    : 'border-border bg-background text-muted-foreground'}"
                >
                  <input
                    type="radio"
                    name="case-dist-mode"
                    value="none"
                    bind:group={caseDistributionMode}
                    data-testid="radio-cases-none"
                  />
                  <span>Não distribuir (avulsas)</span>
                </label>
                <label
                  class="flex items-center gap-2 rounded-lg border p-2.5 cursor-pointer {caseDistributionMode ===
                  'auto'
                    ? 'border-primary bg-primary/10 font-medium text-foreground'
                    : 'border-border bg-background text-muted-foreground'}"
                >
                  <input
                    type="radio"
                    name="case-dist-mode"
                    value="auto"
                    bind:group={caseDistributionMode}
                    data-testid="radio-cases-auto"
                  />
                  <span>Criar cases automaticamente</span>
                </label>
                <label
                  class="flex items-center gap-2 rounded-lg border p-2.5 cursor-pointer {caseDistributionMode ===
                  'existing'
                    ? 'border-primary bg-primary/10 font-medium text-foreground'
                    : 'border-border bg-background text-muted-foreground'}"
                >
                  <input
                    type="radio"
                    name="case-dist-mode"
                    value="existing"
                    bind:group={caseDistributionMode}
                    data-testid="radio-cases-existing"
                  />
                  <span>Usar cases existentes</span>
                </label>
              </div>

              {#if caseDistributionMode === "auto"}
                <div
                  class="grid grid-cols-1 gap-3 sm:grid-cols-3 rounded-lg border border-border bg-muted/20 p-3"
                >
                  <div>
                    <label
                      for="batch-units-per-case"
                      class="block text-xs font-medium text-foreground mb-1"
                    >
                      Unidades por case *
                    </label>
                    <Input
                      id="batch-units-per-case"
                      data-testid="input-units-per-case"
                      type="number"
                      min="1"
                      max="500"
                      bind:value={unitsPerCase}
                    />
                  </div>
                  <div>
                    <label
                      for="batch-case-type"
                      class="block text-xs font-medium text-foreground mb-1"
                    >
                      Tipo de contêiner
                    </label>
                    <select
                      id="batch-case-type"
                      data-testid="select-case-type"
                      bind:value={caseContainerType}
                      class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground"
                    >
                      <option value="flight_case">Flight Case</option>
                      <option value="rack">Rack</option>
                      <option value="bag">Bag</option>
                      <option value="pallet">Pallet</option>
                      <option value="custom">Personalizado</option>
                    </select>
                  </div>
                  <div>
                    <label
                      for="batch-case-prefix"
                      class="block text-xs font-medium text-foreground mb-1"
                    >
                      Nome base dos cases (opcional)
                    </label>
                    <Input
                      id="batch-case-prefix"
                      data-testid="input-case-name-prefix"
                      placeholder="Ex.: Case Par LED"
                      bind:value={caseNamePrefix}
                    />
                  </div>
                </div>
              {:else if caseDistributionMode === "existing"}
                <div
                  class="rounded-lg border border-border bg-muted/20 p-3 space-y-2 text-xs"
                >
                  {#if warehouseContainers.length === 0}
                    <p class="text-muted-foreground">
                      Nenhum case ativo disponível no depósito selecionado.
                    </p>
                  {:else}
                    <p class="text-muted-foreground">
                      Selecione os cases do depósito para distribuir as unidades
                      em ordem de etiqueta:
                    </p>
                    <div class="max-h-36 overflow-y-auto space-y-1">
                      {#each warehouseContainers as item (item.container.id)}
                        {@const free = Math.max(
                          0,
                          item.container.capacity - item.units_count,
                        )}
                        <label
                          class="flex items-center justify-between rounded border border-border bg-background px-2.5 py-1.5 cursor-pointer"
                        >
                          <span class="flex items-center gap-2">
                            <input
                              type="checkbox"
                              checked={selectedExistingContainerIds.includes(
                                item.container.id,
                              )}
                              onchange={() =>
                                toggleExistingContainer(item.container.id)}
                            />
                            <span class="font-mono font-bold text-foreground">
                              {item.container.code}
                            </span>
                            <span class="text-muted-foreground">
                              {item.container.name}
                            </span>
                          </span>
                          <Badge variant="outline">
                            {free} vaga{free !== 1 ? "s" : ""} livre{free !== 1
                              ? "s"
                              : ""}
                          </Badge>
                        </label>
                      {/each}
                    </div>
                  {/if}
                </div>
              {/if}
            </div>

            <!-- Dados Fiscais e Aquisição -->
            <div class="border-t border-border pt-4">
              <h3
                class="flex items-center gap-2 text-sm font-semibold text-foreground mb-3"
              >
                <Truck class="h-4 w-4 text-primary" />
                Dados Fiscais & Fornecedor (Opcionais)
              </h3>
              <div class="grid grid-cols-1 gap-4 sm:grid-cols-3">
                <div>
                  <label
                    for="batch-supplier-select"
                    class="block text-sm font-medium text-foreground mb-1"
                  >
                    Fornecedor
                  </label>
                  <select
                    id="batch-supplier-select"
                    data-testid="select-batch-supplier"
                    bind:value={selectedSupplierId}
                    class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
                  >
                    <option value="">Nenhum fornecedor selecionado</option>
                    {#each suppliers as s (s.id)}
                      <option value={s.id}>{s.name}</option>
                    {/each}
                  </select>
                </div>

                <div>
                  <label
                    for="batch-invoice-input"
                    class="block text-sm font-medium text-foreground mb-1"
                  >
                    Nota Fiscal
                  </label>
                  <Input
                    id="batch-invoice-input"
                    data-testid="input-batch-invoice"
                    placeholder="Ex: NF-004821"
                    bind:value={invoiceNumber}
                  />
                </div>

                {#if canFinance}
                  <div>
                    <label
                      for="batch-cost-input"
                      class="block text-sm font-medium text-foreground mb-1"
                    >
                      Custo Unitário (R$)
                    </label>
                    <Input
                      id="batch-cost-input"
                      data-testid="input-batch-cost"
                      placeholder="0,00"
                      bind:value={costPriceReais}
                    />
                  </div>
                {/if}
              </div>

              <div class="grid grid-cols-1 gap-4 sm:grid-cols-2 mt-3">
                <div>
                  <label
                    for="batch-acquisition-input"
                    class="block text-sm font-medium text-foreground mb-1"
                  >
                    Data de Aquisição
                  </label>
                  <Input
                    id="batch-acquisition-input"
                    type="date"
                    bind:value={acquisitionDate}
                  />
                </div>

                <div>
                  <label
                    for="batch-warranty-input"
                    class="block text-sm font-medium text-foreground mb-1"
                  >
                    Validade da Garantia
                  </label>
                  <Input
                    id="batch-warranty-input"
                    type="date"
                    bind:value={warrantyExpiresAt}
                  />
                </div>
              </div>
            </div>

            <!-- Números de Série e Observações -->
            <div class="border-t border-border pt-4">
              <label
                for="batch-serials-textarea"
                class="block text-sm font-medium text-foreground mb-1"
              >
                Números de Série do Fabricante (opcional, um por linha ou
                separados por vírgula)
              </label>
              <textarea
                id="batch-serials-textarea"
                data-testid="textarea-batch-serials"
                rows="3"
                placeholder="SN100234&#10;SN100235&#10;SN100236"
                bind:value={serialNumbersRaw}
                class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
              ></textarea>
            </div>

            <div>
              <label
                for="batch-notes-input"
                class="block text-sm font-medium text-foreground mb-1"
              >
                Observações do Lote
              </label>
              <Input
                id="batch-notes-input"
                data-testid="input-batch-notes"
                placeholder="Ex: Aquisição para expansão de som do Palco 1"
                bind:value={notes}
              />
            </div>

            <div
              class="flex items-center justify-end gap-3 pt-4 border-t border-border"
            >
              <Button
                variant="outline"
                onclick={updatePreview}
                disabled={previewLoading || !selectedModelId}
                data-testid="btn-batch-preview"
              >
                <Eye class="mr-2 h-4 w-4" />
                Atualizar Simulação
              </Button>
              <Button
                onclick={handleCreateBatch}
                disabled={submitting ||
                  !canManage ||
                  !selectedModelId ||
                  quantity < 1}
                data-testid="btn-create-batch"
              >
                <Plus class="mr-2 h-4 w-4" />
                {#if submitting}
                  Processando Lote...
                {:else}
                  Concluir Tombamento ({quantity} unidades)
                {/if}
              </Button>
            </div>
          </CardContent>
        </Card>
      </div>

      <!-- Pré-visualização Atômica das Etiquetas (1 Coluna) -->
      <div class="space-y-6">
        <Card>
          <CardHeader>
            <CardTitle class="flex items-center gap-2 text-lg">
              <Sparkles class="h-5 w-5 text-primary" />
              Simulação de Etiquetas
            </CardTitle>
            <CardDescription>
              Validação determinística da sequência de patrimônio antes da
              gravação.
            </CardDescription>
          </CardHeader>
          <CardContent class="space-y-4">
            {#if previewLoading}
              <div class="py-8 text-center text-sm text-muted-foreground">
                Calculando sequência atômica...
              </div>
            {:else if previewResult}
              <div
                class="rounded-lg border border-border bg-muted/40 p-3 space-y-2 text-xs"
              >
                <div class="flex justify-between">
                  <span class="text-muted-foreground">Chave do Contador:</span>
                  <span class="font-mono font-medium text-foreground"
                    >{previewResult.counter_key}</span
                  >
                </div>
                <div class="flex justify-between">
                  <span class="text-muted-foreground">Padrão Resolvido:</span>
                  <span class="font-mono font-medium text-foreground"
                    >{previewResult.resolved_pattern}</span
                  >
                </div>
                <div class="flex justify-between">
                  <span class="text-muted-foreground">Próximo Número:</span>
                  <span class="font-mono font-medium text-foreground"
                    >#{previewResult.current_seq + 1}</span
                  >
                </div>
                <div class="flex justify-between">
                  <span class="text-muted-foreground">Total no Lote:</span>
                  <span class="font-bold text-primary"
                    >{previewResult.tags.length} unidades</span
                  >
                </div>
              </div>

              {#if previewResult.container_preview}
                <div
                  data-testid="batch-container-preview-summary"
                  class="rounded-lg border border-primary/40 bg-primary/10 p-3 text-xs space-y-1"
                >
                  <div class="font-semibold text-primary">
                    Distribuição em {previewResult.container_preview
                      .cases_count}
                    case{previewResult.container_preview.cases_count !== 1
                      ? "s"
                      : ""} ({previewResult.container_preview.units_per_case}
                    un/case):
                  </div>
                  <div class="font-mono font-bold text-foreground">
                    {previewResult.container_preview.summary}
                  </div>
                </div>
              {/if}

              <!-- Lista de Tags Geradas -->
              <div class="space-y-1">
                <span class="text-xs font-semibold text-foreground"
                  >Amostra de Etiquetas:</span
                >
                <div
                  class="max-h-56 overflow-y-auto rounded-md border border-border p-2 space-y-1.5 bg-background"
                >
                  {#each previewResult.tags.slice(0, 50) as item (item.sequence_number)}
                    <div
                      class="flex items-center justify-between text-xs py-0.5 px-1 rounded hover:bg-muted/50"
                    >
                      <span class="text-muted-foreground"
                        >#{item.sequence_number}</span
                      >
                      <span class="font-mono font-bold text-foreground"
                        >{item.patrimony_tag}</span
                      >
                    </div>
                  {/each}
                  {#if previewResult.tags.length > 50}
                    <div
                      class="text-center text-xs text-muted-foreground pt-1 italic"
                    >
                      + {previewResult.tags.length - 50} unidades adicionais
                    </div>
                  {/if}
                </div>
              </div>

              {#if lastCreatedBatchId}
                <div
                  class="rounded-lg border border-primary/30 bg-primary/10 p-3 space-y-2"
                >
                  <div
                    class="flex items-center gap-2 text-xs font-semibold text-primary"
                  >
                    <CheckCircle2 class="h-4 w-4" />
                    Lote criado com sucesso!
                  </div>
                  <a
                    href={lastCreatedContainerIds.length > 0
                      ? `/inventory/labels?batch_id=${lastCreatedBatchId}&container_ids=${encodeURIComponent(lastCreatedContainerIds.join(","))}`
                      : `/inventory/labels?batch_id=${lastCreatedBatchId}`}
                    class="block w-full text-center rounded-md bg-primary py-2 text-xs font-semibold text-primary-foreground hover:bg-primary/90 transition-colors"
                    data-testid="btn-print-batch-labels"
                  >
                    <Printer class="mr-1 inline-block h-3.5 w-3.5" />
                    {lastCreatedContainerIds.length > 0
                      ? `Imprimir Etiquetas das Unidades e ${lastCreatedContainerIds.length} Case(s)`
                      : "Imprimir Etiquetas do Lote"}
                  </a>
                </div>
              {/if}
            {:else}
              <div class="py-8 text-center text-sm text-muted-foreground">
                Selecione um modelo para visualizar as etiquetas geradas.
              </div>
            {/if}
          </CardContent>
        </Card>
      </div>
    </div>

    <!-- Tabela de Lotes Recentes -->
    <Card class="mt-8">
      <CardHeader>
        <CardTitle class="flex items-center gap-2 text-lg">
          <FileText class="h-5 w-5 text-primary" />
          Histórico de Lotes Cadastrados
        </CardTitle>
        <CardDescription>
          Registro auditado de todas as entradas em massa realizadas no sistema.
        </CardDescription>
      </CardHeader>
      <CardContent>
        {#if recentBatches.length === 0}
          <div class="py-8 text-center text-sm text-muted-foreground">
            Nenhum lote registrado até o momento.
          </div>
        {:else}
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm" data-testid="table-batches">
              <thead
                class="border-b border-border text-xs uppercase text-muted-foreground bg-muted/40"
              >
                <tr>
                  <th class="px-4 py-3">Data</th>
                  <th class="px-4 py-3">Modelo</th>
                  <th class="px-4 py-3">Qtd</th>
                  <th class="px-4 py-3">Faixa de Etiquetas</th>
                  <th class="px-4 py-3">NF</th>
                  <th class="px-4 py-3">Fornecedor</th>
                  <th class="px-4 py-3 text-right">Ações</th>
                </tr>
              </thead>
              <tbody class="divide-y divide-border">
                {#each recentBatches as b (b.batch.id)}
                  <tr class="hover:bg-muted/30 transition-colors">
                    <td class="px-4 py-3 text-xs text-muted-foreground">
                      {new Date(b.batch.created_at).toLocaleDateString("pt-BR")}
                    </td>
                    <td class="px-4 py-3 font-medium text-foreground">
                      {b.model_name}
                    </td>
                    <td class="px-4 py-3">
                      <Badge variant="secondary">{b.batch.quantity} un</Badge>
                    </td>
                    <td class="px-4 py-3 font-mono text-xs text-foreground">
                      {b.first_tag || "—"} até {b.last_tag || "—"}
                    </td>
                    <td class="px-4 py-3 text-xs text-muted-foreground">
                      {b.batch.invoice_number || "—"}
                    </td>
                    <td class="px-4 py-3 text-xs text-muted-foreground">
                      {b.supplier_name || "—"}
                    </td>
                    <td class="px-4 py-3 text-right">
                      <a
                        href={`/inventory/labels?batch_id=${b.batch.id}`}
                        class="inline-flex items-center gap-1 text-xs font-semibold text-primary hover:underline"
                        data-testid={`btn-print-batch-${b.batch.id}`}
                      >
                        <Printer class="h-3.5 w-3.5" />
                        Etiquetas
                      </a>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </CardContent>
    </Card>
  {/if}
</div>
