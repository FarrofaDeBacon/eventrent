# ADR-0021: Reconstrução das Tabelas `equipment_unit` e `stock_movement` na Migração `0012` (Adendo ao ADR-0011)

## Status

Aceito (Fase 2E-rev2 — Adendo formal ao ADR-0011)

## Contexto

A migração `0012_labels_and_batches.sql` introduz lotes de tombamento (`unit_batch`) e contêineres físicos (`equipment_container`) vinculados às unidades físicas (`equipment_unit`) através das colunas `batch_id` e `container_id`.

A regra de isolamento multitenant do EventRent exige que toda referência entre entidades de domínio utilize **chaves estrangeiras compostas** incluindo `tenant_id`:

- `FOREIGN KEY (tenant_id, batch_id) REFERENCES unit_batch(tenant_id, id) ON DELETE RESTRICT`
- `FOREIGN KEY (tenant_id, container_id) REFERENCES equipment_container(tenant_id, id) ON DELETE RESTRICT`

No SQLite, a instrução `ALTER TABLE equipment_unit ADD COLUMN ...` aceita apenas restrições `REFERENCES` de coluna única (`REFERENCES tabela(id)`), não suportando a declaração de chaves estrangeiras compostas `(tenant_id, col)`. Uma FK de coluna única permitiria que uma unidade do Tenant A referencie um lote ou contêiner pertencente ao Tenant B.

Além disso, a tabela filha `stock_movement` (criada na migração congelada `0011_inventory.sql`) possui FK composta apontando para `equipment_unit(tenant_id, id)` e triggers append-only (`trg_stock_movement_no_update` e `trg_stock_movement_no_delete`). Com `PRAGMA foreign_keys = ON` ativo na conexão de migração, reconstruir `equipment_unit` exige copiar e recriar `stock_movement` em ordem filha → pai → filha.

## Decisões

1. **Procedimento Seguro de Reconstrução (mesmo padrão validado pelo ADR-0011 / Migração `0005`)**:
   - Copiar integralmente os dados existentes de `stock_movement` para `_mig_stock_movement` e de `equipment_unit` para `_mig_equipment_unit`.
   - Remover `stock_movement` (liberando a referência filha e seus triggers) e em seguida remover `equipment_unit`.
   - Recriar `equipment_unit` com todas as colunas originais da `0011` acrescidas de `batch_id TEXT` e `container_id TEXT`, declarando FKs compostas multitenant com `ON DELETE RESTRICT`.
   - Restaurar 100% dos registros de `_mig_equipment_unit` (com `batch_id = NULL, container_id = NULL`), remover a tabela temporária e recriar todos os 4 índices originais mais os 2 índices parciais novos (`idx_equipment_unit_tenant_batch` e `idx_equipment_unit_tenant_container`).
   - Recriar `stock_movement`, restaurar 100% dos registros de `_mig_stock_movement`, remover a tabela temporária e recriar todos os índices e triggers append-only (`trg_stock_movement_no_update` e `trg_stock_movement_no_delete`).

2. **Eliminação de `ON DELETE SET NULL` em FKs Compostas**:
   - Em SQLite e PostgreSQL, `ON DELETE SET NULL` em uma FK composta `(tenant_id, col)` tenta zerar também `tenant_id` (que é `NOT NULL`) ou entra em conflito com triggers de imutabilidade (como em `stock_movement`).
   - Todas as FKs compostas da `0012` — incluindo `unit_batch(tenant_id, supplier_id)`, `equipment_unit(tenant_id, supplier_id)` e `stock_movement(tenant_id, equipment_unit_id)` — passam a utilizar **`ON DELETE RESTRICT`**.

3. **Simplificação de Estado em `equipment_container`**:
   - Remove-se a coluna redundante `active` de `equipment_container`, mantendo exclusivamente `status` (`'active' | 'decommissioned'`) e `deleted_at` para evitar representações concorrentes de inatividade.

## Verificação Obrigatória

A preservação integral de dados, índices, triggers e integridade referencial é provada pelo teste automatizado em banco SQLite real em arquivo `test_migration_0012_rebuilds_and_preserves_existing_inventory_data` em `crates/store-sqlite/src/lib.rs`, validando:

- Migração `0001..0011` → inserção de unidades em todos os 5 estados operacionais + 1 unidade excluída logicamente, movimentos de múltiplos tipos e saldos → aplicação da `0012`.
- Igualdade exata de linhas, IDs e valores de todas as colunas antes e depois.
- `PRAGMA foreign_key_check` vazio e `PRAGMA integrity_check = ok`.
- Presença de 100% dos índices e triggers pré-existentes em `sqlite_master`.
- Persistência do bloqueio `ABORT` nos triggers append-only de `stock_movement`.
