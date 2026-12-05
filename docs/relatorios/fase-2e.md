# Relatório de Entrega — Fase 2E / 2E-rev2: Esquemas de Etiquetas, Tombamento em Lote, Contêineres e Impressão

**Branch**: `fase-2e-etiquetas`  
**Pull Request**: [#15](https://github.com/FarrofaDeBacon/eventrent/pull/15) (**Rascunho / Draft**, `isDraft: true`)

---

## 0. Governança e Regras da Revisão

- O **PR #15** permanece em estado de **Rascunho (Draft)** (`isDraft: true`, `state: OPEN`).
- Nenhum merge, nenhuma tag e nenhuma saída de rascunho foram executados pelo agente nesta revisão (**Fase 2E-rev2**).
- As migrações `0001` a `0011` permaneceram intocadas; apenas a migração `0012_labels_and_batches.sql` (ainda exclusiva desta branch) foi ajustada e provada com dados reais.

---

## 1. Mapa Real de Tabelas e Comandos (Nomes Exatos no Código)

### Tabelas da Migração `0012_labels_and_batches.sql`
- `patrimony_counter` (`tenant_id`, `counter_key`, `last_number`, `updated_at`)
- `unit_batch` (`id`, `tenant_id`, `request_id`, `equipment_model_id`, `supplier_id`, `invoice_number`, `acquisition_date`, `warranty_expires_at`, `total_cost_cents`, `cost_price_cents`, `quantity`, `prefix_applied`, `notes`, `created_at`, `created_by`) — **todas as FKs compostas com `ON DELETE RESTRICT`**, `UNIQUE (tenant_id, request_id)`
- `equipment_container` (`id`, `tenant_id`, `code`, `name`, `container_type`, `status`, `capacity`, `current_warehouse_id`, `notes`, `created_at`, `updated_at`, `deleted_at`, `created_by`) — **coluna redundante `active` removida** (mantidos apenas `status` em `('active', 'decommissioned')` e `deleted_at`)
- `equipment_unit` (reconstruída preservando dados e adicionando `batch_id` e `container_id` com FKs compostas `(tenant_id, supplier_id)`, `(tenant_id, batch_id)` e `(tenant_id, container_id)` todas com `ON DELETE RESTRICT`)
- `stock_movement` (reconstruída preservando dados, índices e triggers append-only, com FK composta `(tenant_id, equipment_unit_id)` em `ON DELETE RESTRICT`)
- `equipment_category` e `equipment_model` (colunas `label_code` e `label_pattern` com `CHECK`)
- `label_template` (sem `custom_css`; com `layout_fields_json TEXT NOT NULL DEFAULT '[]'` em lista fechada e `CHECK` de dimensões `10..=300` mm)
- `label_print_log` (com `reprint_of`, `CHECK (total_printed >= 1 AND total_printed <= 500)`, FKs compostas `ON DELETE RESTRICT` e triggers append-only `trg_label_print_log_no_update` e `trg_label_print_log_no_delete`)
- Configurações globais em `tenant_setting` (migração `0007`): chaves `labels.default_pattern` (padrão `"{PREFIXO}{SEQ:6}"`) e `labels.default_prefix` (padrão `"EQ"`).

### Comandos Tauri IPC (`src-tauri/src/commands/inventory.rs`) — 110 comandos totais no app
- Lotes: `preview_batch_units`, `create_unit_batch`, `list_unit_batches`, `get_unit_batch`
- Contêineres: `create_container`, `update_container`, `delete_container`, `list_containers`, `get_container`, `list_container_units`, `transfer_container`, `assign_unit_to_container`
- Modelos, Configurações e Impressão: `create_label_template`, `update_label_template`, `delete_label_template`, `list_label_templates`, `get_default_label_template`, `record_label_print_log`, `list_label_print_logs`, `generate_qr_code_svg`, **`get_label_payloads`**, **`get_label_settings`**, **`update_label_settings`**, **`preview_next_label_code`**

---

## 2. Evidências da Revisão Fase 2E-rev2 (`R1` a `R4`)

### R1 — Migração `0012` Provada, ADR-0021, `ON DELETE RESTRICT` e Remoção de `equipment_container.active`

- **ADR-0021**: criado em `docs/decisions/0021-reconstrucao-migracao-0012.md` (adendo ao ADR-0011) justificando a reconstrução de `equipment_unit` e `stock_movement` para introdução de FKs compostas multitenant com `ON DELETE RESTRICT`.
- **FKs compostas**: todas as ocorrências de `ON DELETE SET NULL` em FKs compostas (`unit_batch.supplier_id`, `equipment_unit.supplier_id` e `stock_movement.equipment_unit_id`) foram substituídas por `ON DELETE RESTRICT`.
- **`equipment_container`**: removida a coluna redundante `active`, preservando apenas `status` (`active` | `decommissioned`) e `deleted_at`.

<!-- prettier-ignore -->
<!-- snippet: crates/store-sqlite/migrations/0012_labels_and_batches.sql:57-130 -->
```sql
-- 4. Contêineres e Flight Cases (equipment_container)
CREATE TABLE equipment_container (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    container_type TEXT NOT NULL CHECK (container_type IN ('flight_case', 'rack', 'bag', 'pallet', 'custom')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'decommissioned')),
    capacity INTEGER NOT NULL DEFAULT 1 CHECK (capacity >= 1),
    current_warehouse_id TEXT NOT NULL,
    notes TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    created_by TEXT,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, current_warehouse_id) REFERENCES warehouse(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (created_by) REFERENCES app_user(id) ON DELETE SET NULL,
    UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX idx_equipment_container_tenant_code
    ON equipment_container (tenant_id, code)
    WHERE deleted_at IS NULL;

CREATE INDEX idx_equipment_container_tenant_warehouse
    ON equipment_container (tenant_id, current_warehouse_id)
    WHERE deleted_at IS NULL;

-- 5. Vínculo de Unidade Física com Lote e Contêiner via FKs Compostas Multitenant (equipment_unit)
-- Reconstrução segura preservando dados existentes de equipment_unit e stock_movement (mesmo padrão da migração 0005),
-- garantindo FKs compostas (tenant_id, batch_id) e (tenant_id, container_id) com ON DELETE RESTRICT (sem ON DELETE SET NULL).
CREATE TABLE _mig_stock_movement AS SELECT * FROM stock_movement;
CREATE TABLE _mig_equipment_unit AS SELECT * FROM equipment_unit;

DROP TABLE stock_movement;
DROP TABLE equipment_unit;

CREATE TABLE equipment_unit (
    id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    equipment_model_id TEXT NOT NULL,
    warehouse_id TEXT NOT NULL,
    patrimony_tag TEXT NOT NULL,
    serial_number TEXT,
    status TEXT NOT NULL DEFAULT 'available' CHECK (status IN ('available', 'maintenance', 'damaged', 'lost', 'decommissioned')),
    physical_condition TEXT NOT NULL DEFAULT 'good' CHECK (physical_condition IN ('new', 'good', 'fair', 'poor', 'damaged')),
    notes TEXT,
    acquisition_date TEXT,
    warranty_expires_at TEXT,
    acquisition_cost_cents INTEGER CHECK (acquisition_cost_cents IS NULL OR acquisition_cost_cents >= 0),
    supplier_id TEXT,
    invoice_number TEXT,
    origin TEXT NOT NULL DEFAULT 'own' CHECK (origin IN ('own', 'third_party')),
    return_by TEXT,
    usage_hours INTEGER NOT NULL DEFAULT 0 CHECK (usage_hours >= 0),
    location_note TEXT,
    batch_id TEXT,
    container_id TEXT,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    created_by TEXT,
    FOREIGN KEY (tenant_id) REFERENCES tenant(id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, equipment_model_id) REFERENCES equipment_model(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, warehouse_id) REFERENCES warehouse(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, supplier_id) REFERENCES customer(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, batch_id) REFERENCES unit_batch(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, container_id) REFERENCES equipment_container(tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (created_by) REFERENCES app_user(id) ON DELETE SET NULL,
    UNIQUE (tenant_id, id)
);

```

- **Teste real de migração com dados (`0001..0011` → `0012` em arquivo SQLite real)**:
  `tests::test_migration_0012_rebuilds_and_preserves_existing_inventory_data` cria um banco em arquivo temporário, aplica as migrações `0001..0011`, insere tenant, role, usuário, fornecedor, depósito, categoria, modelo, 5 unidades nos 5 estados (`available`, `maintenance`, `damaged`, `lost`, `decommissioned`) + 1 unidade excluída logicamente, 5 movimentos de tipos diferentes e saldo em `stock_balance`, captura snapshots completos de dados e de `sqlite_master` (`index` e `trigger`), aplica `0012_labels_and_batches.sql` e prova:
  1. Preservação integral de todas as 6 unidades, 5 movimentos e saldo (`assert_eq!` coluna a coluna).
  2. `PRAGMA foreign_key_check` vazio e `PRAGMA integrity_check == "ok"`.
  3. Diferença de conjuntos `schema_before.difference(&schema_after)` vazia: 100% dos índices e triggers pré-existentes sobreviveram.
  4. Triggers append-only de `stock_movement` continuam abortando `UPDATE` e `DELETE`.
  5. FKs compostas com `ON DELETE RESTRICT` bloqueiam `DELETE` em fornecedor e unidade referenciados.

<!-- prettier-ignore -->
<!-- snippet: crates/store-sqlite/src/lib.rs:11417-11515 -->
```rust
        let schema_before: std::collections::BTreeSet<(String, String)> = sqlx::query_as::<_, (String, String)>(
            "SELECT type, name FROM sqlite_master WHERE type IN ('index', 'trigger') AND name NOT LIKE 'sqlite_autoindex_%'",
        )
        .fetch_all(&pool).await.unwrap().into_iter().collect();

        // 5. Aplica a migração 0012 no mesmo banco com dados reais
        sqlx::raw_sql(include_str!("../migrations/0012_labels_and_batches.sql"))
            .execute(&pool)
            .await
            .expect("apply 0012 with existing data");

        // 6. Verifica preservação integral de linhas, IDs e todas as colunas
        let units_after = fetch_units_snapshot(&pool).await;
        let movs_after = fetch_movs_snapshot(&pool).await;
        let bal_after: (String, i64, i64, i64) = sqlx::query_as(
            "SELECT id, quantity_on_hand, quantity_maintenance, min_quantity FROM stock_balance WHERE id = 'sb_m12'",
        )
        .fetch_one(&pool).await.unwrap();

        assert_eq!(
            units_before, units_after,
            "Todas as 6 unidades e colunas devem ser preservadas na 0012"
        );
        assert_eq!(
            movs_before, movs_after,
            "Todos os 5 movimentos e colunas devem ser preservados na 0012"
        );
        assert_eq!(
            bal_before, bal_after,
            "Saldo stock_balance deve permanecer intacto após a 0012"
        );

        let non_null_new_cols: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM equipment_unit WHERE batch_id IS NOT NULL OR container_id IS NOT NULL",
        )
        .fetch_one(&pool).await.unwrap();
        assert_eq!(non_null_new_cols, 0);

        // 7. PRAGMA foreign_key_check vazio e PRAGMA integrity_check = ok
        let fk_violations = sqlx::query("PRAGMA foreign_key_check;")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(
            fk_violations.is_empty(),
            "PRAGMA foreign_key_check deve retornar vazio"
        );

        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check;")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(integrity, "ok", "PRAGMA integrity_check deve retornar ok");

        // 8. Compara sqlite_master antes e depois: TODOS os índices e triggers pré-existentes sobreviveram
        let schema_after: std::collections::BTreeSet<(String, String)> = sqlx::query_as::<_, (String, String)>(
            "SELECT type, name FROM sqlite_master WHERE type IN ('index', 'trigger') AND name NOT LIKE 'sqlite_autoindex_%'",
        )
        .fetch_all(&pool).await.unwrap().into_iter().collect();

        let missing: Vec<_> = schema_before.difference(&schema_after).collect();
        assert!(
            missing.is_empty(),
            "Nenhum índice ou trigger existente antes da 0012 pode desaparecer: ausentes = {:?}",
            missing
        );

        // 9. Triggers append-only de stock_movement continuam abortando UPDATE e DELETE
        let upd_mov_err =
            sqlx::query("UPDATE stock_movement SET reason = 'adulterado' WHERE id = 'mv_1'")
                .execute(&pool)
                .await;
        assert!(
            upd_mov_err.is_err(),
            "trg_stock_movement_no_update deve continuar abortando UPDATE"
        );

        let del_mov_err = sqlx::query("DELETE FROM stock_movement WHERE id = 'mv_1'")
            .execute(&pool)
            .await;
        assert!(
            del_mov_err.is_err(),
            "trg_stock_movement_no_delete deve continuar abortando DELETE"
        );

        // 10. ON DELETE RESTRICT em FKs compostas impede apagar fornecedor ou unidade referenciada
        let del_sup_err = sqlx::query("DELETE FROM customer WHERE id = 'sup_m12'")
            .execute(&pool)
            .await;
        assert!(del_sup_err.is_err(), "FK composta equipment_unit(tenant_id, supplier_id) ON DELETE RESTRICT deve bloquear DELETE");

        let del_unit_err = sqlx::query("DELETE FROM equipment_unit WHERE id = 'u_m12_1'")
            .execute(&pool)
            .await;
        assert!(del_unit_err.is_err(), "FK composta stock_movement(tenant_id, equipment_unit_id) ON DELETE RESTRICT deve bloquear DELETE");

        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(db_path.with_extension("db-wal"));
```

---

### R2.1 — Comando `get_label_payloads` e Integração em `/inventory/labels`

- Implementado no core (`CoreServices::get_label_payloads`), comando Tauri `get_label_payloads`, registro em `COMMAND_REGISTRY`, fixture `src/lib/data/fixtures/contracts/get_label_payloads.json`, schema Zod `LabelPayloadItemSchema` e repositórios Tauri/Mock.
- Autorização: `inventory:read`. Não expõe nenhum dado financeiro.
- Aceita `unit_ids`, `batch_id` e/ou `container_ids` e retorna por etiqueta: `kind` (`unit` | `container`), `entity_id`, `patrimony_tag`, `model_name`, `category_name`, `serial_number`, `company_name`, `company_logo_url` (públicos do branding do tenant) e `qr_text` exato (`"ER1:<etiqueta>"`).
- A página `src/routes/inventory/labels/+page.svelte` agora consome `get_label_payloads` diretamente, suportando seleção combinada de unidades, lotes completos (`?batch_id=...`) e flight cases (`?container_ids=...`).

<!-- prettier-ignore -->
<!-- snippet: crates/core/src/services/inventory.rs:3165-3220 -->
```rust
    /// Monta os payloads públicos canônicos para impressão de etiquetas de unidades,
    /// lotes completos e/ou contêineres (cases), sem expor nenhum dado financeiro.
    pub async fn get_label_payloads(
        &self,
        session: &SessionInfo,
        input: &GetLabelPayloadsInput,
    ) -> Result<Vec<LabelPayloadItem>> {
        self.check_session_and_permission(session, PERM_INVENTORY_READ)?;

        // 1. Resolve identidade pública da locadora (nome + logo)
        let branding = self
            .stores
            .branding
            .get_by_tenant_id(&session.tenant_id)
            .await?;
        let (company_name, company_logo_url) = match branding {
            Some(b) => (b.company_name, b.logo_url),
            None => {
                let tenant_name = self
                    .stores
                    .tenants
                    .find_by_id(&session.tenant_id)
                    .await?
                    .map(|t| t.name)
                    .unwrap_or_else(|| "EventRent".to_string());
                (tenant_name, None)
            }
        };

        let mut units: Vec<EquipmentUnit> = Vec::new();
        let mut seen_unit_ids = std::collections::HashSet::<String>::new();

        // 2. Unidades de um lote (se informado)
        if let Some(ref raw_batch_id) = input.batch_id {
            let batch_id = raw_batch_id.trim();
            if !batch_id.is_empty() {
                let _batch = self
                    .stores
                    .inventory
                    .find_unit_batch_by_id(&session.tenant_id, batch_id)
                    .await?
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "Lote de tombamento '{batch_id}' não encontrado."
                        ))
                    })?;

                let batch_units = self
                    .stores
                    .inventory
                    .list_units(
                        &session.tenant_id,
                        &EquipmentUnitFilter {
                            batch_id: Some(batch_id.to_string()),
                            limit: Some(MAX_PRINT_LOG_UNIT_IDS),
                            ..Default::default()
```

- **Teste comprobatório**: `eventrent-store-sqlite`: `tests::test_r2_1_get_label_payloads_units_batch_containers_and_isolation` (`ok`) — valida payloads de lote + contêiner, deduplicação por `unit_ids`, `qr_text = "ER1:..."` e rejeição (`NotFound`) para unidades, lotes e contêineres de outro tenant.

---

### R2.2 — `Configurações > Etiquetas`, Permissões, Hierarquia e Edição no Catálogo

- **Permissão escolhida e documentada no ADR-0019 (Seção 6)**:
  - Leitura das configurações globais (`get_label_settings`) e rota `/settings/labels`: **`settings:read`**.
  - Edição das configurações globais (`update_label_settings`): **`settings:manage`**.
  - Pré-visualização do próximo código (`preview_next_label_code`, sem reservar contador): **`inventory:read`** ou **`settings:read`**.
  - Gestão de modelos físicos (`label_template`): **`inventory:manage`** (escritas) e **`inventory:read`** (leituras).
- **Persistência**: chaves `labels.default_pattern` (padrão `"{PREFIXO}{SEQ:6}"`) e `labels.default_prefix` (padrão `"EQ"`) em `tenant_setting`, com concorrência otimista (`expected_updated_at`) e auditoria transacional (`settings:update_labels`).
- **Hierarquia efetiva**: `override do lote` → `equipment_model.label_pattern` → `equipment_category.label_pattern` (subindo ancestrais até a raiz) → `tenant_setting` (`labels.default_pattern` + `labels.default_prefix`). Padrão com `{CAT}` ou `{MODELO}` sem `label_code` definido retorna erro explícito `CoreError::Validation`.
- **Telas entregues**:
  - `src/routes/settings/labels/+page.svelte` (vinculada na sidebar e no Ctrl+K): edição do padrão/prefixo global, simulador ao vivo do próximo código (sem consumir contador) e CRUD completo de `label_template` com lista fechada de campos e definição de padrão.
  - `src/routes/catalog/categories/+page.svelte`: criação e edição de `label_code` e `label_pattern` por categoria com pré-visualização ao vivo.
  - `src/lib/components/catalog-model-form.svelte` (`/catalog/new` e `/catalog/[id]`): edição de `label_code` e `label_pattern` por modelo com pré-visualização ao vivo.

<!-- prettier-ignore -->
<!-- snippet: crates/core/src/services/inventory.rs:3380-3495 -->
```rust
    }

    /// Atualiza o padrão global e prefixo padrão de etiquetas da empresa em `tenant_setting`
    /// com concorrência otimista (`expected_updated_at`) e registro em `audit_log`.
    /// Exige permissão `settings:manage`.
    pub async fn update_label_settings(
        &self,
        session: &SessionInfo,
        input: &UpdateLabelSettingsInput,
    ) -> Result<LabelSettings> {
        self.check_session_and_permission(session, PERM_SETTINGS_MANAGE)?;

        let parsed = LabelPattern::parse(&input.default_pattern)?;
        let prefix = validate_label_code(&input.default_prefix.trim().to_uppercase())?;

        let session_clone = session.clone();
        let expected = input.expected_updated_at.clone();
        let pattern_str = parsed.raw.clone();
        let prefix_str = prefix.clone();

        self.run_transaction(|stores| {
            let session = session_clone.clone();
            let expected = expected.clone();
            let pattern_str = pattern_str.clone();
            let prefix_str = prefix_str.clone();
            Box::pin(async move {
                let current =
                    load_label_settings_from_store(stores.settings(), &session.tenant_id).await?;
                if let Some(ref exp) = expected {
                    if current.updated_at.as_deref() != Some(exp.as_str()) {
                        return Err(CoreError::Conflict(
                            "As configurações de etiquetas foram alteradas por outro usuário. Recarregue e tente novamente."
                                .to_string(),
                        ));
                    }
                } else if current.updated_at.is_some() {
                    // Se o registro já foi salvo antes e o cliente não enviou expected_updated_at,
                    // aceitamos apenas se None for explícito (compatibilidade), mas se enviou valor divergente, conflita acima.
                }

                let now = Utc::now().to_rfc3339();
                for (key, val) in [
                    (SETTING_LABEL_DEFAULT_PATTERN, pattern_str.clone()),
                    (SETTING_LABEL_DEFAULT_PREFIX, prefix_str.clone()),
                ] {
                    stores
                        .settings()
                        .upsert(&TenantSetting {
                            id: Uuid::now_v7().to_string(),
                            tenant_id: session.tenant_id.clone(),
                            setting_key: key.to_string(),
                            setting_value: val,
                            updated_at: now.clone(),
                            updated_by: Some(session.user_id.clone()),
                        })
                        .await?;
                }

                let audit = build_audit_entry(
                    &session.tenant_id,
                    Some(&session.user_id),
                    "settings:update_labels",
                    "tenant_setting",
                    SETTING_LABEL_DEFAULT_PATTERN,
                    &format!(
                        "Configurações globais de etiquetas atualizadas: padrão='{}', prefixo='{}'.",
                        pattern_str, prefix_str
                    ),
                );
                stores.audit().append(&audit).await?;

                Ok(LabelSettings {
                    default_pattern: pattern_str,
                    default_prefix: prefix_str,
                    updated_at: Some(now),
                })
            })
        })
        .await
    }

    /// Calcula a pré-visualização do próximo código de etiqueta SEM reservar nem avançar o contador.
    /// Exige `inventory:read` ou `settings:read`.
    pub async fn preview_next_label_code(
        &self,
        session: &SessionInfo,
        input: &PreviewNextLabelCodeInput,
    ) -> Result<PreviewNextLabelCodeResult> {
        if !session.has_permission(PERM_INVENTORY_READ)
            && !session.has_permission(PERM_SETTINGS_READ)
        {
            return Err(CoreError::Forbidden(
                "Permissão insuficiente para pré-visualizar códigos de etiquetas (requer 'inventory:read' ou 'settings:read')."
                    .to_string(),
            ));
        }

        let scheme = resolve_label_scheme(
            self.stores.settings.as_ref(),
            self.stores.catalog.as_ref(),
            &session.tenant_id,
            input.pattern.as_deref(),
            input.prefix.as_deref(),
            input.category_id.as_deref(),
            input.model_id.as_deref(),
            input.category_code_override.as_deref(),
            input.model_code_override.as_deref(),
        )
        .await?;

        let ctx = scheme.as_context();
        let current_seq = self
            .stores
            .inventory
            .peek_patrimony_counter(&session.tenant_id, &scheme.counter_key)
            .await?;
```

- **Teste comprobatório**: `eventrent-store-sqlite`: `tests::test_r2_2_label_settings_hierarchy_preview_concurrency_and_rbac` (`ok`) — valida leitura padrão `EQ000001`, RBAC `Forbidden`, persistência em `tenant_setting` + `audit_log`, conflito otimista `Conflict`, rejeição de `{CAT}`/`{MODELO}` sem código curto, herança de categoria pai (`ILUM-0001`), sobrescrita no modelo (`PLI-0001`) e contador inalterado após prévia.

---

### R2.3 — Assistente "Entrada em Lote": Passo "Distribuir em Cases"

- `CreateUnitBatchInput` aceita `distribute_into_cases` (`units_per_case`, `container_type`, `name_prefix` ou `existing_container_ids`).
- Na **mesma transação ACID** da criação do lote (`create_unit_batch`):
  - **Modo automático**: reserva atomicamente `ceil(quantity / units_per_case)` códigos do contador `"CASE"` (`CASE-0001..CASE-0010`), cria os contêineres no depósito do lote e vincula as unidades em ordem de etiqueta patrimonial (`idx / units_per_case`).
  - **Modo cases existentes**: valida que todos estão ativos no mesmo depósito e com capacidade livre suficiente, distribuindo as unidades em ordem de etiqueta.
  - Retorna `created_container_ids` (inclusive em replay idempotente pelo mesmo `request_id`).
- `preview_batch_units` aceita `units_per_case` e retorna `container_preview` com o resumo formatado `"PLI-0001 a PLI-0100 em CASE-0001 a CASE-0010"`.
- No assistente `src/routes/inventory/batch-entry/+page.svelte`, o passo **"Distribuir em Cases / Flight Cases"** exibe o resumo ao vivo e, após a criação, o botão **"Imprimir Etiquetas das Unidades e N Case(s)"** leva diretamente para `/inventory/labels?batch_id=...&container_ids=...`.

<!-- prettier-ignore -->
<!-- snippet: crates/core/src/services/inventory.rs:1965-2088 -->
```rust
                    // Distribuição em cases dentro da MESMA transação atômica do lote
                    if let Some(ref dist) = inp.distribute_into_cases {
                        let existing_ids: Vec<String> = dist
                            .existing_container_ids
                            .as_ref()
                            .map(|list| {
                                let mut seen = std::collections::HashSet::new();
                                list.iter()
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty() && seen.insert(s.clone()))
                                    .collect()
                            })
                            .unwrap_or_default();

                        if !existing_ids.is_empty() {
                            let mut assigned_idx = 0usize;
                            let mut used_codes = Vec::new();
                            for cid in &existing_ids {
                                if assigned_idx >= inp.quantity as usize {
                                    break;
                                }
                                let cont = stores
                                    .inventory()
                                    .find_container_by_id(&session.tenant_id, cid)
                                    .await?
                                    .ok_or_else(|| {
                                        CoreError::NotFound(format!(
                                            "Contêiner '{cid}' não encontrado."
                                        ))
                                    })?;
                                if cont.status != ContainerStatus::Active {
                                    return Err(CoreError::Validation(format!(
                                        "Contêiner '{}' está baixado ou inativo e não pode receber unidades.",
                                        cont.code
                                    )));
                                }
                                if cont.current_warehouse_id != inp.warehouse_id {
                                    return Err(CoreError::Validation(format!(
                                        "Contêiner '{}' pertence a outro depósito e não pode receber unidades deste lote.",
                                        cont.code
                                    )));
                                }
                                let occupied = stores
                                    .inventory()
                                    .count_container_units(&session.tenant_id, cid)
                                    .await?;
                                let free_slots = (cont.capacity - occupied).max(0) as usize;
                                if free_slots == 0 {
                                    continue;
                                }
                                let to_place =
                                    free_slots.min(inp.quantity as usize - assigned_idx);
                                for slot in unit_container_assignments
                                    .iter_mut()
                                    .skip(assigned_idx)
                                    .take(to_place)
                                {
                                    *slot = Some(cont.id.clone());
                                }
                                assigned_idx += to_place;
                                batch_container_ids.push(cont.id.clone());
                                used_codes.push(cont.code);
                            }
                            if assigned_idx < inp.quantity as usize {
                                return Err(CoreError::Validation(format!(
                                    "Capacidade livre insuficiente nos contêineres selecionados: cabem apenas {assigned_idx} de {} unidades.",
                                    inp.quantity
                                )));
                            }
                            cases_audit_summary =
                                format!(" Distribuído em {} case(s) existente(s): {}.", used_codes.len(), used_codes.join(", "));
                        } else if let Some(upc) = dist.units_per_case {
                            if !(1..=MAX_BATCH_QUANTITY).contains(&upc) {
                                return Err(CoreError::Validation(format!(
                                    "Unidades por case deve estar entre 1 e {MAX_BATCH_QUANTITY}."
                                )));
                            }
                            let cases_count = (inp.quantity + upc - 1) / upc;
                            let (case_start, case_end) = stores
                                .inventory()
                                .reserve_patrimony_block(
                                    &session.tenant_id,
                                    DEFAULT_CONTAINER_COUNTER_KEY,
                                    cases_count,
                                )
                                .await?;

                            let base_name = dist
                                .name_prefix
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("Case {}", model.name));
                            crate::domain::validation::ensure_no_control_or_invisible_chars(
                                "name_prefix",
                                &base_name,
                            )?;
                            let cont_type =
                                dist.container_type.unwrap_or(ContainerType::FlightCase);

                            let mut first_case_code = String::new();
                            let mut last_case_code = String::new();
                            for (case_idx, case_seq) in (case_start..=case_end).enumerate() {
                                let code = format!("{DEFAULT_CONTAINER_COUNTER_KEY}-{case_seq:04}");
                                if case_idx == 0 {
                                    first_case_code = code.clone();
                                }
                                last_case_code = code.clone();
                                let full_name = format!("{base_name} #{}", case_idx + 1);
                                let truncated_name: String = full_name
                                    .chars()
                                    .take(MAX_CONTAINER_NAME_LEN)
                                    .collect();
                                let container = EquipmentContainer {
                                    id: Uuid::now_v7().to_string(),
                                    tenant_id: session.tenant_id.clone(),
                                    code,
                                    name: truncated_name,
                                    container_type: cont_type,
                                    status: ContainerStatus::Active,
                                    capacity: upc,
                                    current_warehouse_id: inp.warehouse_id.clone(),
                                    notes: Some(format!("Criado automaticamente no lote {batch_id}")),
```

- **Teste comprobatório**: `eventrent-store-sqlite`: `tests::test_r2_3_batch_100_units_distributed_in_10_cases_single_tx_and_existing_cases` (`ok`) — valida pré-visualização `"PLI-0001 a PLI-0100 em CASE-0001 a CASE-0010"`, criação de 100 unidades + 10 cases na mesma transação com vinculação exata em ordem de etiqueta, idempotência por `request_id` e distribuição em cases existentes.

---

### R3 — Validação Estrita de `unit_ids_json` no `label_print_log`

- `CoreServices::record_label_print_log` exige:
  1. `unit_ids` com tamanho entre `1` e `500` (`MAX_PRINT_LOG_UNIT_IDS`).
  2. `unit_ids.len() as i64 == input.total_printed`.
  3. Zero identificadores duplicados e sem caracteres de controle/invisíveis.
  4. Todos os IDs existem ativos em `equipment_unit` pertencendo ao mesmo `session.tenant_id` (`InventoryStore::count_existing_units_by_ids`).

<!-- prettier-ignore -->
<!-- snippet: crates/core/src/services/inventory.rs:3053-3115 -->
```rust
    pub async fn record_label_print_log(
        &self,
        session: &SessionInfo,
        input: &RecordLabelPrintLogInput,
    ) -> Result<LabelPrintLog> {
        self.check_session_and_permission(session, PERM_INVENTORY_MANAGE)?;
        if input.unit_ids.is_empty() || input.unit_ids.len() > MAX_PRINT_LOG_UNIT_IDS {
            return Err(CoreError::Validation(format!(
                "Um registro de impressão deve conter entre 1 e {MAX_PRINT_LOG_UNIT_IDS} unidades (recebido: {}).",
                input.unit_ids.len()
            )));
        }
        if input.total_printed <= 0 || input.total_printed > MAX_PRINT_LOG_UNIT_IDS as i64 {
            return Err(CoreError::Validation(format!(
                "A contagem de etiquetas impressas deve estar entre 1 e {MAX_PRINT_LOG_UNIT_IDS}."
            )));
        }
        if input.unit_ids.len() as i64 != input.total_printed {
            return Err(CoreError::Validation(format!(
                "A quantidade de unit_ids ({}) deve ser exatamente igual a total_printed ({}).",
                input.unit_ids.len(),
                input.total_printed
            )));
        }

        let mut clean_unit_ids = Vec::with_capacity(input.unit_ids.len());
        let mut seen = std::collections::HashSet::with_capacity(input.unit_ids.len());
        for uid in &input.unit_ids {
            let trimmed = uid.trim();
            if trimmed.is_empty() || trimmed.len() > 128 {
                return Err(CoreError::Validation(
                    "Lista de unit_ids contém identificador inválido.".to_string(),
                ));
            }
            crate::domain::validation::ensure_no_control_or_invisible_chars("unit_id", trimmed)?;
            if !seen.insert(trimmed.to_string()) {
                return Err(CoreError::Validation(format!(
                    "Lista de unit_ids contém identificador duplicado ('{trimmed}')."
                )));
            }
            clean_unit_ids.push(trimmed.to_string());
        }

        let existing_count = self
            .stores
            .inventory
            .count_existing_units_by_ids(&session.tenant_id, &clean_unit_ids)
            .await?;
        if existing_count != clean_unit_ids.len() as i64 {
            return Err(CoreError::Validation(format!(
                "Nem todos os unit_ids informados existem na empresa atual (encontrados {existing_count} de {}).",
                clean_unit_ids.len()
            )));
        }

        if let Some(ref reprint_id) = input.reprint_of {
            let orig = self
                .stores
                .inventory
                .find_label_print_log_by_id(&session.tenant_id, reprint_id)
                .await?;
            if orig.is_none() {
                return Err(CoreError::NotFound(format!(
```

- **Teste comprobatório**: `eventrent-store-sqlite`: `tests::test_r3_rev2_print_log_validates_tenant_units_unique_and_exact_count` (`ok`) — valida rejeição de lista vazia, contagem divergente, IDs duplicados, ID inexistente e ID pertencente a outro tenant, além da gravação bem-sucedida com IDs válidos do próprio tenant.

---

### R4 — Testes Automatizados (Contratos, Unitários, Integração e Playwright E2E)

- **Contratos Rust ↔ TypeScript**: **110 fixtures** sincronizadas em `src/lib/data/fixtures/contracts/` (verificadas em `cargo test -p eventrent-app contracts`, `src/lib/data/contracts.spec.ts` e `src/lib/data/repository-contracts.spec.ts`).
- **Vitest**: 14 arquivos, **190 testes passando** (`barcode128.spec.ts`, `label-print-grid.spec.ts`, `contracts.spec.ts`, `repository-contracts.spec.ts`, etc.).
- **Playwright E2E (`e2e/labels-and-batches.spec.ts`)**: **2 testes passando**:
  1. Fluxo completo de lote com `{PREFIXO}-{ANO}-{SEQ:4}`, contêineres, empacotamento, preset Pimaco 6180, calibração X/Y e gravação de `label_print_log` somente após confirmação explícita.
  2. **`R4 — configura esquemas por categoria (ILUM-0001) e modelo (PLI-0001), cria lote de 100 unidades em 10 cases e pré-visualiza impressão`**: acessa `/settings/labels`, valida erro claro quando `{CAT}` não tem código, testa `ILUM-0001`, salva padrão global e cria `label_template`, configura categoria `Iluminação` (`ILUM` / `{CAT}-{SEQ:4}` → `ILUM-0001`), cria modelo `Par LED 18x12W` (`PLI` / `{MODELO}-{SEQ:4}` → `PLI-0001`), cria lote de **100 unidades em 10 cases** validando `"PLI-0001 a PLI-0100 em CASE-0001 a CASE-0010"` e abre `/inventory/labels?batch_id=...&container_ids=...` validando as **110 etiquetas** (`PLI-0001..PLI-0100` e `CASE-0001..CASE-0010`) com `data-qr-text="ER1:..."`.

---

## 3. Evidências Mantidas da Fase 2E-rev (Code 128, QR Code, Concorrência e Grade Física)

### Vetores Code 128 Conferidos à Mão (Módulo 103)
1. **`"PLI-0001"`**: Modo B = **15** | Auto B→C = **93**
2. **`"EQ000001"`**: Modo B = **54** | Auto B→C = **27**
3. **`"CASE-0001"`**: Modo B = **30** | Auto B→C = **40**

### QR Code (`crates/core/Cargo.toml`: `qrcode = "=0.14.1"`)
- Nível de correção `EcLevel::M` (15%), payload canônico exato `"ER1:<etiqueta>"`, validado módulo a módulo (`test_qr_code_er1_payload_matrix_and_svg_verification`).

### Concorrência e Lote Máximo (`eventrent-store-sqlite`: 52 testes passando)
- `test_r4_concurrency_8_batches_of_50_disjoint_contiguous_blocks`: 8 lotes simultâneos de 50 unidades → blocos disjuntos e contíguos `1..=400`, 400 movimentos `PurchaseIn`, 8 auditorias sem valores financeiros.
- `test_r4_rollback_preserves_counter_and_seq_overflow_rejected`: rollback sem lacunas e erro claro ao transbordar `{SEQ:3}`.
- `test_r4_batch_of_500_single_tx_and_container_invariants`: lote de 500 unidades em transação única e invariantes de contêiner.

### Presets Físicos e `@page` (`src/lib/utils/label-print-grid.ts`)
- **Rolo 50×30 mm**: `@page { size: 50mm 30mm; margin: 0; }`
- **Pimaco A4255 / A4355 (A4 210×297 mm)**: 3×9 (27 etiquetas de 63,5×31,0 mm; margens 9,0 / 7,2 mm; passo 66,05 / 31,0 mm)
- **Pimaco A4251 / A4351 (A4 210×297 mm)**: 5×13 (65 etiquetas de 38,2×21,2 mm)
- **Pimaco 6180 (Carta 215,9×279,4 mm)**: 3×10 (30 etiquetas de 66,7×25,4 mm)
- **Pimaco 6182 (Carta 215,9×279,4 mm)**: 2×7 (14 etiquetas de 101,6×33,9 mm)

---

## 4. R5 — Roteiro de Fumaça no Instalador Windows

> **Pré-requisito se instalou versão anterior da 2E**: desinstale o EventRent anterior e apague `%APPDATA%\com.eventrent.app` antes de instalar esta versão final (a migração `0012` foi ajustada na branch).

### Artefatos Gerados a partir do Último Commit (`pnpm tauri build`)
- **NSIS (.exe)**: `src-tauri/target/release/bundle/nsis/EventRent_0.0.1_x64-setup.exe`
- **MSI (.msi)**: `src-tauri/target/release/bundle/msi/EventRent_0.0.1_x64_en-US.msi`

### Passo a Passo de Verificação Manual + Campos de Resultado

| Passo | Ação no Aplicativo Instalado | Resultado Esperado | Resultado Observado (preencher) |
|---|---|---|---|
| **1. Instalação e Setup** | Instalar via `EventRent_0.0.1_x64-setup.exe`, abrir o app e concluir o setup inicial. | App inicia sem erro, cria banco com migrações `0001..0012` e abre o painel principal. | `[ ] OK  [ ] Falha` — Obs.: `____________` |
| **2. Configurações > Etiquetas** | Abrir **Configurações > Etiquetas** (`/settings/labels`), testar padrão `{CAT}-{SEQ:4}` sem código (observar erro claro), depois salvar padrão global `{PREFIXO}{SEQ:6}` e prefixo `EQ`. | Pré-visualização mostra `EQ000001`, erro claro quando falta código e salvamento com toast de sucesso. | `[ ] OK  [ ] Falha` — Próximo código: `________` |
| **3. Categoria com Código** | Em **Equipamentos > Categorias e Atributos**, criar categoria **Iluminação** com código curto `ILUM` e padrão `{CAT}-{SEQ:4}`. | Pré-visualização na ficha da categoria exibe `ILUM-0001`. | `[ ] OK  [ ] Falha` — Prévia: `________` |
| **4. Modelo com Código** | Em **Equipamentos > Novo modelo**, criar **Par LED 18x12W** (Serializado) na categoria Iluminação, código curto `PLI`, padrão `{MODELO}-{SEQ:4}`. | Pré-visualização na ficha do modelo exibe `PLI-0001`. | `[ ] OK  [ ] Falha` — Prévia: `________` |
| **5. Lote 100 un em 10 Cases** | Em **Estoque & Depósitos > Entrada em Lote**, selecionar **Par LED 18x12W**, quantidade `100`, marcar **"Criar cases automaticamente"** com `10` unidades/case e clicar em **Concluir Tombamento**. | Prévia exibe exatamente `PLI-0001 a PLI-0100 em CASE-0001 a CASE-0010`; cria 100 unidades + 10 cases na mesma transação e exibe botão para imprimir unidades e 10 cases. | `[ ] OK  [ ] Falha` — Resumo: `________________` |
| **6. Impressão PDF — Rolo 50×30** | Clicar no botão de imprimir do lote (abre `/inventory/labels` com 110 etiquetas: 100 `PLI` + 10 `CASE`), selecionar preset **Rolo 50×30 mm**, clicar em **Imprimir** e escolher **"Salvar como PDF"** (escala 100%, margens: Nenhuma). | PDF gerado com páginas de **50,0 × 30,0 mm** e 1 etiqueta por página; banner de confirmação aparece antes de gravar o histórico. | `[ ] OK  [ ] Falha` — Página PDF medida: `____ × ____ mm` / Etiqueta medida: `____ × ____ mm` |
| **7. Impressão PDF — Folha A4** | Selecionar preset **Pimaco A4255 / A4355 (A4)**, imprimir via **"Salvar como PDF"** (escala 100%, margens: Nenhuma) e confirmar o registro no histórico. | PDF em **210,0 × 297,0 mm** com etiquetas de **63,5 × 31,0 mm** em grade 3×9; linha aparece no histórico `label_print_log` somente após confirmação. | `[ ] OK  [ ] Falha` — Página PDF medida: `____ × ____ mm` / Etiqueta medida: `____ × ____ mm` |
| **8. Leitura no Celular (QR + Code 128)** | Apontar câmera/leitor do celular para o QR Code e para o código de barras Code 128 de `PLI-0001` e `CASE-0001` no PDF aberto em 100%. | QR lê exatamente **`ER1:PLI-0001`** e **`ER1:CASE-0001`**; Code 128 lê exatamente **`PLI-0001`** e **`CASE-0001`**. | `[ ] OK  [ ] Falha` — QR lido: `____________` / Code 128 lido: `____________` |

---

## 5. Declaração Honesta de Itens Não Executados / Observações

1. **Execução física do Roteiro de Fumaça no Instalador (R5 — medição do PDF gerado pelo diálogo nativo e leitura com câmera de celular)**: o instalador Windows foi compilado a partir do último commit desta branch e os caminhos exatos estão informados acima, mas a instalação manual na máquina do usuário, exportação em PDF pelo diálogo do sistema, medição em milímetros no leitor de PDF e leitura do QR/Code 128 com celular dependem de execução humana pelo usuário seguindo a tabela da Seção 4.
2. **Nomenclatura consolidada no código (sem divergência)**:
   - `patrimony_counter.last_number` (ADR-0019 e migração `0012`).
   - `create_unit_batch` (comando IPC).
