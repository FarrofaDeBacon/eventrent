<script lang="ts">
  import { onMount } from "svelte";
  import {
    ArrowRightLeft,
    Package,
    PackageOpen,
    Pencil,
    Plus,
    Trash2,
  } from "lucide-svelte";
  import { toast } from "svelte-sonner";
  import {
    appSession,
    getInventoryRepository,
    hasPermission,
    PERMISSIONS,
    type ContainerType,
    type EquipmentContainerWithCount,
    type EquipmentUnit,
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
  import { Dialog } from "$lib/ui/dialog";
  import { Input } from "$lib/ui/input";
  import InventoryNav from "$lib/components/inventory-nav.svelte";

  const repo = getInventoryRepository();

  let canManage = $derived(
    hasPermission(appSession.session, PERMISSIONS.INVENTORY_MANAGE),
  );

  let loading = $state(true);
  let error = $state<string | null>(null);

  let containers = $state<EquipmentContainerWithCount[]>([]);
  let warehouses = $state<Warehouse[]>([]);
  let warehouseFilter = $state("");
  let typeFilter = $state("");

  // Modal Novo / Editar Contêiner
  let formOpen = $state(false);
  let isEditing = $state(false);
  let editingId = $state<string | null>(null);
  let editingExpectedUpdatedAt = $state("");
  let formCode = $state("");
  let formName = $state("");
  let formType = $state<ContainerType>("flight_case");
  let formCapacity = $state(2);
  let formWarehouseId = $state("");
  let formNotes = $state("");
  let formSubmitting = $state(false);

  // Modal Transferir Contêiner
  let transferOpen = $state(false);
  let transferTarget = $state<EquipmentContainerWithCount | null>(null);
  let transferDestWarehouseId = $state("");
  let transferReason = $state("");
  let transferSubmitting = $state(false);

  // Modal Gerenciar Unidades do Contêiner
  let manageUnitsOpen = $state(false);
  let activeContainer = $state<EquipmentContainerWithCount | null>(null);
  let containerUnits = $state<EquipmentUnit[]>([]);
  let availableUnits = $state<EquipmentUnit[]>([]);
  let selectedUnitToPack = $state("");
  let packingSubmitting = $state(false);

  async function loadData() {
    loading = true;
    error = null;
    try {
      const [whList, cList] = await Promise.all([
        repo.listWarehouses(false).catch(() => []),
        repo.listContainers(warehouseFilter || undefined).catch(() => []),
      ]);
      warehouses = whList;
      containers = cList;
      if (whList.length > 0 && !formWarehouseId) {
        formWarehouseId = whList[0].id;
      }
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  function getContainerTypeLabel(type: ContainerType): string {
    switch (type) {
      case "flight_case":
        return "Flight Case";
      case "rack":
        return "Rack";
      case "bag":
        return "Bag / Mochila";
      case "pallet":
        return "Pallet";
      case "custom":
        return "Personalizado";
      default:
        return type;
    }
  }

  function openCreateModal() {
    isEditing = false;
    editingId = null;
    editingExpectedUpdatedAt = "";
    formCode = "";
    formName = "";
    formType = "flight_case";
    formCapacity = 2;
    formNotes = "";
    if (warehouses.length > 0) {
      formWarehouseId = warehouses[0].id;
    }
    formOpen = true;
  }

  function openEditModal(c: EquipmentContainerWithCount) {
    isEditing = true;
    editingId = c.container.id;
    editingExpectedUpdatedAt = c.container.updated_at;
    formCode = c.container.code;
    formName = c.container.name;
    formType = c.container.container_type;
    formCapacity = c.container.capacity;
    formWarehouseId = c.container.current_warehouse_id;
    formNotes = c.container.notes || "";
    formOpen = true;
  }

  async function handleSaveContainer() {
    if (!formName.trim()) {
      toast.error("Nome do contêiner é obrigatório.");
      return;
    }
    if (isEditing && !formCode.trim()) {
      toast.error("Código do contêiner é obrigatório ao editar.");
      return;
    }
    if (!formWarehouseId) {
      toast.error("Depósito é obrigatório.");
      return;
    }

    formSubmitting = true;
    const numCap =
      typeof formCapacity === "number"
        ? formCapacity
        : parseInt(String(formCapacity), 10);
    const validCap = isNaN(numCap) ? 0 : numCap;
    try {
      if (isEditing && editingId) {
        await repo.updateContainer(editingId, {
          expected_updated_at: editingExpectedUpdatedAt,
          code: formCode.trim(),
          name: formName.trim(),
          container_type: formType,
          capacity: validCap,
          current_warehouse_id: formWarehouseId,
          notes: formNotes.trim() || undefined,
        });
        toast.success("Contêiner atualizado com sucesso!");
      } else {
        await repo.createContainer({
          code: formCode.trim() || undefined,
          name: formName.trim(),
          container_type: formType,
          capacity: validCap,
          current_warehouse_id: formWarehouseId,
          notes: formNotes.trim() || undefined,
        });
        toast.success("Contêiner criado com sucesso!");
      }
      formOpen = false;
      await loadData();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      formSubmitting = false;
    }
  }

  async function handleDeleteContainer(c: EquipmentContainerWithCount) {
    if (c.units_count > 0) {
      toast.error(
        `Não é possível excluir: o contêiner contém ${c.units_count} unidades acondicionadas.`,
      );
      return;
    }
    if (!confirm(`Deseja realmente excluir o contêiner ${c.container.code}?`)) {
      return;
    }

    try {
      await repo.deleteContainer(c.container.id);
      toast.success("Contêiner excluído com sucesso.");
      await loadData();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
  }

  function openTransferModal(c: EquipmentContainerWithCount) {
    transferTarget = c;
    transferDestWarehouseId = "";
    transferReason = "";
    transferOpen = true;
  }

  async function handleTransferContainer() {
    if (!transferTarget || !transferDestWarehouseId) {
      toast.error("Selecione o depósito de destino.");
      return;
    }
    if (
      transferDestWarehouseId === transferTarget.container.current_warehouse_id
    ) {
      toast.error(
        "O depósito de destino deve ser diferente do depósito atual.",
      );
      return;
    }

    transferSubmitting = true;
    try {
      await repo.transferContainer({
        container_id: transferTarget.container.id,
        destination_warehouse_id: transferDestWarehouseId,
        reason: transferReason.trim() || undefined,
      });
      toast.success(
        `Contêiner e suas ${transferTarget.units_count} unidades transferidos com sucesso!`,
      );
      transferOpen = false;
      await loadData();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      transferSubmitting = false;
    }
  }

  async function openManageUnits(c: EquipmentContainerWithCount) {
    activeContainer = c;
    manageUnitsOpen = true;
    selectedUnitToPack = "";
    await reloadContainerUnits();
  }

  async function reloadContainerUnits() {
    if (!activeContainer) return;
    try {
      const [inContainer, allUnits] = await Promise.all([
        repo.listContainerUnits(activeContainer.container.id),
        repo.listEquipmentUnits({
          warehouse_id: activeContainer.container.current_warehouse_id,
          status: "available",
          limit: 200,
        }),
      ]);
      containerUnits = inContainer;
      // Disponíveis: aquelas que pertencem ao mesmo depósito e não estão empacotadas
      availableUnits = allUnits.items
        .map((i) => i.unit)
        .filter(
          (u) => !u.container_id && u.id !== activeContainer?.container.id,
        );
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
  }

  async function handlePackUnit() {
    if (!activeContainer || !selectedUnitToPack) return;
    packingSubmitting = true;
    try {
      await repo.assignUnitToContainer({
        unit_id: selectedUnitToPack,
        container_id: activeContainer.container.id,
      });
      toast.success("Unidade empacotada no contêiner.");
      selectedUnitToPack = "";
      await reloadContainerUnits();
      await loadData();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      packingSubmitting = false;
    }
  }

  async function handleUnpackUnit(unitId: string) {
    if (!activeContainer) return;
    packingSubmitting = true;
    try {
      await repo.assignUnitToContainer({
        unit_id: unitId,
        container_id: null,
      });
      toast.success("Unidade desempacotada com sucesso.");
      await reloadContainerUnits();
      await loadData();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      packingSubmitting = false;
    }
  }

  let filteredContainers = $derived(
    containers.filter((c) => {
      if (
        warehouseFilter &&
        c.container.current_warehouse_id !== warehouseFilter
      ) {
        return false;
      }
      if (typeFilter && c.container.container_type !== typeFilter) {
        return false;
      }
      return true;
    }),
  );

  onMount(() => {
    loadData();
  });
</script>

<div class="mx-auto max-w-7xl space-y-6 p-6">
  <!-- Cabeçalho -->
  <div class="flex flex-wrap items-center justify-between gap-4">
    <div>
      <h1
        class="flex items-center gap-2 text-2xl font-bold tracking-tight text-foreground"
      >
        <Package class="h-6 w-6 text-primary" />
        Gestão de Contêineres & Flight Cases
      </h1>
      <p class="text-sm text-muted-foreground">
        Acondicionamento físico de equipamentos e movimentação logística em
        grupo entre depósitos.
      </p>
    </div>

    <div class="flex items-center gap-2">
      {#if canManage}
        <Button onclick={openCreateModal} data-testid="btn-new-container">
          <Plus class="mr-2 h-4 w-4" />
          Novo Contêiner
        </Button>
      {/if}
    </div>
  </div>

  <InventoryNav />

  <!-- Filtros -->
  <div class="flex flex-wrap items-center gap-3">
    <div class="w-64">
      <select
        data-testid="filter-container-warehouse"
        bind:value={warehouseFilter}
        class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
      >
        <option value="">Todos os Depósitos</option>
        {#each warehouses as w (w.id)}
          <option value={w.id}>{w.name}</option>
        {/each}
      </select>
    </div>

    <div class="w-52">
      <select
        data-testid="filter-container-type"
        bind:value={typeFilter}
        class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
      >
        <option value="">Todos os Tipos</option>
        <option value="flight_case">Flight Case</option>
        <option value="rack">Rack</option>
        <option value="bag">Bag / Mochila</option>
        <option value="pallet">Pallet</option>
        <option value="custom">Personalizado</option>
      </select>
    </div>
  </div>

  {#if loading}
    <div
      class="rounded-xl border border-border bg-card p-12 text-center text-sm text-muted-foreground"
    >
      Carregando contêineres...
    </div>
  {:else if error}
    <div
      role="alert"
      class="rounded-xl border border-destructive/40 bg-destructive/10 p-6 text-sm text-destructive"
    >
      {error}
    </div>
  {:else if filteredContainers.length === 0}
    <div
      class="rounded-xl border border-border bg-card p-12 text-center text-sm text-muted-foreground"
    >
      Nenhum contêiner encontrado com os filtros selecionados.
    </div>
  {:else}
    <!-- Grade de Contêineres -->
    <div
      class="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3"
      data-testid="grid-containers"
    >
      {#each filteredContainers as c (c.container.id)}
        <Card class="flex flex-col justify-between">
          <CardHeader class="pb-3">
            <div class="flex items-start justify-between gap-2">
              <div>
                <span class="font-mono text-xs font-bold text-primary">
                  {c.container.code}
                </span>
                <CardTitle class="text-base mt-0.5"
                  >{c.container.name}</CardTitle
                >
              </div>
              <Badge variant="outline"
                >{getContainerTypeLabel(c.container.container_type)}</Badge
              >
            </div>
            <CardDescription class="text-xs">
              Depósito: <strong class="text-foreground"
                >{c.warehouse_name}</strong
              >
            </CardDescription>
          </CardHeader>

          <CardContent class="space-y-3 pb-3">
            <div
              class="flex items-center justify-between rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs"
            >
              <span class="text-muted-foreground">Ocupação / Capacidade:</span>
              <span class="font-semibold text-foreground">
                {c.units_count} / {c.container.capacity > 0
                  ? c.container.capacity
                  : "∞"} un
              </span>
            </div>

            {#if c.container.notes}
              <p class="text-xs text-muted-foreground line-clamp-2">
                {c.container.notes}
              </p>
            {/if}

            <div
              class="flex flex-wrap items-center gap-2 pt-2 border-t border-border"
            >
              <Button
                variant="outline"
                size="sm"
                class="flex-1 text-xs"
                onclick={() => openManageUnits(c)}
                data-testid={`btn-manage-units-${c.container.id}`}
              >
                <PackageOpen class="mr-1 h-3.5 w-3.5" />
                Itens ({c.units_count})
              </Button>

              {#if canManage}
                <Button
                  variant="outline"
                  size="sm"
                  class="text-xs"
                  onclick={() => openTransferModal(c)}
                  title="Transferir Contêiner"
                  data-testid={`btn-transfer-${c.container.id}`}
                >
                  <ArrowRightLeft class="h-3.5 w-3.5" />
                </Button>

                <Button
                  variant="outline"
                  size="sm"
                  class="text-xs"
                  onclick={() => openEditModal(c)}
                  title="Editar Contêiner"
                  data-testid={`btn-edit-${c.container.id}`}
                >
                  <Pencil class="h-3.5 w-3.5" />
                </Button>

                <Button
                  variant="outline"
                  size="sm"
                  class="text-xs text-destructive hover:bg-destructive/10"
                  onclick={() => handleDeleteContainer(c)}
                  title="Excluir Contêiner"
                  disabled={c.units_count > 0}
                  data-testid={`btn-delete-${c.container.id}`}
                >
                  <Trash2 class="h-3.5 w-3.5" />
                </Button>
              {/if}
            </div>
          </CardContent>
        </Card>
      {/each}
    </div>
  {/if}

  <!-- Modal Criar / Editar Contêiner -->
  {#if formOpen}
    <Dialog open={formOpen} onOpenChange={(open) => (formOpen = open)}>
      <div class="space-y-4 p-2">
        <h2 class="text-lg font-bold text-foreground">
          {isEditing ? "Editar Contêiner" : "Novo Contêiner / Case"}
        </h2>
        <div class="space-y-3">
          <div>
            <label
              for="form-container-code"
              class="block text-sm font-medium text-foreground mb-1"
            >
              Código Identificador *
            </label>
            <Input
              id="form-container-code"
              data-testid="input-container-code"
              placeholder="Ex: CASE-MOV-01"
              bind:value={formCode}
            />
          </div>

          <div>
            <label
              for="form-container-name"
              class="block text-sm font-medium text-foreground mb-1"
            >
              Nome Descritivo *
            </label>
            <Input
              id="form-container-name"
              data-testid="input-container-name"
              placeholder="Ex: Case Duplo Robe 7R #01"
              bind:value={formName}
            />
          </div>

          <div class="grid grid-cols-2 gap-3">
            <div>
              <label
                for="form-container-type"
                class="block text-sm font-medium text-foreground mb-1"
              >
                Tipo
              </label>
              <select
                id="form-container-type"
                data-testid="select-container-type"
                bind:value={formType}
                class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
              >
                <option value="flight_case">Flight Case</option>
                <option value="rack">Rack</option>
                <option value="bag">Bag / Mochila</option>
                <option value="pallet">Pallet</option>
                <option value="custom">Personalizado</option>
              </select>
            </div>

            <div>
              <label
                for="form-container-capacity"
                class="block text-sm font-medium text-foreground mb-1"
              >
                Capacidade (unidades)
              </label>
              <Input
                id="form-container-capacity"
                data-testid="input-container-capacity"
                type="number"
                min="1"
                bind:value={formCapacity}
              />
            </div>
          </div>

          <div>
            <label
              for="form-container-wh"
              class="block text-sm font-medium text-foreground mb-1"
            >
              Depósito Inicial *
            </label>
            <select
              id="form-container-wh"
              data-testid="select-container-warehouse"
              bind:value={formWarehouseId}
              class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
            >
              {#each warehouses as w (w.id)}
                <option value={w.id}>{w.name}</option>
              {/each}
            </select>
          </div>

          <div>
            <label
              for="form-container-notes"
              class="block text-sm font-medium text-foreground mb-1"
            >
              Observações
            </label>
            <Input
              id="form-container-notes"
              data-testid="input-container-notes"
              placeholder="Ex: Divisórias acolchoadas para 2 moving lights"
              bind:value={formNotes}
            />
          </div>
        </div>

        <div class="flex justify-end gap-2 pt-4 border-t border-border">
          <Button variant="outline" onclick={() => (formOpen = false)}>
            Cancelar
          </Button>
          <Button
            onclick={handleSaveContainer}
            disabled={formSubmitting}
            data-testid="btn-save-container"
          >
            {formSubmitting ? "Salvando..." : "Salvar Contêiner"}
          </Button>
        </div>
      </div>
    </Dialog>
  {/if}

  <!-- Modal Transferir Contêiner -->
  {#if transferOpen && transferTarget}
    <Dialog open={transferOpen} onOpenChange={(open) => (transferOpen = open)}>
      <div class="space-y-4 p-2">
        <h2 class="text-lg font-bold text-foreground">
          Transferir Contêiner: {transferTarget.container.code}
        </h2>
        <p class="text-xs text-muted-foreground">
          Ao transferir o contêiner, todas as {transferTarget.units_count} unidades
          acondicionadas nele serão transferidas para o novo depósito de forma atômica
          no livro-razão.
        </p>

        <div class="space-y-3">
          <div>
            <label
              for="transfer-dest-wh"
              class="block text-sm font-medium text-foreground mb-1"
            >
              Depósito de Destino *
            </label>
            <select
              id="transfer-dest-wh"
              data-testid="select-transfer-dest"
              bind:value={transferDestWarehouseId}
              class="w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
            >
              <option value="">Selecione o destino...</option>
              {#each warehouses as w (w.id)}
                {#if w.id !== transferTarget.container.current_warehouse_id}
                  <option value={w.id}>{w.name}</option>
                {/if}
              {/each}
            </select>
          </div>

          <div>
            <label
              for="transfer-reason"
              class="block text-sm font-medium text-foreground mb-1"
            >
              Motivo da Transferência
            </label>
            <Input
              id="transfer-reason"
              data-testid="input-transfer-reason"
              placeholder="Ex: Deslocamento para galpão do evento"
              bind:value={transferReason}
            />
          </div>
        </div>

        <div class="flex justify-end gap-2 pt-4 border-t border-border">
          <Button variant="outline" onclick={() => (transferOpen = false)}>
            Cancelar
          </Button>
          <Button
            onclick={handleTransferContainer}
            disabled={transferSubmitting || !transferDestWarehouseId}
            data-testid="btn-confirm-transfer"
          >
            {transferSubmitting ? "Transferindo..." : "Confirmar Transferência"}
          </Button>
        </div>
      </div>
    </Dialog>
  {/if}

  <!-- Modal Gerenciar Itens do Contêiner -->
  {#if manageUnitsOpen && activeContainer}
    <Dialog
      open={manageUnitsOpen}
      onOpenChange={(open) => (manageUnitsOpen = open)}
    >
      <div class="space-y-4 p-2">
        <div class="flex items-center justify-between">
          <div>
            <h2 class="text-lg font-bold text-foreground">
              Itens no Contêiner: {activeContainer.container.code}
            </h2>
            <p class="text-xs text-muted-foreground">
              Depósito Atual: {activeContainer.warehouse_name} | Ocupação: {containerUnits.length}
              / {activeContainer.container.capacity}
            </p>
          </div>
        </div>

        <!-- Seletor para Adicionar Unidade -->
        {#if canManage}
          <div
            class="rounded-lg border border-border bg-muted/20 p-3 space-y-2"
          >
            <span class="text-xs font-semibold text-foreground"
              >Acondicionar Nova Unidade Disponível:</span
            >
            <div class="flex gap-2">
              <select
                data-testid="select-unit-to-pack"
                bind:value={selectedUnitToPack}
                class="flex-1 rounded-md border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:outline-none focus:ring-2 focus:ring-primary"
              >
                <option value="">Selecione uma unidade deste depósito...</option
                >
                {#each availableUnits as u (u.id)}
                  <option value={u.id}
                    >{u.patrimony_tag}
                    {u.serial_number ? `(${u.serial_number})` : ""}</option
                  >
                {/each}
              </select>
              <Button
                size="sm"
                onclick={handlePackUnit}
                disabled={packingSubmitting || !selectedUnitToPack}
                data-testid="btn-pack-unit"
              >
                <Plus class="h-3.5 w-3.5 mr-1" />
                Acondicionar
              </Button>
            </div>
          </div>
        {/if}

        <!-- Lista de Unidades Acondicionadas -->
        <div class="max-h-64 overflow-y-auto space-y-2">
          {#if containerUnits.length === 0}
            <div class="py-6 text-center text-xs text-muted-foreground">
              Nenhuma unidade física dentro deste contêiner no momento.
            </div>
          {:else}
            {#each containerUnits as u (u.id)}
              <div
                class="flex items-center justify-between rounded-md border border-border p-2 bg-background text-xs"
              >
                <div>
                  <span class="font-mono font-bold text-foreground"
                    >{u.patrimony_tag}</span
                  >
                  {#if u.serial_number}
                    <span class="text-muted-foreground ml-1"
                      >({u.serial_number})</span
                    >
                  {/if}
                </div>
                {#if canManage}
                  <Button
                    variant="outline"
                    size="sm"
                    class="h-7 text-xs text-destructive hover:bg-destructive/10"
                    onclick={() => handleUnpackUnit(u.id)}
                    data-testid={`btn-unpack-${u.id}`}
                  >
                    Desempacotar
                  </Button>
                {/if}
              </div>
            {/each}
          {/if}
        </div>

        <div class="flex justify-end pt-3 border-t border-border">
          <Button
            variant="outline"
            onclick={() => (manageUnitsOpen = false)}
            data-testid="btn-close-manage-units"
          >
            Fechar
          </Button>
        </div>
      </div>
    </Dialog>
  {/if}
</div>
