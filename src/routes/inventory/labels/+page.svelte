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
    DEFAULT_COMPANY_NAME,
    getCatalogRepository,
    getInventoryRepository,
    type EquipmentModel,
    type EquipmentUnitDetails,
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

  const repo = getInventoryRepository();
  const catalogRepo = getCatalogRepository();

  let loading = $state(true);
  let error = $state<string | null>(null);

  // Dados carregados
  let models = $state<EquipmentModel[]>([]);
  let batches = $state<UnitBatchDetails[]>([]);
  let units = $state<EquipmentUnitDetails[]>([]);
  let printLogs = $state<LabelPrintLog[]>([]);

  // Filtros de Seleção
  let filterBatchId = $state<string>("");
  let filterModelId = $state<string>("");
  let selectedUnitIds = $state<string[]>([]);

  // Presets Comerciais Suportados
  type PresetKey = "roll_50x30" | "roll_100x50" | "pimaco_6180" | "pimaco_6182";

  interface PresetConfig {
    key: PresetKey;
    name: string;
    description: string;
    media_type: "roll" | "sheet_a4";
    width_mm: number;
    height_mm: number;
    columns: number;
    rows: number;
  }

  const PRESETS: Record<PresetKey, PresetConfig> = {
    roll_50x30: {
      key: "roll_50x30",
      name: "Rolo 50x30 mm",
      description:
        "Bobina térmica contínua (Zebra, Argox, Elgin) para cabos e microfones",
      media_type: "roll",
      width_mm: 50,
      height_mm: 30,
      columns: 1,
      rows: 1,
    },
    roll_100x50: {
      key: "roll_100x50",
      name: "Rolo 100x50 mm",
      description:
        "Bobina térmica contínua para moving lights, cases e caixas acústicas",
      media_type: "roll",
      width_mm: 100,
      height_mm: 50,
      columns: 1,
      rows: 1,
    },
    pimaco_6180: {
      key: "pimaco_6180",
      name: "Pimaco 6180 (A4)",
      description:
        "Folha A4: 30 etiquetas (3 colunas x 10 linhas, 66,7 x 25,4 mm)",
      media_type: "sheet_a4",
      width_mm: 66.7,
      height_mm: 25.4,
      columns: 3,
      rows: 10,
    },
    pimaco_6182: {
      key: "pimaco_6182",
      name: "Pimaco 6182 (A4)",
      description:
        "Folha A4: 14 etiquetas (2 colunas x 7 linhas, 101,6 x 38,1 mm)",
      media_type: "sheet_a4",
      width_mm: 101.6,
      height_mm: 38.1,
      columns: 2,
      rows: 7,
    },
  };

  let selectedPresetKey = $state<PresetKey>("roll_50x30");
  let activePreset = $derived(PRESETS[selectedPresetKey]);

  // Opções Visuais do Modelo
  let includeQr = $state(true);
  let includeBarcode = $state(true);
  let includeModelName = $state(true);
  let includeSerial = $state(true);
  let includeCompany = $state(true);

  // Cache de QR Codes SVG gerados via IPC
  let qrCache = $state<Record<string, string>>({});
  let barcodeCache = $state<Record<string, string>>({});

  async function loadData() {
    loading = true;
    error = null;
    try {
      const urlBatchId = page.url.searchParams.get("batch_id") || "";

      const [mRes, bList, uList, logs] = await Promise.all([
        catalogRepo
          .listEquipmentModels({ limit: 500 })
          .catch(() => ({ items: [] })),
        repo.listUnitBatches({ limit: 100 }).catch(() => []),
        repo.listEquipmentUnits({ limit: 500 }).catch(() => ({ items: [] })),
        repo.listLabelPrintLogs(30).catch(() => []),
      ]);

      models = mRes.items.map((i) => i.model);
      batches = bList;
      units = uList.items;
      printLogs = logs;

      if (urlBatchId) {
        filterBatchId = urlBatchId;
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

  // Atualiza cache de QR Codes e Barcodes para unidades selecionadas
  $effect(() => {
    const toRender = selectedUnits;
    if (toRender.length > 0) {
      generateCodesForUnits(toRender);
    }
  });

  async function generateCodesForUnits(list: EquipmentUnitDetails[]) {
    const newQr = { ...qrCache };
    const newBarcode = { ...barcodeCache };

    for (const item of list) {
      const tag = item.unit.patrimony_tag;
      const unitId = item.unit.id;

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

      // QR Code (Backend Rust IPC)
      if (!newQr[unitId]) {
        try {
          const payload = `eventrent://unit/${item.unit.tenant_id}/${unitId}?tag=${tag}`;
          const svg = await repo.generateQrCodeSvg(payload);
          newQr[unitId] = svg;
        } catch {
          // fallback
        }
      }
    }

    qrCache = newQr;
    barcodeCache = newBarcode;
  }

  let selectedUnits = $derived(
    units.filter((u) => selectedUnitIds.includes(u.unit.id)),
  );

  function toggleUnitSelection(id: string) {
    if (selectedUnitIds.includes(id)) {
      selectedUnitIds = selectedUnitIds.filter((x) => x !== id);
    } else {
      selectedUnitIds = [...selectedUnitIds, id];
    }
  }

  function selectAllFiltered() {
    selectedUnitIds = filteredUnits.map((u) => u.unit.id);
  }

  function deselectAll() {
    selectedUnitIds = [];
  }

  async function handlePrint() {
    if (selectedUnitIds.length === 0) {
      toast.error("Selecione pelo menos uma unidade para impressão.");
      return;
    }

    try {
      await repo.recordLabelPrintLog({
        template_id: undefined,
        unit_ids: selectedUnitIds,
        batch_id: filterBatchId || undefined,
        total_printed: selectedUnitIds.length,
      });

      // Recarrega histórico
      printLogs = await repo.listLabelPrintLogs(30).catch(() => []);
      toast.success(
        `${selectedUnitIds.length} etiquetas registradas no histórico!`,
      );

      // Aciona impressão nativa
      setTimeout(() => {
        window.print();
      }, 100);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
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
        onclick={handlePrint}
        disabled={selectedUnitIds.length === 0}
        data-testid="btn-print-labels"
      >
        <Printer class="mr-2 h-4 w-4" />
        Imprimir {selectedUnitIds.length} Etiqueta{selectedUnitIds.length !== 1
          ? "s"
          : ""}
      </Button>
    </div>
  </div>

  <div class="no-print">
    <InventoryNav />
  </div>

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
            {#each Object.values(PRESETS) as p (p.key)}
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
              <span>Identificação da Locadora ({DEFAULT_COMPANY_NAME})</span>
            </label>
          </div>
        </CardContent>
      </Card>

      <!-- Coluna 2: Seleção de Unidades -->
      <Card class="space-y-4 lg:col-span-2">
        <CardHeader class="pb-3">
          <div class="flex items-center justify-between">
            <div>
              <CardTitle class="flex items-center gap-2 text-base">
                <Boxes class="h-4 w-4 text-primary" />
                Unidades para Impressão ({selectedUnitIds.length} selecionadas)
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
      {#if selectedUnits.length === 0}
        <div class="py-12 text-center text-sm text-muted-foreground">
          Nenhuma unidade selecionada para visualização de etiquetas.
        </div>
      {:else}
        <div
          class="labels-grid flex flex-wrap gap-4 items-start"
          class:sheet-grid={activePreset.media_type === "sheet_a4"}
        >
          {#each selectedUnits as u (u.unit.id)}
            {@const qrSvg = qrCache[u.unit.id]}
            {@const barcodeSvg = barcodeCache[u.unit.patrimony_tag]}

            <div
              class="label-card label-page-break flex flex-col justify-between border border-border bg-background p-2 rounded text-foreground overflow-hidden"
              style="width: {activePreset.width_mm}mm; height: {activePreset.height_mm}mm; box-sizing: border-box;"
            >
              <!-- Cabeçalho da Etiqueta -->
              <div
                class="flex items-center justify-between gap-1 border-b border-border pb-1"
              >
                {#if includeCompany}
                  <span
                    class="text-[9px] font-bold tracking-tight truncate uppercase"
                  >
                    {DEFAULT_COMPANY_NAME}
                  </span>
                {/if}
                {#if includeModelName}
                  <span
                    class="text-[8px] text-muted-foreground truncate font-medium"
                  >
                    {u.model_name}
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
                    {u.unit.patrimony_tag}
                  </span>
                </div>
              </div>

              <!-- Rodapé da Etiqueta -->
              {#if includeSerial && u.unit.serial_number}
                <div
                  class="text-[8px] text-muted-foreground font-mono text-center border-t border-border pt-0.5 truncate"
                >
                  S/N: {u.unit.serial_number}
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
