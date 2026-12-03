# ADR-0019: Esquema Flexível de Etiquetas, Lotes de Tombamento e Contêineres

## Status

Aceito (Fase 2E - Lotes, Etiquetas e Contêineres)

## Contexto

Na Fase 2B (ADR-0018), o EventRent estabeleceu a gestão de unidades físicas serializadas com tombamento sequencial atômico. No entanto, o padrão de identificação adotado era hardcoded no formato `EQ000000` (`EQ` seguido de 6 dígitos decimais), controlado por uma sequência única global por tenant na tabela `equipment_patrimony_seq`.

Na operação prática de locadoras de eventos (áudio, iluminação, vídeo, estruturas, rigging, energia), essa rigidez apresenta limitações operacionais severas:

1. **Segmentação Visual e Operacional por Categoria/Modelo**: As equipes de armazém e montagem necessitam distinguir rapidamente a que grupo ou departamento pertence um equipamento através de prefixos e formatos intuitivos (ex: `ILU-0001` para moving lights, `AUD-0042` para microfones, `VID-2026-001` para painéis de LED).
2. **Entrada de Equipamentos em Lote (Bulk Inflow)**: Aquisições de equipamentos ocorrem com frequência em volumes expressivos (ex: compra de 24 moving lights, 100 cabos ou 50 praticáveis com uma única nota fiscal). O tombamento individual unidade por unidade é excessivamente moroso, propenso a erros de digitação e inconsistências de dados financeiros.
3. **Acondicionamento em Contêineres e Cases**: Equipamentos de alto valor e cabeamento são transportados e armazenados em contêineres físicos (flight cases duplos, racks de amplificadores, gaveteiros, bags e pallets). A movimentação logística entre depósitos ou para caminhões deve ser realizada de forma conjunta através do case, sem demandar o escaneamento individual de dezenas de itens embalados.

Para solucionar essas demandas mantendo o rigor de auditoria fiscal e conciliação de saldos já conquistado na Fase 2B, é necessário evoluir a modelagem de domínio para suportar esquemas flexíveis de etiquetas, tombamento em lote e gestão de contêineres físicos.

---

## Decisões

### 1. Motor de Esquema de Etiquetas e Tokens Paramétricos

O formato das etiquetas de patrimônio passa a ser configurável através de um motor de esquema determinístico que suporta os seguintes tokens:

- **`{PREFIXO}`**: Prefixo alfanumérico global da locadora ou do lote (ex: `ER`, `EQ`).
- **`{CAT}`**: Código identificador curto da categoria (`equipment_category.label_code`, ex: `ILU`, `AUD`, `VID`). Se não configurado, adota os 3 primeiros caracteres alfanuméricos sanitizados do nome da categoria em maiúsculas.
- **`{MODELO}`**: Código identificador curto do modelo (`equipment_model.label_code` ou `model_code`, ex: `MV7R`, `B58`). Se não configurado, adota os 4 primeiros caracteres alfanuméricos sanitizados do nome do modelo.
- **`{ANO}`**: Ano corrente da operação de tombamento com 4 dígitos (ex: `2026`).
- **`{SEQ:N}`**: Número sequencial atômico com preenchimento obrigatório de zeros à esquerda com largura de `N` dígitos (ex: `{SEQ:6}` produz `000001`, `{SEQ:4}` produz `0001`). A largura `N` é validada entre 3 e 8 dígitos (padrão: 6).

#### Hierarquia de Sobrescrita (Override)

O padrão aplicado na geração do patrimônio de uma unidade segue a seguinte ordem de precedência:

1. Padrão específico do Modelo (`equipment_model.label_pattern`).
2. Se nulo ou vazio, Padrão da Categoria (`equipment_category.label_pattern`).
3. Se nulo ou vazio, Padrão Global do Sistema (`{PREFIXO}{SEQ:6}` com prefixo `EQ`), assegurando 100% de compatibilidade retroativa com os dados já existentes da Fase 2B.

#### Regras de Validação do Padrão

- O padrão DEVE conter exatamente uma ocorrência de `{SEQ:N}`.
- O padrão NÃO pode conter caracteres especiais além de letras, números, hífens (`-`), pontos (`.`) e underscores (`_`).
- O comprimento máximo do padrão renderizado não pode exceder 32 caracteres para garantir leitura perfeita em códigos de barras de média densidade.

---

### 2. Contadores Atômicos Segmentados (`patrimony_counter`)

Para garantir atomicidade na geração sequencial sem colisões ou bloqueios mútuos entre categorias distintas, a sequência única anterior é substituída por uma tabela segmentada por chave de contador:

- **Tabela `patrimony_counter`**:
  - `tenant_id TEXT NOT NULL`: Isolamento multi-inquilino.
  - `counter_key TEXT NOT NULL`: Chave do contador, derivada da parte estática do padrão avaliado (ex: `ILU-2026` para o padrão `{CAT}-{ANO}-{SEQ:4}`, ou `DEFAULT` para `{PREFIXO}{SEQ:6}`).
  - `last_number INTEGER NOT NULL DEFAULT 0`: Último número gerado.
  - `updated_at TEXT NOT NULL`: Carimbo temporal ISO 8601 da última reserva.
  - Chave Primária Composta: `(tenant_id, counter_key)`.

#### Reserva Atômica em Bloco (`reserve_patrimony_block`)

- A reserva de sequências ocorre dentro da transação SQLite via:
  ```sql
  INSERT INTO patrimony_counter (tenant_id, counter_key, last_number, updated_at)
  VALUES (?, ?, ?, ?)
  ON CONFLICT(tenant_id, counter_key) DO UPDATE SET
    last_number = last_number + ?,
    updated_at = excluded.updated_at
  RETURNING last_number;
  ```
- Para cadastro individual (`count = 1`), retorna o número sequencial atribuído.
- Para cadastro em lote (`count = N`), incrementa o contador por `N` e retorna o intervalo contíguo `[start, end]`.
- Se a transação sofrer rollback por falha de validação ou erro de integridade, o número não é consumido pelo banco de dados (respeitando a semântica transacional ACID).

---

### 3. Lotes de Tombamento (`unit_batch`)

Para atender à aquisição e cadastro em massa de unidades de um mesmo modelo, é criada a entidade `unit_batch`:

- **Atributos de `unit_batch`**:
  - `id`: UUID v7 primário.
  - `tenant_id`: Isolamento multi-inquilino.
  - `equipment_model_id`: Modelo de equipamento vinculado (deve ser modelo `serialized`).
  - `supplier_id`: Fornecedor de origem opcional (conferido por FK).
  - `invoice_number`: Número da nota fiscal de aquisição.
  - `acquisition_date`: Data de compra do lote.
  - `warranty_expires_at`: Data de expiração da garantia dos itens do lote.
  - `cost_price_cents`: Custo de aquisição unitário em centavos (sujeito à redação financeira).
  - `quantity`: Quantidade total de unidades do lote (deve ser `> 0`).
  - `prefix_applied`: Prefixo ou padrão efetivamente aplicado no lote.
  - `notes`: Observações gerais do lote.
  - `created_at`, `created_by`: Auditoria e autoria.

- **Fluxo Operacional do Lote**:
  1. **Pré-visualização (`preview_batch_units`)**: A API simula a geração das `quantity` unidades com suas respectivas tags patrimoniais formatadas e números de série previstos, retornando ao usuário sem alterar o estado do banco de dados.
  2. **Criação Efetiva (`batch_create_units`)**:
     - Executa em transação única:
       - Reserva atômica do bloco de patrimônio.
       - Criação do cabeçalho `unit_batch`.
       - Inserção de cada `equipment_unit` com a FK `batch_id`.
       - Registro de uma movimentação `PurchaseIn` por unidade criada no livro-razão `stock_movement`.
       - Atualização consolidada do saldo `stock_balance` do depósito de destino (`quantity_on_hand += quantity`).
       - Registro consolidado no `audit_log` (sem expor valores financeiros confidenciais).

---

### 4. Contêineres e Flight Cases (`equipment_container`)

Para possibilitar o acondicionamento físico e movimentação agrupada de equipamentos, introduz-se a tabela `equipment_container`:

- **Atributos de `equipment_container`**:
  - `id`: UUID v7 primário.
  - `tenant_id`: Isolamento multi-inquilino.
  - `code`: Código alfanumérico identificador do contêiner (ex: `CASE-MOV-01`, `RACK-AMP-A`).
  - `name`: Nome descritivo (ex: `Case Duplo Moving Light 7R #01`).
  - `container_type`: Tipo canônico (`flight_case`, `rack`, `bag`, `pallet`, `custom`).
  - `capacity`: Quantidade máxima recomendada de unidades (inteiro positivo).
  - `current_warehouse_id`: Depósito onde o contêiner e seus itens residem atualmente.
  - `notes`: Notas de inspeção e acondicionamento.
  - `active`: Booleano de disponibilidade operacional.
  - `created_at`, `updated_at`, `deleted_at`: Controle temporal e soft delete.

- **Vínculo com Unidades Físicas**:
  - A tabela `equipment_unit` recebe a coluna `container_id` (`NULL` para itens desempacotados).
  - Apenas unidades com status `available`, `maintenance` ou `damaged` podem ser empacotadas.
  - Todas as unidades dentro de um contêiner DEVEM pertencer ao mesmo depósito (`current_warehouse_id`) do contêiner.

- **Movimentação Logística Conjunta**:
  - Ao transferir um contêiner para outro depósito (`transfer_container`), o sistema executa dentro de transação atômica:
    - Atualização do `current_warehouse_id` do contêiner.
    - Atualização do `warehouse_id` de todas as unidades contidas nele.
    - Registro de uma movimentação `TransferOut` no livro-razão `stock_movement` para cada unidade empacotada (com `reference_id = container.id`).
    - Ajuste dos saldos de estoque correspondentes na origem e destino.
  - A exclusão ou baixa de um contêiner é sumariamente bloqueada se ainda houver unidades físicas associadas a ele (`container_id IS NOT NULL`). Contêineres nunca são apagados fisicamente (`ON DELETE RESTRICT`).

---

### 5. Presets de Folhas Pré-Cortadas e Fontes dos Fabricantes

As medidas em milímetros usadas pelo motor de grade (`src/lib/utils/label-print-grid.ts`) foram conferidas nas especificações técnicas oficiais dos fabricantes:

| Preset                   | Fonte Técnica (Fabricante)                                                               | Papel (mm)            | Grade (Col × Lin) | Etiqueta (L × A mm) | Margem Topo / Esq. (mm) | Passo H / V (mm) |
| ------------------------ | ---------------------------------------------------------------------------------------- | --------------------- | ----------------- | ------------------- | ----------------------- | ---------------- |
| **Rolo 50×30**           | Padrão térmico contínuo (Zebra/Argox/Elgin)                                              | 50,0 × 30,0           | 1 × 1             | 50,0 × 30,0         | 0,0 / 0,0               | 50,0 / 30,0      |
| **Rolo 60×40**           | Padrão térmico contínuo                                                                  | 60,0 × 40,0           | 1 × 1             | 60,0 × 40,0         | 0,0 / 0,0               | 60,0 / 40,0      |
| **Rolo 100×50**          | Padrão térmico contínuo                                                                  | 100,0 × 50,0          | 1 × 1             | 100,0 × 50,0        | 0,0 / 0,0               | 100,0 / 50,0     |
| **Pimaco A4255 / A4355** | Catálogo Técnico Pimaco/BIC Brasil (`pimaco.com.br`, ref. A4255 / A4355)                 | A4 (210,0 × 297,0)    | 3 × 9 (27 etq)    | 63,5 × 31,0         | 9,0 / 7,2               | 66,05 / 31,0     |
| **Pimaco A4251 / A4351** | Catálogo Técnico Pimaco/BIC Brasil (`pimaco.com.br`, ref. A4251 / A4351)                 | A4 (210,0 × 297,0)    | 5 × 13 (65 etq)   | 38,2 × 21,2         | 10,7 / 4,7              | 40,6 / 21,2      |
| **Pimaco 6180**          | Catálogo Técnico Pimaco/BIC Brasil (`pimaco.com.br`, ref. 6180 / equivalente Avery 5160) | Carta (215,9 × 279,4) | 3 × 10 (30 etq)   | 66,7 × 25,4         | 12,7 / 4,8              | 69,85 / 25,4     |
| **Pimaco 6182**          | Catálogo Técnico Pimaco/BIC Brasil (`pimaco.com.br`, ref. 6182 / equivalente Avery 5162) | Carta (215,9 × 279,4) | 2 × 7 (14 etq)    | 101,6 × 33,9        | 21,2 / 4,0              | 106,4 / 33,9     |

- **Calibração**: O usuário pode ajustar deslocamentos `offsetXmm` e `offsetYmm` (faixa segura de `-20` a `+20` mm) e imprimir uma página de calibração sem gravar no `label_print_log`.
- **Confirmação de Impressão**: O registro em `label_print_log` é gravado **somente após confirmação explícita do usuário** depois do diálogo de impressão do sistema.

---

### 6. Permissões e Configurações Globais (`Configurações > Etiquetas`)

- **Armazenamento**: O padrão global (`labels.default_pattern`, padrão `{PREFIXO}{SEQ:6}`) e o prefixo padrão (`labels.default_prefix`, padrão `EQ`) são persistidos em `tenant_setting` (migração 0007) com concorrência otimista (`expected_updated_at`) e registro obrigatório em `audit_log` (`settings:update_labels`).
- **Permissão escolhida**:
  - Leitura das configurações globais de etiquetas (`get_label_settings`) e acesso à rota `/settings/labels`: **`settings:read`** (mesmo padrão de `/settings/operation`).
  - Edição das configurações globais de etiquetas (`update_label_settings`): **`settings:manage`**.
  - Pré-visualização do próximo código sem reservar contador (`preview_next_label_code`): **`inventory:read`** ou **`settings:read`**.
  - Gestão de modelos de etiqueta (`label_template`) e payloads de impressão (`get_label_payloads`): **`inventory:manage`** (escritas) e **`inventory:read`** (leituras).
- **Hierarquia efetiva**: `override do lote` → `equipment_model.label_pattern` → `equipment_category.label_pattern` (subindo ancestrais até a raiz) → `tenant_setting` (`labels.default_pattern` + `labels.default_prefix`). Quando o padrão efetivo usa `{CAT}` ou `{MODELO}` sem `label_code` definido, o core rejeita explicitamente com `CoreError::Validation`.

---

## Consequências

### Positivas

- Elimina o código hardcoded `EQ000000`, permitindo que cada empresa configure códigos setoriais aderentes ao seu fluxo de trabalho.
- Permite a entrada ágil de centenas de itens adquiridos simultaneamente com garantia de consistência patrimonial e financeira.
- Habilita a gestão de flight cases e racks de transporte, essencial para a logística de palcos e eventos.
- Preserva integralmente as garantias da Fase 2B: conciliação perfeita de saldo no livro-razão, auditoria transacional sem vazamento financeiro e controle otimista de versão.

### Negativas / Desafios Mitigados

- Maior complexidade na engine de formatação e reserva de patrimônio: mitigada por testes unitários e de integração exaustivos de concorrência com threads simultâneas.
- Necessidade de atualizar referências em contêineres nas movimentações: mitigada pela centralização da lógica dentro de transações de store com garantia ACID.
