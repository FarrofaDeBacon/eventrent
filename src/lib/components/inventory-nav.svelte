<script lang="ts">
  import { page } from "$app/state";
  import { Boxes, Layers, Package, Printer } from "lucide-svelte";

  const navItems = [
    { href: "/inventory", label: "Estoque & Depósitos", icon: Boxes },
    { href: "/inventory/batch-entry", label: "Entrada em Lote", icon: Layers },
    {
      href: "/inventory/containers",
      label: "Contêineres & Cases",
      icon: Package,
    },
    {
      href: "/inventory/labels",
      label: "Impressão de Etiquetas",
      icon: Printer,
    },
  ];
</script>

<nav
  class="flex border-b border-border space-x-1 overflow-x-auto"
  aria-label="Navegação do Módulo de Estoque"
>
  {#each navItems as item (item.href)}
    {@const active = page.url.pathname === item.href}
    <a
      href={item.href}
      class="inline-flex items-center gap-2 rounded-t-lg px-4 py-2.5 text-sm font-medium transition-colors border-b-2 whitespace-nowrap {active
        ? 'border-primary text-primary font-semibold'
        : 'border-transparent text-muted-foreground hover:text-foreground hover:border-border'}"
    >
      <item.icon class="h-4 w-4" />
      {item.label}
    </a>
  {/each}
</nav>
