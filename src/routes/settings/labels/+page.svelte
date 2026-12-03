<script lang="ts">
  import { onMount } from "svelte";
  import { toast } from "svelte-sonner";
  import {
    Tag,
    Save,
    ShieldAlert,
    Plus,
    Trash2,
    Star,
    Sparkles,
    Edit3,
    AlertTriangle,
  } from "lucide-svelte";
  import {
    appSession,
    getInventoryRepository,
    hasPermission,
    PERMISSIONS,
    type LabelFieldName,
    type LabelLayoutField,
    type LabelTemplate,
    type MediaType,
    type PreviewNextLabelCodeResult,
  } from "$lib/data";
  import {
    Card,
    CardHeader,
    CardTitle,
    CardDescription,
    CardContent,
  } from "$lib/ui/card";
  import { Badge } from "$lib/ui/badge";
  import { Button } from "$lib/ui/button";
  import { Input } from "$lib/ui/input";
  import { LoadingState } from "$lib/ui";

  const repo = getInventoryRepository();

  let canManageSettings = $derived(
    hasPermission(appSession.session, PERMISSIONS.SETTINGS_MANAGE),
  );
  let canManageTemplates = $derived(
    hasPermission(appSession.session, PERMISSIONS.INVENTORY_MANAGE),
  );

  let loading = $state(true);
  let savingSettings = $state(false);

  // Configurações globais da empresa (tenant_setting)
  let defaultPattern = $state("{PREFIXO}{SEQ:6}");
  let defaultPrefix = $state("EQ");
  let settingsUpdatedAt = $state<string | null>(null);

  // Simulador / pré-visualização do próximo código (sem reservar contador)
  let sampleCatCode = $state("");
  let sampleModelCode = $state("");
  let previewResult = $state<PreviewNextLabelCodeResult | null>(null);
  let previewError = $state<string | null>(null);

  // CRUD de Modelos de Etiqueta (label_template)
  let templates = $state<LabelTemplate[]>([]);
  let showTemplateForm = $state(false);
  let editingTemplate = $state<LabelTemplate | null>(null);
  let savingTemplate = $state(false);

  let tplName = $state("");
  let tplDescription = $state("");
  let tplMediaType = $state<MediaType>("roll");
  let tplWidthMm = $state("50");
  let tplHeightMm = $state("30");
  let tplColumns = $state("1");
  let tplRows = $state("1");
  let tplTopMarginMm = $state("0");
  let tplLeftMarginMm = $state("0");
  let tplIncludeQr = $state(true);
  let tplIncludeBarcode = $state(true);
  let tplIncludeLogo = $state(false);
  let tplIncludeModelName = $state(true);
  let tplIncludeSerial = $state(true);
  let tplIsDefault = $state(false);
  let tplSelectedFields = $state<LabelFieldName[]>([
    "company_name",
    "model_name",
    "qr_code",
    "barcode",
    "patrimony_tag",
  ]);

  const CLOSED_FIELD_OPTIONS: Array<{ value: LabelFieldName; label: string }> =
    [
      { value: "patrimony_tag", label: "Etiqueta / Patrimônio" },
      { value: "model_name", label: "Nome do Modelo" },
      { value: "category_name", label: "Categoria" },
      { value: "serial_number", label: "Número de Série" },
      { value: "company_name", label: "Nome da Locadora" },
      { value: "company_logo", label: "Logotipo da Locadora" },
      { value: "qr_code", label: "QR Code (ER1:<etiqueta>)" },
      { value: "barcode", label: "Código de Barras Code 128" },
      { value: "container_code", label: "Código do Case" },
      { value: "batch_code", label: "Código do Lote" },
    ];

  const PATTERN_TOKENS = [
    { token: "{PREFIXO}", desc: "Prefixo da empresa" },
    { token: "{CAT}", desc: "Código curto da categoria" },
    { token: "{MODELO}", desc: "Código curto do modelo" },
    { token: "{ANO}", desc: "Ano (4 dígitos)" },
    { token: "{SEQ:4}", desc: "Sequência 4 dígitos" },
    { token: "{SEQ:6}", desc: "Sequência 6 dígitos" },
  ];

  async function loadAll() {
    loading = true;
    try {
      const [settings, tplList] = await Promise.all([
        repo.getLabelSettings(),
        repo.listLabelTemplates().catch(() => []),
      ]);
      defaultPattern = settings.default_pattern;
      defaultPrefix = settings.default_prefix;
      settingsUpdatedAt = settings.updated_at ?? null;
      templates = tplList;
      await refreshPreview();
    } catch (err) {
      toast.error(
        err instanceof Error
          ? err.message
          : "Erro ao carregar configurações de etiquetas.",
      );
    } finally {
      loading = false;
    }
  }

  async function refreshPreview() {
    previewError = null;
    try {
      const res = await repo.previewNextLabelCode({
        pattern: defaultPattern.trim() || null,
        prefix: defaultPrefix.trim().toUpperCase() || null,
        category_code_override: sampleCatCode.trim().toUpperCase() || null,
        model_code_override: sampleModelCode.trim().toUpperCase() || null,
      });
      previewResult = res;
    } catch (err) {
      previewResult = null;
      previewError = err instanceof Error ? err.message : String(err);
    }
  }

  $effect(() => {
    void defaultPattern;
    void defaultPrefix;
    void sampleCatCode;
    void sampleModelCode;
    if (!loading) {
      void refreshPreview();
    }
  });

  function insertToken(token: string) {
    if (!canManageSettings) return;
    defaultPattern = `${defaultPattern}${token}`;
  }

  async function handleSaveSettings(e: SubmitEvent) {
    e.preventDefault();
    if (!canManageSettings || savingSettings) return;

    savingSettings = true;
    try {
      const updated = await repo.updateLabelSettings({
        expected_updated_at: settingsUpdatedAt,
        default_pattern: defaultPattern.trim(),
        default_prefix: defaultPrefix.trim().toUpperCase(),
      });
      defaultPattern = updated.default_pattern;
      defaultPrefix = updated.default_prefix;
      settingsUpdatedAt = updated.updated_at ?? null;
      await refreshPreview();
      toast.success("Configurações globais de etiquetas salvas com sucesso.");
    } catch (err) {
      toast.error(
        err instanceof Error
          ? err.message
          : "Erro ao salvar configurações de etiquetas.",
      );
    } finally {
      savingSettings = false;
    }
  }

  function openNewTemplateForm() {
    editingTemplate = null;
    tplName = "";
    tplDescription = "";
    tplMediaType = "roll";
    tplWidthMm = "50";
    tplHeightMm = "30";
    tplColumns = "1";
    tplRows = "1";
    tplTopMarginMm = "0";
    tplLeftMarginMm = "0";
    tplIncludeQr = true;
    tplIncludeBarcode = true;
    tplIncludeLogo = false;
    tplIncludeModelName = true;
    tplIncludeSerial = true;
    tplIsDefault = templates.length === 0;
    tplSelectedFields = [
      "company_name",
      "model_name",
      "qr_code",
      "barcode",
      "patrimony_tag",
    ];
    showTemplateForm = true;
  }

  function openEditTemplateForm(tpl: LabelTemplate) {
    editingTemplate = tpl;
    tplName = tpl.name;
    tplDescription = tpl.description ?? "";
    tplMediaType = tpl.media_type;
    tplWidthMm = String(tpl.width_mm);
    tplHeightMm = String(tpl.height_mm);
    tplColumns = String(tpl.columns);
    tplRows = String(tpl.rows);
    tplTopMarginMm = String(tpl.top_margin_mm);
    tplLeftMarginMm = String(tpl.left_margin_mm);
    tplIncludeQr = tpl.include_qr;
    tplIncludeBarcode = tpl.include_barcode;
    tplIncludeLogo = tpl.include_logo;
    tplIncludeModelName = tpl.include_model_name;
    tplIncludeSerial = tpl.include_serial_number;
    tplIsDefault = tpl.is_default;
    tplSelectedFields =
      tpl.layout_fields.length > 0
        ? tpl.layout_fields.map((f) => f.field)
        : ["company_name", "model_name", "qr_code", "barcode", "patrimony_tag"];
    showTemplateForm = true;
  }

  function toggleField(field: LabelFieldName) {
    if (tplSelectedFields.includes(field)) {
      tplSelectedFields = tplSelectedFields.filter((f) => f !== field);
    } else {
      tplSelectedFields = [...tplSelectedFields, field];
    }
  }

  function buildClosedLayoutFields(
    widthMm: number,
    heightMm: number,
    selected: LabelFieldName[],
  ): LabelLayoutField[] {
    const safeW = Math.max(10, Math.min(300, widthMm));
    const safeH = Math.max(10, Math.min(300, heightMm));
    const innerW = Math.max(6, safeW - 4);
    const stepY = Math.max(
      3,
      Math.min(5, (safeH - 4) / Math.max(1, selected.length)),
    );

    return selected.map((field, idx) => ({
      field,
      x_mm: 2,
      y_mm: Math.min(safeH - 2, 1.5 + idx * stepY),
      width_mm: Math.min(safeW, innerW),
      height_mm: Math.min(safeH, 4),
      font_size_pt: field === "patrimony_tag" ? 9 : 7,
      align: field === "patrimony_tag" ? "center" : "left",
      bold: field === "patrimony_tag" || field === "company_name",
    }));
  }

  async function handleSaveTemplate(e: SubmitEvent) {
    e.preventDefault();
    if (!canManageTemplates || savingTemplate) return;

    const width = Number(tplWidthMm);
    const height = Number(tplHeightMm);
    const columns = Number.parseInt(tplColumns, 10) || 1;
    const rows = Number.parseInt(tplRows, 10) || 1;
    const topMargin = Number(tplTopMarginMm) || 0;
    const leftMargin = Number(tplLeftMarginMm) || 0;

    if (!Number.isFinite(width) || !Number.isFinite(height)) {
      toast.error("Informe largura e altura válidas em milímetros (10 a 300).");
      return;
    }

    const layout_fields = buildClosedLayoutFields(
      width,
      height,
      tplSelectedFields,
    );

    savingTemplate = true;
    try {
      if (editingTemplate) {
        await repo.updateLabelTemplate(editingTemplate.id, {
          expected_updated_at: editingTemplate.updated_at,
          name: tplName.trim(),
          description: tplDescription.trim() || null,
          media_type: tplMediaType,
          width_mm: width,
          height_mm: height,
          columns,
          rows,
          top_margin_mm: topMargin,
          left_margin_mm: leftMargin,
          include_qr: tplIncludeQr,
          include_barcode: tplIncludeBarcode,
          barcode_type: tplIncludeBarcode ? "code128" : "none",
          include_logo: tplIncludeLogo,
          include_model_name: tplIncludeModelName,
          include_serial_number: tplIncludeSerial,
          layout_fields,
          is_default: tplIsDefault,
        });
        toast.success("Modelo de etiqueta atualizado.");
      } else {
        await repo.createLabelTemplate({
          name: tplName.trim(),
          description: tplDescription.trim() || null,
          media_type: tplMediaType,
          width_mm: width,
          height_mm: height,
          columns,
          rows,
          top_margin_mm: topMargin,
          left_margin_mm: leftMargin,
          include_qr: tplIncludeQr,
          include_barcode: tplIncludeBarcode,
          barcode_type: tplIncludeBarcode ? "code128" : "none",
          include_logo: tplIncludeLogo,
          include_model_name: tplIncludeModelName,
          include_serial_number: tplIncludeSerial,
          layout_fields,
          is_default: tplIsDefault,
        });
        toast.success("Modelo de etiqueta criado.");
      }
      showTemplateForm = false;
      editingTemplate = null;
      templates = await repo.listLabelTemplates();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      savingTemplate = false;
    }
  }

  async function handleSetDefaultTemplate(tpl: LabelTemplate) {
    if (!canManageTemplates) return;
    try {
      await repo.updateLabelTemplate(tpl.id, {
        expected_updated_at: tpl.updated_at,
        name: tpl.name,
        description: tpl.description ?? null,
        media_type: tpl.media_type,
        width_mm: tpl.width_mm,
        height_mm: tpl.height_mm,
        columns: tpl.columns,
        rows: tpl.rows,
        horizontal_pitch_mm: tpl.horizontal_pitch_mm ?? undefined,
        vertical_pitch_mm: tpl.vertical_pitch_mm ?? undefined,
        top_margin_mm: tpl.top_margin_mm,
        left_margin_mm: tpl.left_margin_mm,
        include_qr: tpl.include_qr,
        include_barcode: tpl.include_barcode,
        barcode_type: tpl.barcode_type,
        include_logo: tpl.include_logo,
        include_model_name: tpl.include_model_name,
        include_serial_number: tpl.include_serial_number,
        layout_fields: tpl.layout_fields,
        is_default: true,
      });
      templates = await repo.listLabelTemplates();
      toast.success(`Modelo '${tpl.name}' definido como padrão.`);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleDeleteTemplate(tpl: LabelTemplate) {
    if (!canManageTemplates) return;
    try {
      await repo.deleteLabelTemplate(tpl.id);
      templates = await repo.listLabelTemplates();
      toast.success(`Modelo '${tpl.name}' excluído.`);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
  }

  onMount(() => {
    void loadAll();
  });
</script>

<div class="mx-auto max-w-5xl space-y-6 p-6">
  <div class="flex flex-wrap items-center justify-between gap-4">
    <div>
      <h1
        class="flex items-center gap-2 text-2xl font-bold tracking-tight text-foreground"
      >
        <Tag class="h-6 w-6 text-primary" />
        Configurações de Etiquetas &amp; Patrimônio
      </h1>
      <p class="mt-1 text-sm text-muted-foreground">
        Defina o padrão global de numeração patrimonial da empresa e gerencie
        modelos de etiquetas (lista fechada de campos, sem HTML/CSS livre).
      </p>
    </div>
    <Button variant="outline" href="/inventory/labels">
      Abrir Impressão de Etiquetas
    </Button>
  </div>

  {#if loading}
    <LoadingState message="Carregando configurações de etiquetas..." />
  {:else}
    {#if !canManageSettings}
      <div
        class="flex items-center gap-3 rounded-lg border border-border bg-muted/40 p-4 text-sm text-muted-foreground"
      >
        <ShieldAlert class="h-5 w-5 shrink-0 text-primary" />
        <span>
          Você está em modo somente leitura para o padrão global. Apenas perfis
          com permissão <code>settings:manage</code> podem salvar alterações.
        </span>
      </div>
    {/if}

    <!-- 1. Padrão Global da Empresa -->
    <Card>
      <CardHeader>
        <CardTitle class="text-base">
          Padrão Global de Código Patrimonial
        </CardTitle>
        <CardDescription>
          Usado quando o modelo e a categoria do equipamento não definem padrão
          próprio. Hierarquia: lote → modelo → categoria (ou pai) → empresa.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <form onsubmit={handleSaveSettings} class="space-y-5">
          <div class="grid gap-4 md:grid-cols-2">
            <div class="space-y-1.5">
              <label
                for="label-default-pattern"
                class="text-sm font-medium text-foreground"
              >
                Padrão padrão da empresa *
              </label>
              <Input
                id="label-default-pattern"
                data-testid="input-label-default-pattern"
                bind:value={defaultPattern}
                disabled={!canManageSettings}
                placeholder="{'{PREFIXO}'}{'{SEQ:6}'}"
                required
              />
              <div class="flex flex-wrap gap-1.5 pt-1">
                {#each PATTERN_TOKENS as tk (tk.token)}
                  <button
                    type="button"
                    disabled={!canManageSettings}
                    onclick={() => insertToken(tk.token)}
                    title={tk.desc}
                    class="rounded border border-border bg-muted/50 px-2 py-0.5 font-mono text-[11px] text-foreground hover:bg-muted disabled:opacity-50"
                  >
                    {tk.token}
                  </button>
                {/each}
              </div>
            </div>

            <div class="space-y-1.5">
              <label
                for="label-default-prefix"
                class="text-sm font-medium text-foreground"
              >
                Prefixo padrão ({"{PREFIXO}"}) *
              </label>
              <Input
                id="label-default-prefix"
                data-testid="input-label-default-prefix"
                bind:value={defaultPrefix}
                disabled={!canManageSettings}
                maxlength={8}
                placeholder="EQ"
                required
              />
              <p class="text-xs text-muted-foreground">
                1 a 8 letras maiúsculas ou dígitos (A-Z, 0-9). Ex.:
                <code>EQ</code>, <code>EVR</code>, <code>LUZ</code>.
              </p>
            </div>
          </div>

          <!-- Simulador de Pré-visualização (sem reservar contador) -->
          <div
            class="rounded-lg border border-border bg-muted/30 p-4 space-y-3"
          >
            <div
              class="flex items-center gap-2 text-xs font-semibold text-foreground"
            >
              <Sparkles class="h-4 w-4 text-primary" />
              Pré-visualização do próximo código (não consome o contador)
            </div>

            <div class="grid gap-3 sm:grid-cols-2">
              <div class="space-y-1">
                <label
                  for="preview-sample-cat"
                  class="text-xs text-muted-foreground"
                >
                  Código curto de categoria para simular {"{CAT}"} (opcional)
                </label>
                <Input
                  id="preview-sample-cat"
                  data-testid="input-preview-sample-cat"
                  bind:value={sampleCatCode}
                  maxlength={8}
                  placeholder="Ex.: ILUM"
                />
              </div>
              <div class="space-y-1">
                <label
                  for="preview-sample-model"
                  class="text-xs text-muted-foreground"
                >
                  Código curto de modelo para simular {"{MODELO}"} (opcional)
                </label>
                <Input
                  id="preview-sample-model"
                  data-testid="input-preview-sample-model"
                  bind:value={sampleModelCode}
                  maxlength={8}
                  placeholder="Ex.: PLI"
                />
              </div>
            </div>

            {#if previewError}
              <div
                role="alert"
                data-testid="label-preview-error"
                class="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
              >
                <AlertTriangle class="h-4 w-4 shrink-0 mt-0.5" />
                <span>{previewError}</span>
              </div>
            {:else if previewResult}
              <div
                data-testid="label-preview-result"
                class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-primary/30 bg-primary/10 px-4 py-2.5 text-sm"
              >
                <div>
                  <span class="text-xs text-muted-foreground">
                    Próximo código gerado:
                  </span>
                  <span
                    class="ml-2 font-mono text-base font-bold text-primary"
                    data-testid="label-preview-next-code"
                  >
                    {previewResult.next_code}
                  </span>
                </div>
                <div
                  class="flex items-center gap-2 text-xs text-muted-foreground"
                >
                  <span>Contador:</span>
                  <code
                    class="rounded bg-background px-1.5 py-0.5 font-mono text-foreground"
                  >
                    {previewResult.counter_key}
                  </code>
                  <span>(seq. #{previewResult.next_sequence})</span>
                </div>
              </div>
            {/if}
          </div>

          {#if canManageSettings}
            <div class="flex justify-end">
              <Button
                type="submit"
                disabled={savingSettings}
                data-testid="btn-save-label-settings"
              >
                <Save class="mr-2 h-4 w-4" />
                {savingSettings
                  ? "Salvando..."
                  : "Salvar configurações de etiquetas"}
              </Button>
            </div>
          {/if}
        </form>
      </CardContent>
    </Card>

    <!-- 2. Modelos de Etiquetas (label_template) -->
    <Card>
      <CardHeader class="flex flex-row items-center justify-between gap-4">
        <div>
          <CardTitle class="text-base">
            Modelos de Etiqueta (Presets Físicos)
          </CardTitle>
          <CardDescription>
            Cadastre formatos de rolo térmico ou folha A4 com campos da lista
            fechada e defina o modelo padrão da empresa.
          </CardDescription>
        </div>
        {#if canManageTemplates}
          <Button
            size="sm"
            onclick={openNewTemplateForm}
            data-testid="btn-new-label-template"
          >
            <Plus class="mr-1.5 h-4 w-4" />
            Novo modelo
          </Button>
        {/if}
      </CardHeader>
      <CardContent class="space-y-4">
        {#if showTemplateForm && canManageTemplates}
          <form
            onsubmit={handleSaveTemplate}
            data-testid="form-label-template"
            class="rounded-xl border border-border bg-muted/20 p-4 space-y-4"
          >
            <h3 class="text-sm font-semibold text-foreground">
              {editingTemplate
                ? `Editar modelo "${editingTemplate.name}"`
                : "Novo modelo de etiqueta"}
            </h3>

            <div class="grid gap-3 md:grid-cols-3">
              <div class="space-y-1 md:col-span-2">
                <label
                  for="tpl-name"
                  class="text-xs font-medium text-foreground"
                >
                  Nome do modelo *
                </label>
                <Input
                  id="tpl-name"
                  data-testid="input-tpl-name"
                  bind:value={tplName}
                  placeholder="Ex.: Rolo Térmico 50x30 mm"
                  required
                />
              </div>

              <div class="space-y-1">
                <label
                  for="tpl-media"
                  class="text-xs font-medium text-foreground"
                >
                  Tipo de mídia
                </label>
                <select
                  id="tpl-media"
                  data-testid="select-tpl-media"
                  bind:value={tplMediaType}
                  class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground"
                >
                  <option value="roll">Rolo térmico</option>
                  <option value="sheet_a4">Folha A4 (Pimaco)</option>
                </select>
              </div>

              <div class="space-y-1">
                <label for="tpl-w" class="text-xs font-medium text-foreground">
                  Largura (mm) *
                </label>
                <Input
                  id="tpl-w"
                  type="number"
                  step="0.1"
                  min="10"
                  max="300"
                  bind:value={tplWidthMm}
                  required
                />
              </div>

              <div class="space-y-1">
                <label for="tpl-h" class="text-xs font-medium text-foreground">
                  Altura (mm) *
                </label>
                <Input
                  id="tpl-h"
                  type="number"
                  step="0.1"
                  min="10"
                  max="300"
                  bind:value={tplHeightMm}
                  required
                />
              </div>

              <div class="grid grid-cols-2 gap-2">
                <div class="space-y-1">
                  <label
                    for="tpl-cols"
                    class="text-xs font-medium text-foreground"
                  >
                    Colunas
                  </label>
                  <Input
                    id="tpl-cols"
                    type="number"
                    min="1"
                    max="20"
                    bind:value={tplColumns}
                  />
                </div>
                <div class="space-y-1">
                  <label
                    for="tpl-rows"
                    class="text-xs font-medium text-foreground"
                  >
                    Linhas
                  </label>
                  <Input
                    id="tpl-rows"
                    type="number"
                    min="1"
                    max="50"
                    bind:value={tplRows}
                  />
                </div>
              </div>

              <div class="space-y-1 md:col-span-3">
                <label
                  for="tpl-desc"
                  class="text-xs font-medium text-foreground"
                >
                  Descrição (texto simples)
                </label>
                <Input
                  id="tpl-desc"
                  bind:value={tplDescription}
                  placeholder="Ex.: Etiqueta padrão para equipamentos de iluminação"
                />
              </div>
            </div>

            <div class="space-y-2 border-t border-border pt-3">
              <span class="text-xs font-semibold text-foreground">
                Campos incluídos (lista fechada):
              </span>
              <div class="grid gap-2 sm:grid-cols-2 md:grid-cols-3 text-xs">
                {#each CLOSED_FIELD_OPTIONS as opt (opt.value)}
                  <label class="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={tplSelectedFields.includes(opt.value)}
                      onchange={() => toggleField(opt.value)}
                      class="rounded border-input text-primary"
                    />
                    <span>{opt.label}</span>
                  </label>
                {/each}
              </div>
            </div>

            <div class="flex flex-wrap items-center justify-between gap-3 pt-2">
              <label class="flex items-center gap-2 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  bind:checked={tplIsDefault}
                  class="rounded border-input text-primary"
                />
                <span>Definir como modelo padrão da empresa</span>
              </label>

              <div class="flex items-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onclick={() => {
                    showTemplateForm = false;
                    editingTemplate = null;
                  }}
                >
                  Cancelar
                </Button>
                <Button
                  type="submit"
                  size="sm"
                  disabled={savingTemplate}
                  data-testid="btn-save-label-template"
                >
                  {savingTemplate ? "Salvando..." : "Salvar modelo"}
                </Button>
              </div>
            </div>
          </form>
        {/if}

        {#if templates.length === 0}
          <p class="py-6 text-center text-sm text-muted-foreground">
            Nenhum modelo personalizado cadastrado ainda. Os presets comerciais
            continuam disponíveis na tela de impressão.
          </p>
        {:else}
          <div class="space-y-2" data-testid="label-templates-list">
            {#each templates as tpl (tpl.id)}
              <div
                class="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border bg-card p-3.5 text-sm"
              >
                <div class="space-y-0.5">
                  <div class="flex items-center gap-2">
                    <span class="font-semibold text-foreground">
                      {tpl.name}
                    </span>
                    {#if tpl.is_default}
                      <Badge variant="default">Padrão</Badge>
                    {/if}
                    <Badge variant="outline">
                      {tpl.media_type === "roll" ? "Rolo" : "Folha A4"} •
                      {tpl.width_mm}×{tpl.height_mm} mm
                    </Badge>
                  </div>
                  {#if tpl.description}
                    <p class="text-xs text-muted-foreground">
                      {tpl.description}
                    </p>
                  {/if}
                  <p class="text-[11px] text-muted-foreground">
                    Campos: {tpl.layout_fields.map((f) => f.field).join(", ") ||
                      "padrão"}
                  </p>
                </div>

                {#if canManageTemplates}
                  <div class="flex items-center gap-1.5">
                    {#if !tpl.is_default}
                      <Button
                        variant="outline"
                        size="sm"
                        onclick={() => handleSetDefaultTemplate(tpl)}
                        data-testid={`btn-set-default-${tpl.id}`}
                      >
                        <Star class="mr-1 h-3.5 w-3.5" />
                        Definir padrão
                      </Button>
                    {/if}
                    <Button
                      variant="ghost"
                      size="icon"
                      onclick={() => openEditTemplateForm(tpl)}
                      aria-label={`Editar ${tpl.name}`}
                    >
                      <Edit3 class="h-4 w-4" />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon"
                      onclick={() => handleDeleteTemplate(tpl)}
                      aria-label={`Excluir ${tpl.name}`}
                    >
                      <Trash2 class="h-4 w-4 text-destructive" />
                    </Button>
                  </div>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
      </CardContent>
    </Card>
  {/if}
</div>
