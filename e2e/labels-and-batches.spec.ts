import { test, expect } from "@playwright/test";

test.describe("Fluxo E2E — Lotes de Tombamento, Contêineres e Impressão de Etiquetas (Fase 2E)", () => {
  test("deve cadastrar lote de unidades com etiquetas dinâmicas, gerenciar contêineres e emitir etiquetas", async ({
    page,
  }) => {
    // 1. Setup inicial da empresa e proprietário
    await page.goto("/");
    await expect(page).toHaveURL(/\/setup$/);

    await page
      .getByLabel("Nome da sua Empresa")
      .fill("ProShow Iluminação & Som");
    await page.getByLabel("Seu Nome Completo").fill("Roberto Diretor Técnico");
    await page
      .getByLabel("E-mail de Acesso")
      .fill("roberto@proshoweventos.com.br");
    await page
      .getByLabel("Senha de Acesso (mínimo 8 caracteres)")
      .fill("ProShowSeguro#2026");

    await page
      .getByRole("button", { name: "Concluir Configuração Inicial" })
      .click();

    await page
      .getByLabel(
        "Anotei e guardei minha Chave de Recuperação em um local seguro",
      )
      .check();
    await page.getByRole("button", { name: "Entrar no Sistema" }).click();
    await expect(page).toHaveURL(/\/$/);

    // 2. Cadastrar uma categoria e um modelo serializado no Catálogo
    const catalogNav = page.getByRole("link", {
      name: "Equipamentos",
      exact: true,
    });
    await catalogNav.click();
    await expect(page).toHaveURL(/\/catalog$/);

    // Carregar categorias sugeridas
    await page.getByRole("link", { name: "Categorias e Atributos" }).click();
    await expect(page).toHaveURL(/\/catalog\/categories$/);
    await page
      .getByRole("button", { name: "Carregar categorias sugeridas" })
      .click();
    await expect(page.getByText(/Sugestões carregadas:/)).toBeVisible();

    await page.getByLabel("Voltar para catálogo").click();
    await expect(page).toHaveURL(/\/catalog$/);

    // Criar modelo serializado
    await page.getByRole("link", { name: "Novo modelo" }).click();
    await expect(page).toHaveURL(/\/catalog\/new$/);

    await page.getByLabel("Nome do modelo *").fill("Moving Light Beam 7R");
    const catSelect = page.getByLabel("Categoria *");
    const optionVal = await catSelect
      .locator("option")
      .nth(1)
      .getAttribute("value");
    expect(optionVal).toBeTruthy();
    await catSelect.selectOption(optionVal!);

    await page.getByRole("button", { name: "Salvar modelo" }).click();
    await expect(page).toHaveURL(/\/catalog\/[a-zA-Z0-9_-]+$/);
    await expect(
      page.getByRole("heading", { name: "Moving Light Beam 7R" }),
    ).toBeVisible();

    // 3. Acesso à Entrada em Lote (/inventory/batch-entry)
    const inventoryNav = page.getByRole("link", {
      name: "Estoque & Depósitos",
      exact: true,
    });
    await inventoryNav.click();
    await expect(page).toHaveURL(/\/inventory$/);

    // Navegar para subpágina Entrada em Lote via aba
    const batchNav = page.getByRole("link", { name: "Entrada em Lote" });
    await expect(batchNav).toBeVisible();
    await batchNav.click();
    await expect(page).toHaveURL(/\/inventory\/batch-entry$/);

    // Preencher formulário de lote
    const modelSelect = page.getByTestId("select-batch-model");
    await expect(modelSelect).toBeVisible();
    const modelOptionVal = await modelSelect
      .locator("option")
      .filter({ hasText: "Moving Light Beam 7R" })
      .first()
      .getAttribute("value");
    expect(modelOptionVal).toBeTruthy();
    await modelSelect.selectOption(modelOptionVal!);

    const qtyInput = page.getByTestId("input-batch-quantity");
    await qtyInput.fill("4");

    const patternInput = page.getByTestId("input-batch-pattern");
    await patternInput.fill("{CAT}-{ANO}-{SEQ:4}");

    const invoiceInput = page.getByTestId("input-batch-invoice");
    await invoiceInput.fill("NF-10492");

    // Acionar simulação
    const previewBtn = page.getByTestId("btn-batch-preview");
    await previewBtn.click();

    // Validar pré-visualização das etiquetas
    await expect(page.getByText("Total no Lote:")).toBeVisible();
    await expect(page.getByText("4 unidades", { exact: true })).toBeVisible();

    // Concluir criação do lote
    const createBatchBtn = page.getByTestId("btn-create-batch");
    await createBatchBtn.click();
    await expect(page.getByText("Lote criado com sucesso!")).toBeVisible();
    await expect(page.getByTestId("btn-print-batch-labels")).toBeVisible();

    // Validar lote na tabela de histórico
    const batchesTable = page.getByTestId("table-batches");
    await expect(batchesTable).toBeVisible();
    await expect(batchesTable.getByText("4 un")).toBeVisible();
    await expect(batchesTable.getByText("NF-10492")).toBeVisible();

    // 4. Gestão de Contêineres (/inventory/containers)
    const containersNav = page.getByRole("link", {
      name: "Contêineres & Cases",
    });
    await containersNav.click();
    await expect(page).toHaveURL(/\/inventory\/containers$/);

    // Criar novo contêiner
    const newContainerBtn = page.getByTestId("btn-new-container");
    await newContainerBtn.click();

    await page.getByTestId("input-container-code").fill("CASE-7R-01");
    await page
      .getByTestId("input-container-name")
      .fill("Case Duplo Beam 7R #01");
    await page.getByTestId("select-container-type").selectOption("flight_case");
    await page.getByTestId("input-container-capacity").fill("2");
    await page
      .getByTestId("input-container-notes")
      .fill("Case duplo reforçado para transporte de moving lights");

    const saveContainerBtn = page.getByTestId("btn-save-container");
    await saveContainerBtn.click();
    await expect(page.getByText("Contêiner criado com sucesso!")).toBeVisible();

    // Validar contêiner na grade
    const containersGrid = page.getByTestId("grid-containers");
    await expect(containersGrid).toBeVisible();
    await expect(containersGrid.getByText("CASE-7R-01")).toBeVisible();
    await expect(
      containersGrid.getByText("Case Duplo Beam 7R #01"),
    ).toBeVisible();
    await expect(containersGrid.getByText("0 / 2 un")).toBeVisible();

    // Abrir gerenciador de itens do case recém-criado
    const newContainerCard = containersGrid
      .locator("div", {
        hasText: "CASE-7R-01",
      })
      .first();
    const manageUnitsBtn = newContainerCard.locator("button", {
      hasText: "Itens (0)",
    });
    await manageUnitsBtn.click();

    // Acondicionar uma unidade no contêiner
    const packSelect = page.getByTestId("select-unit-to-pack");
    await expect(packSelect).toBeVisible();
    const firstOption = await packSelect
      .locator("option")
      .nth(1)
      .getAttribute("value");
    expect(firstOption).toBeTruthy();
    await packSelect.selectOption(firstOption!);

    const packBtn = page.getByTestId("btn-pack-unit");
    await packBtn.click();
    await expect(
      page.getByText("Unidade empacotada no contêiner."),
    ).toBeVisible();

    // Fechar modal de itens
    await page.getByTestId("btn-close-manage-units").click();
    await expect(newContainerCard.getByText("1 / 2 un")).toBeVisible();

    // 5. Editor e Impressão de Etiquetas (/inventory/labels)
    const labelsNav = page.getByRole("link", {
      name: "Impressão de Etiquetas",
    });
    await labelsNav.click();
    await expect(page).toHaveURL(/\/inventory\/labels$/);

    // Selecionar preset Pimaco 6180
    const pimacoPreset = page.getByTestId("preset-pimaco_6180");
    await pimacoPreset.click();
    await expect(
      page.getByRole("heading", { name: /Pré-visualização 1:1 \(Pimaco 6180/ }),
    ).toBeVisible();

    // Selecionar todas as unidades para impressão
    await page.getByRole("button", { name: /Todas \(/ }).click();

    // Verificar se as etiquetas renderizam na área de impressão
    const printArea = page.getByTestId("printable-labels-container");
    await expect(printArea).toBeVisible();
    await expect(printArea.locator(".label-card").first()).toBeVisible();

    // Botão de impressão habilitado + calibração X/Y + registro SÓ após confirmação
    await page.getByTestId("input-calibration-x").fill("1.5");
    await page.getByTestId("input-calibration-y").fill("-1");

    await page.evaluate(() => {
      window.print = () => {};
    });

    const printBtn = page.getByTestId("btn-print-labels");
    await expect(printBtn).toBeEnabled();
    await printBtn.click();

    // Antes de confirmar, o banner aparece e o log ainda não foi gravado
    await expect(page.getByTestId("print-confirmation-banner")).toBeVisible();
    await expect(page.getByTestId("table-print-logs")).toHaveCount(0);

    // Após confirmar explicitamente, o log é gravado e exibido na tabela
    await page.getByTestId("btn-confirm-print-log").click();
    await expect(page.getByTestId("table-print-logs")).toBeVisible();
  });
});
