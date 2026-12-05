<script lang="ts">
  import { onMount } from "svelte";
  import { page } from "$app/state";
  import {
    Boxes,
    CheckSquare,
    Eye,
    Printer,
    RotateCcw,
    Sliders,
    Square,
  } from "lucide-svelte";
  import { toast } from "svelte-sonner";
  import {
    getCatalogRepository,
    getInventoryRepository,
    type EquipmentContainerWithCount,
    type EquipmentModel,
    type EquipmentUnitDetails,
    type LabelPayloadItem,
    type LabelPrintLog,
    type UnitBatchDetails,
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
  import InventoryNav from "$lib/components/inventory-nav.svelte";
  import { generateCode128Svg } from "$lib/utils/barcode128";
  import {
    LABEL_PRINT_PRESETS,
    buildLabelPrintPageCss,
    computeLabelGridPositions,
    type LabelPresetKey,
  } from "$lib/utils/label-print-grid";

  const repo = getInventoryRepository();
  const catalogRepo = getCatalogRepository();

  let loading = $state(true);
  let error = $state<string | null>(null);

  // Dados carregados
  let models = $state<EquipmentModel[]>([]);
  let batches = $state<UnitBatchDetails[]>([]);
  let units = $state<EquipmentUnitDetails[]>([]);
  let containers = $state<EquipmentContainerWithCount[]>([]);
  let printLogs = $state<LabelPrintLog[]>([]);

  // Filtros de Seleção
  let filterBatchId = $state<string>("");
  let filterModelId = $state<string>("");
  let selectedUnitIds = $state<string[]>([]);
  let selectedContainerIds = $state<string[]>([]);
  let useFullBatchPayload = $state(false);

  // Payloads canônicos retornados por get_label_payloads (Rust backend)
  let labelPayloads = $state<LabelPayloadItem[]>([]);
  let loadingPayloads = $state(false);

  let selectedPresetKey = $state<LabelPresetKey>("roll_50x30");
  let activePreset = $derived(LABEL_PRINT_PRESETS[selectedPresetKey]);

  // Calibração fina de impressão (deslocamento X e Y em milímetros)
  let offsetXmm = $state(0);
  let offsetYmm = $state(0);
  let calibrationMode = $state(false);

  // Confirmação explícita pós-impressão: o log só é gravado após o usuário confirmar
  let pendingPrintConfirmation = $state(false);
  let pendingPrintUnitIds = $state<string[]>([]);
  let pendingPrintBatchId = $state<string | undefined>(undefined);
  let confirmingPrintLog = $state(false);

  // Opções Visuais do Modelo
  let includeQr = $state(true);
  let includeBarcode = $state(true);
  let includeModelName = $state(true);
  let includeSerial = $state(true);
  let includeCompany = $state(true);

  // Cache de QR Codes SVG gerados via IPC
  let qrCache = $state<Record<string, string>>({});
  let barcodeCache = $state<Record<string, string>>({});

  let dynamicPrintCss = $derived(
    buildLabelPrintPageCss(activePreset, { offsetXmm, offsetYmm }),
  );

  // Aplica a regra CSS @page exata do preset selecionado no <head> do documento
  $effect(() => {
    if (typeof document === "undefined") return;
    const styleId = "eventrent-label-print-page-style";
    let styleEl = document.getElementById(styleId) as HTMLStyleElement | null;
    if (!styleEl) {
      styleEl = document.createElement("style");
      styleEl.id = styleId;
      document.head.appendChild(styleEl);
    }
    styleEl.textContent = dynamicPrintCss;
    return () => {
      styleEl?.remove();
    };
  });

  async function loadData() {
    loading = true;
    error = null;
    try {
      const urlBatchId = page.url.searchParams.get("batch_id") || "";
      const urlContainerIdsParam =
        page.url.searchParams.get("container_ids") || "";
      const urlContainerIds = urlContainerIdsParam
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);

      const [mRes, bList, uList, cList, logs] = await Promise.all([
        catalogRepo
          .listEquipmentModels({ limit: 500 })
          .catch(() => ({ items: [] })),
        repo.listUnitBatches({ limit: 100 }).catch(() => []),
        repo
          .listEquipmentUnits({
            batch_id: urlBatchId || undefined,
            limit: 100,
          })
          .catch(() => ({ items: [] })),
        repo.listContainers().catch(() => []),
        repo.listLabelPrintLogs(30).catch(() => []),
      ]);

      models = mRes.items.map((i) => i.model);
      batches = bList;
      units = uList.items;
      containers = cList;
      printLogs = logs;

      if (urlBatchId) {
        filterBatchId = urlBatchId;
        useFullBatchPayload = true;
      }
      if (urlContainerIds.length > 0) {
        selectedContainerIds = urlContainerIds;
      }
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  let filteredUnits = $derived(
    units.filter((u) => {
      if (filterBatchId && u.unit.batch_id !== filterBatchId) {
        return false;
      }
      if (filterModelId && u.unit.equipment_model_id !== filterModelId) {
        return false;
      }
      return true;
    }),
  );

  // Sincroniza seleção padrão quando filteredUnits muda
  $effect(() => {
    if (
      filterBatchId &&
      filteredUnits.length > 0 &&
      selectedUnitIds.length === 0
    ) {
      selectedUnitIds = filteredUnits.map((u) => u.unit.id);
    }
  });

  // Carrega payloads canônicos do backend (get_label_payloads) sempre que a seleção mudar
  $effect(() => {
    const uIds = selectedUnitIds;
    const cIds = selectedContainerIds;
    const bId = useFullBatchPayload ? filterBatchId : "";

    if (!bId && uIds.length === 0 && cIds.length === 0) {
      labelPayloads = [];
      return;
    }

    let cancelled = false;
    loadingPayloads = true;
    repo
      .getLabelPayloads({
        batch_id: bId || null,
        unit_ids: bId ? null : uIds.length > 0 ? uIds : null,
        container_ids: cIds.length > 0 ? cIds : null,
      })
      .then((items) => {
        if (!cancelled) {
          labelPayloads = items;
          generateCodesForPayloads(items);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          toast.error(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => {
        if (!cancelled) {
          loadingPayloads = false;
        }
      });

    return () => {
      cancelled = true;
    };
  });

  async function generateCodesForPayloads(list: LabelPayloadItem[]) {
    const newQr = { ...qrCache };
    const newBarcode = { ...barcodeCache };

    for (const item of list) {
      const tag = item.patrimony_tag;
      const cacheKey = `${item.kind}:${item.entity_id}`;

      // Code 128 (Client-side puro)
      if (!newBarcode[tag]) {
        try {
          newBarcode[tag] = generateCode128Svg(tag, {
            height: 32,
            moduleWidth: 1.5,
            showText: false,
          });
        } catch {
          // fallback
        }
      }

      // QR Code (Backend Rust IPC — usa exatamente item.qr_text = "ER1:<etiqueta>")
      if (!newQr[cacheKey]) {
        try {
          const svg = await repo.generateQrCodeSvg(item.qr_text);
          newQr[cacheKey] = svg;
        } catch {
          // fallback
        }
      }
    }

    qrCache = newQr;
    barcodeCache = newBarcode;
  }

  let totalLabelsSelected = $derived(labelPayloads.length);

  let computedPositions = $derived(
    computeLabelGridPositions(activePreset, labelPayloads.length, {
      offsetXmm,
      offsetYmm,
    }),
  );

  function toggleUnitSelection(id: string) {
    useFullBatchPayload = false;
    if (selectedUnitIds.includes(id)) {
      selectedUnitIds = selectedUnitIds.filter((x) => x !== id);
    } else {
      selectedUnitIds = [...selectedUnitIds, id];
    }
  }

  function toggleContainerSelection(id: string) {
    if (selectedContainerIds.includes(id)) {
      selectedContainerIds = selectedContainerIds.filter((x) => x !== id);
    } else {
      selectedContainerIds = [...selectedContainerIds, id];
    }
  }

  function selectAllFiltered() {
    useFullBatchPayload = Boolean(filterBatchId);
    selectedUnitIds = filteredUnits.map((u) => u.unit.id);
  }

  function deselectAll() {
    useFullBatchPayload = false;
    selectedUnitIds = [];
    selectedContainerIds = [];
  }

  function handlePrint() {
    if (labelPayloads.length === 0) {
      toast.error("Selecione pelo menos uma unidade ou case para impressão.");
      return;
    }

    const unitPayloadIds = labelPayloads
      .filter((p) => p.kind === "unit")
      .map((p) => p.entity_id);

    calibrationMode = false;
    pendingPrintUnitIds = unitPayloadIds;
    pendingPrintBatchId = filterBatchId || undefined;
    pendingPrintConfirmation = unitPayloadIds.length > 0;

    // Dispara o diálogo nativo de impressão; o registro em label_print_log
    // é gravado SOMENTE depois que o usuário confirmar explicitamente.
    setTimeout(() => {
      window.print();
    }, 100);
  }

  function handlePrintCalibrationPage() {
    calibrationMode = true;
    setTimeout(() => {
      window.print();
      calibrationMode = false;
    }, 100);
  }

  async function handleConfirmPrintLog() {
    if (pendingPrintUnitIds.length === 0) {
      pendingPrintConfirmation = false;
      return;
    }

    confirmingPrintLog = true;
    try {
      await repo.recordLabelPrintLog({
        template_id: undefined,
        unit_ids: pendingPrintUnitIds,
        batch_id: pendingPrintBatchId,
        total_printed: pendingPrintUnitIds.length,
      });

      printLogs = await repo.listLabelPrintLogs(30).catch(() => []);
      toast.success(
        `${pendingPrintUnitIds.length} etiquetas confirmadas e registradas no histórico!`,
      );
      pendingPrintConfirmation = false;
      pendingPrintUnitIds = [];
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      confirmingPrintLog = false;
    }
  }

  function handleCancelPrintLog() {
    pendingPrintConfirmation = false;
    pendingPrintUnitIds = [];
    toast.info("Impressão não registrada no histórico.");
  }

  onMount(() => {
    loadData();
  });
</script>

<div class="mx-auto max-w-7xl space-y-6 p-6">
  <!-- Cabeçalho (Oculto na impressão) -->
  <div class="no-print flex flex-wrap items-center justify-between gap-4">
    <div>
      <h1
        class="flex items-center gap-2 text-2xl font-bold tracking-tight text-foreground"
      >
        <Printer class="h-6 w-6 text-primary" />
        Editor & Impressão de Etiquetas
      </h1>
      <p class="text-sm text-muted-foreground">
        Geração vetorial de QR Code e Code 128 com presets para rolos térmicos e
        folhas Pimaco A4.
      </p>
    </div>

    <div class="flex items-center gap-2">
      <Button
        variant="outline"
        onclick={handlePrintCalibrationPage}
        data-testid="btn-print-calibration"
      >
        <Sliders class="mr-2 h-4 w-4" />
        Página de Calibração
      </Button>
      <Button
        onclick={handlePrint}
        disabled={totalLabelsSelected === 0}
        data-testid="btn-print-labels"
      >
        <Printer class="mr-2 h-4 w-4" />
        Imprimir {totalLabelsSelected} Etiqueta{totalLabelsSelected !== 1
          ? "s"
          : ""}
      </Button>
    </div>
  </div>

  <div class="no-print">
    <InventoryNav />
  </div>

  {#if pendingPrintConfirmation}
    <div
      role="status"
      data-testid="print-confirmation-banner"
      class="no-print flex flex-wrap items-center justify-between gap-4 rounded-xl border border-primary/40 bg-primary/10 p-4 text-sm text-foreground"
    >
      <div>
        <p class="font-semibold">
          Confirmar registro de impressão ({pendingPrintUnitIds.length}
          etiqueta{pendingPrintUnitIds.length !== 1 ? "s" : ""})
        </p>
        <p class="text-xs text-muted-foreground">
          O histórico auditado só é gravado após você confirmar que a impressão
          (ou exportação em PDF) foi concluída.
        </p>
      </div>
      <div class="flex items-center gap-2">
        <Button
          variant="outline"
          size="sm"
          onclick={handleCancelPrintLog}
          disabled={confirmingPrintLog}
          data-testid="btn-cancel-print-log"
        >
          Não registrar
        </Button>
        <Button
          size="sm"
          onclick={handleConfirmPrintLog}
          disabled={confirmingPrintLog}
          data-testid="btn-confirm-print-log"
        >
          {confirmingPrintLog
            ? "Registrando..."
            : "Confirmar impressão no histórico"}
        </Button>
      </div>
    </div>
  {/if}

  {#if loading}
    <div
      class="no-print rounded-xl border border-border bg-card p-12 text-center text-sm text-muted-foreground"
    >
      Carregando motor de etiquetas...
    </div>
  {:else if error}
    <div
      role="alert"
      class="no-print rounded-xl border border-destructive/40 bg-destructive/10 p-6 text-sm text-destructive"
    >
      {error}
    </div>
  {:else}
    <!-- Controles e Configurações (Ocultos na impressão) -->
    <div class="no-print grid grid-cols-1 gap-6 lg:grid-cols-3">
      <!-- Coluna 1: Presets e Configurações -->
      <Card class="space-y-4">
        <CardHeader class="pb-3">
          <CardTitle class="flex items-center gap-2 text-base">
            <Sliders class="h-4 w-4 text-primary" />
            Preset de Mídia Comercial
          </CardTitle>
          <CardDescription class="text-xs">
            Selecione o formato da etiqueta ou bobina adesiva.
          </CardDescription>
        </CardHeader>
        <CardContent class="space-y-3">
          <div class="space-y-2">
            {#each Object.values(LABEL_PRINT_PRESETS) as p (p.key)}
              <button
                type="button"
                data-testid={`preset-${p.key}`}
                onclick={() => (selectedPresetKey = p.key)}
                class="w-full text-left rounded-lg border p-3 transition-colors text-xs {selectedPresetKey ===
                p.key
                  ? 'border-primary bg-primary/10 text-foreground font-medium'
                  : 'border-border bg-card hover:bg-muted/40 text-muted-foreground'}"
              >
                <div class="flex items-center justify-between">
                  <span class="font-bold text-foreground">{p.name}</span>
                  <Badge
                    variant={selectedPresetKey === p.key
                      ? "default"
                      : "outline"}
                  >
                    {p.width_mm}x{p.height_mm} mm
                  </Badge>
                </div>
                <p class="mt-1 text-muted-foreground">{p.description}</p>
              </button>
            {/each}
          </div>

          <div class="border-t border-border pt-3 space-y-2 text-xs">
            <span class="font-semibold text-foreground"
              >Calibração Fina (Deslocamento em mm):</span
            >
            <div class="grid grid-cols-2 gap-2">
              <label class="space-y-1">
                <span class="text-muted-foreground">Deslocamento X (mm)</span>
                <input
                  type="number"
                  step="0.5"
                  min="-20"
                  max="20"
                  data-testid="input-calibration-x"
                  bind:value={offsetXmm}
                  class="w-full rounded-md border border-input bg-background px-2 py-1 text-xs text-foreground"
                />
              </label>
              <label class="space-y-1">
                <span class="text-muted-foreground">Deslocamento Y (mm)</span>
                <input
                  type="number"
                  step="0.5"
                  min="-20"
                  max="20"
                  data-testid="input-calibration-y"
                  bind:value={offsetYmm}
                  class="w-full rounded-md border border-input bg-background px-2 py-1 text-xs text-foreground"
                />
              </label>
            </div>
            <p class="text-[11px] text-muted-foreground">
              Regra <code>@page</code> ativa:
              <code class="font-mono"
                >{activePreset.page_width_mm}mm × {activePreset.page_height_mm}mm</code
              >
            </p>
          </div>

          <div class="border-t border-border pt-3 space-y-2 text-xs">
            <span class="font-semibold text-foreground"
              >Elementos Visuais da Etiqueta:</span
            >
            <label class="flex items-center gap-2 cursor-pointer">
              <input
                type="checkbox"
                bind:checked={includeQr}
                class="rounded border-input text-primary"
              />
              <span>QR Code Vetorial (URL canônica)</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input
                type="checkbox"
                bind:checked={includeBarcode}
                class="rounded border-input text-primary"
              />
              <span>Código de Barras Code 128 linear</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input
                type="checkbox"
                bind:checked={includeModelName}
                class="rounded border-input text-primary"
              />
              <span>Nome do Modelo</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input
                type="checkbox"
                bind:checked={includeSerial}
                class="rounded border-input text-primary"
              />
              <span>Número de Série</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input
                type="checkbox"
                bind:checked={includeCompany}
                class="rounded border-input text-primary"
              />
              <span>Identificação da Locadora (Nome/Logo)</span>
            </label>
          </div>
          <!-- Grade de Seleção de Contêineres / Flight Cases -->
          {#if containers.length > 0}
            <div class="pt-2 border-t border-border space-y-1.5">
              <div class="flex items-center justify-between text-xs">
                <span class="font-semibold text-foreground">
                  Contêineres / Flight Cases ({selectedContainerIds.length} selecionados)
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  class="h-6 text-[11px]"
                  onclick={() => {
                    selectedContainerIds = containers.map(
                      (c) => c.container.id,
                    );
                  }}
                >
                  Selecionar todos ({containers.length})
                </Button>
              </div>
              <div
                class="max-h-36 overflow-y-auto rounded-md border border-border p-2 space-y-1 bg-background text-xs"
                data-testid="container-selection-list"
              >
                {#each containers as c (c.container.id)}
                  {@const isSelected = selectedContainerIds.includes(
                    c.container.id,
                  )}
                  <label
                    class="flex items-center justify-between p-1.5 rounded cursor-pointer transition-colors {isSelected
                      ? 'bg-primary/10'
                      : 'hover:bg-muted/40'}"
                  >
                    <div class="flex items-center gap-2">
                      <input
                        type="checkbox"
                        checked={isSelected}
                        onchange={() =>
                          toggleContainerSelection(c.container.id)}
                        class="rounded border-input text-primary"
                      />
                      <span class="font-mono font-bold text-foreground"
                        >{c.container.code}</span
                      >
                      <span class="text-muted-foreground truncate max-w-xs"
                        >{c.container.name}</span
                      >
                    </div>
                    <Badge variant="outline" class="text-[10px]">
                      {c.units_count}/{c.container.capacity} un
                    </Badge>
                  </label>
                {/each}
              </div>
            </div>
          {/if}
        </CardContent>
      </Card>

      <!-- Coluna 2: Seleção de Unidades -->
      <Card class="space-y-4 lg:col-span-2">
        <CardHeader class="pb-3">
          <div class="flex items-center justify-between">
            <div>
              <CardTitle class="flex items-center gap-2 text-base">
                <Boxes class="h-4 w-4 text-primary" />
                Unidades e Cases para Impressão ({totalLabelsSelected} etiqueta{totalLabelsSelected !==
                1
                  ? "s"
                  : ""})
              </CardTitle>
              <CardDescription class="text-xs">
                Filtre por lote recente ou modelo para gerar as etiquetas
                correspondentes.
              </CardDescription>
            </div>
            <div class="flex items-center gap-2">
              <Button
                variant="outline"
                size="sm"
                class="text-xs"
                onclick={selectAllFiltered}
              >
                <CheckSquare class="h-3.5 w-3.5 mr-1" />
                Todas ({filteredUnits.length})
              </Button>
              <Button
                variant="outline"
                size="sm"
                class="text-xs"
                onclick={deselectAll}
              >
                <Square class="h-3.5 w-3.5 mr-1" />
                Limpar
              </Button>
            </div>
          </div>
        </CardHeader>
        <CardContent class="space-y-3">
          <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label
                for="filter-labels-batch"
                class="block text-xs font-medium text-foreground mb-1"
              >
                Filtrar por Lote de Tombamento
              </label>
              <select
                id="filter-labels-batch"
                data-testid="select-filter-batch"
                bind:value={filterBatchId}
                onchange={() => {
                  useFullBatchPayload = Boolean(filterBatchId);
                  selectedUnitIds = [];
                }}
                class="w-full rounded-md border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
              >
                <option value="">Todos os lotes</option>
                {#each batches as b (b.batch.id)}
                  <option value={b.batch.id}>
                    {b.model_name} ({b.batch.quantity} un - {b.first_tag}..{b.last_tag})
                  </option>
                {/each}
              </select>
            </div>

            <div>
              <label
                for="filter-labels-model"
                class="block text-xs font-medium text-foreground mb-1"
              >
                Filtrar por Modelo
              </label>
              <select
                id="filter-labels-model"
                data-testid="select-filter-model"
                bind:value={filterModelId}
                class="w-full rounded-md border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
              >
                <option value="">Todos os modelos</option>
                {#each models as m (m.id)}
                  <option value={m.id}>{m.name}</option>
                {/each}
              </select>
            </div>
          </div>

          <!-- Grade de Seleção de Unidades -->
          <div
            class="max-h-60 overflow-y-auto rounded-md border border-border p-2 space-y-1 bg-background text-xs"
          >
            {#if filteredUnits.length === 0}
              <div class="py-6 text-center text-muted-foreground">
                Nenhuma unidade física encontrada com os filtros atuais.
              </div>
            {:else}
              {#each filteredUnits as item (item.unit.id)}
                {@const isSelected = selectedUnitIds.includes(item.unit.id)}
                <label
                  class="flex items-center justify-between p-1.5 rounded cursor-pointer transition-colors {isSelected
                    ? 'bg-primary/10'
                    : 'hover:bg-muted/40'}"
                >
                  <div class="flex items-center gap-2">
                    <input
                      type="checkbox"
                      checked={isSelected}
                      onchange={() => toggleUnitSelection(item.unit.id)}
                      class="rounded border-input text-primary"
                    />
                    <span class="font-mono font-bold text-foreground"
                      >{item.unit.patrimony_tag}</span
                    >
                    <span class="text-muted-foreground truncate max-w-xs"
                      >{item.model_name}</span
                    >
                  </div>
                  {#if item.unit.serial_number}
                    <span class="text-xs text-muted-foreground font-mono"
                      >SN: {item.unit.serial_number}</span
                    >
                  {/if}
                </label>
              {/each}
            {/if}
          </div>
          <!-- Grade de Seleção de Contêineres / Flight Cases -->
          {#if containers.length > 0}
            <div class="pt-2 border-t border-border space-y-1.5">
              <div class="flex items-center justify-between text-xs">
                <span class="font-semibold text-foreground">
                  Contêineres / Flight Cases ({selectedContainerIds.length} selecionados)
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  class="h-6 text-[11px]"
                  onclick={() => {
                    selectedContainerIds = containers.map(
                      (c) => c.container.id,
                    );
                  }}
                >
                  Selecionar todos ({containers.length})
                </Button>
              </div>
              <div
                class="max-h-36 overflow-y-auto rounded-md border border-border p-2 space-y-1 bg-background text-xs"
                data-testid="container-selection-list"
              >
                {#each containers as c (c.container.id)}
                  {@const isSelected = selectedContainerIds.includes(
                    c.container.id,
                  )}
                  <label
                    class="flex items-center justify-between p-1.5 rounded cursor-pointer transition-colors {isSelected
                      ? 'bg-primary/10'
                      : 'hover:bg-muted/40'}"
                  >
                    <div class="flex items-center gap-2">
                      <input
                        type="checkbox"
                        checked={isSelected}
                        onchange={() =>
                          toggleContainerSelection(c.container.id)}
                        class="rounded border-input text-primary"
                      />
                      <span class="font-mono font-bold text-foreground"
                        >{c.container.code}</span
                      >
                      <span class="text-muted-foreground truncate max-w-xs"
                        >{c.container.name}</span
                      >
                    </div>
                    <Badge variant="outline" class="text-[10px]">
                      {c.units_count}/{c.container.capacity} un
                    </Badge>
                  </label>
                {/each}
              </div>
            </div>
          {/if}
        </CardContent>
      </Card>
    </div>

    <!-- Área de Pré-visualização 1:1 e Impressão Real -->
    <div class="no-print mt-6">
      <h2
        class="flex items-center gap-2 text-base font-bold text-foreground mb-3"
      >
        <Eye class="h-5 w-5 text-primary" />
        Pré-visualização 1:1 ({activePreset.name})
      </h2>
    </div>

    <!-- Container Imprimível (visível na tela e na impressão) -->
    <div
      class="print-area rounded-xl border border-border bg-card p-6 overflow-x-auto shadow-sm"
      data-testid="printable-labels-container"
    >
      {#if calibrationMode}
        <div
          class="print-calibration-layer border border-dashed border-foreground p-2 text-xs text-foreground"
          style="width: {activePreset.page_width_mm}mm; height: {activePreset.page_height_mm}mm; box-sizing: border-box;"
        >
          <p class="font-bold">
            Página de Calibração EventRent — {activePreset.name}
          </p>
          <p>
            Página: {activePreset.page_width_mm} × {activePreset.page_height_mm}
            mm | Etiqueta: {activePreset.width_mm} × {activePreset.height_mm} mm |
            Deslocamento aplicado: X={offsetXmm}mm, Y={offsetYmm}mm
          </p>
          <p class="mt-1 text-muted-foreground">
            Margens: topo {activePreset.top_margin_mm} mm, esquerda
            {activePreset.left_margin_mm} mm | Grade: {activePreset.columns} col ×
            {activePreset.rows} lin
          </p>
        </div>
      {:else if loadingPayloads}
        <div class="py-12 text-center text-sm text-muted-foreground">
          Carregando payloads oficiais das etiquetas...
        </div>
      {:else if labelPayloads.length === 0}
        <div class="py-12 text-center text-sm text-muted-foreground">
          Nenhuma unidade ou case selecionado para visualização de etiquetas.
        </div>
      {:else}
        <div
          class="labels-grid print-calibration-layer flex flex-wrap gap-4 items-start"
          class:sheet-grid={activePreset.media_type === "sheet_a4"}
        >
          {#each labelPayloads as item, idx (`${item.kind}:${item.entity_id}`)}
            {@const cacheKey = `${item.kind}:${item.entity_id}`}
            {@const qrSvg = qrCache[cacheKey]}
            {@const barcodeSvg = barcodeCache[item.patrimony_tag]}
            {@const pos = computedPositions[idx]}

            <div
              class="label-card label-page-break flex flex-col justify-between border border-border bg-background p-2 rounded text-foreground overflow-hidden"
              data-testid="rendered-label-card"
              data-label-kind={item.kind}
              data-patrimony-tag={item.patrimony_tag}
              data-qr-text={item.qr_text}
              data-pos-x={pos?.x_mm ?? 0}
              data-pos-y={pos?.y_mm ?? 0}
              style="width: {activePreset.width_mm}mm; height: {activePreset.height_mm}mm; box-sizing: border-box;"
            >
              <!-- Cabeçalho da Etiqueta -->
              <div
                class="flex items-center justify-between gap-1 border-b border-border pb-1"
              >
                {#if includeCompany}
                  <div class="flex items-center gap-1 min-w-0">
                    {#if item.company_logo_url}
                      <img
                        src={item.company_logo_url}
                        alt={item.company_name}
                        class="h-3 w-auto object-contain shrink-0"
                      />
                    {/if}
                    <span
                      class="text-[9px] font-bold tracking-tight truncate uppercase"
                    >
                      {item.company_name}
                    </span>
                  </div>
                {/if}
                {#if includeModelName}
                  <span
                    class="text-[8px] text-muted-foreground truncate font-medium"
                  >
                    {item.model_name}
                  </span>
                {/if}
              </div>

              <!-- Corpo Central: QR Code e Código de Barras -->
              <div class="flex items-center justify-between gap-2 my-auto">
                {#if includeQr && qrSvg}
                  <div
                    class="h-14 w-14 shrink-0 flex items-center justify-center"
                  >
                    <!-- eslint-disable-next-line svelte/no-at-html-tags -->
                    {@html qrSvg}
                  </div>
                {/if}

                <div
                  class="flex-1 flex flex-col items-center justify-center overflow-hidden"
                >
                  {#if includeBarcode && barcodeSvg}
                    <div
                      class="w-full flex justify-center max-h-8 overflow-hidden"
                    >
                      <!-- eslint-disable-next-line svelte/no-at-html-tags -->
                      {@html barcodeSvg}
                    </div>
                  {/if}
                  <span
                    class="font-mono text-xs font-bold tracking-widest text-foreground mt-0.5"
                  >
                    {item.patrimony_tag}
                  </span>
                </div>
              </div>

              <!-- Rodapé da Etiqueta -->
              {#if includeSerial && item.serial_number}
                <div
                  class="text-[8px] text-muted-foreground font-mono text-center border-t border-border pt-0.5 truncate"
                >
                  S/N: {item.serial_number}
                </div>
              {:else if item.category_name}
                <div
                  class="text-[8px] text-muted-foreground text-center border-t border-border pt-0.5 truncate"
                >
                  {item.category_name}
                </div>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    </div>

    <!-- Histórico de Impressões (Oculto na impressão) -->
    <Card class="no-print mt-8">
      <CardHeader>
        <CardTitle class="flex items-center gap-2 text-base">
          <RotateCcw class="h-4 w-4 text-primary" />
          Histórico e Auditoria de Impressões
        </CardTitle>
        <CardDescription class="text-xs">
          Registro das últimas folhas e rolos de etiquetas disparados.
        </CardDescription>
      </CardHeader>
      <CardContent>
        {#if printLogs.length === 0}
          <div class="py-6 text-center text-xs text-muted-foreground">
            Nenhuma impressão registrada até o momento.
          </div>
        {:else}
          <div class="overflow-x-auto">
            <table
              class="w-full text-left text-xs"
              data-testid="table-print-logs"
            >
              <thead
                class="border-b border-border uppercase text-muted-foreground bg-muted/30"
              >
                <tr>
                  <th class="px-3 py-2">Data / Hora</th>
                  <th class="px-3 py-2">Total Impresso</th>
                  <th class="px-3 py-2">Operador</th>
                  <th class="px-3 py-2">Lote Vinculado</th>
                </tr>
              </thead>
              <tbody class="divide-y divide-border">
                {#each printLogs as l (l.id)}
                  <tr class="hover:bg-muted/20">
                    <td class="px-3 py-2 text-muted-foreground">
                      {new Date(l.printed_at).toLocaleString("pt-BR")}
                    </td>
                    <td class="px-3 py-2 font-semibold text-foreground">
                      <Badge variant="secondary"
                        >{l.total_printed} etiquetas</Badge
                      >
                    </td>
                    <td class="px-3 py-2 text-muted-foreground">
                      {l.printed_by}
                    </td>
                    <td class="px-3 py-2 font-mono text-muted-foreground">
                      {l.batch_id || "—"}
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

<style>
  @media print {
    :global(body) {
      background: transparent !important;
      padding: 0 !important;
      margin: 0 !important;
    }
    :global(header),
    :global(aside),
    :global(nav),
    .no-print {
      display: none !important;
    }
    .print-area {
      display: block !important;
      position: absolute;
      left: 0;
      top: 0;
      width: 100% !important;
      margin: 0 !important;
      padding: 0 !important;
      border: none !important;
      background: transparent !important;
      box-shadow: none !important;
    }
    .label-page-break {
      page-break-after: always;
      break-after: page;
    }
  }

  @page {
    margin: 0;
  }
</style>
