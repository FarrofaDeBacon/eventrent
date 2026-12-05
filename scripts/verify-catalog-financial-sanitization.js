#!/usr/bin/env node

/**
 * Script de verificação da chamada de `sanitize_model_financials` no Catálogo (Tarefa 0.3)
 * Demonstra as chamadas nos pontos de saída de modelo em crates/core/src/services/catalog.rs
 */

import { readFileSync } from "fs";
import { resolve, dirname } from "path";
import { fileURLToPath } from "url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const rootDir = resolve(__dirname, "..");
const catalogServicePath = resolve(
  rootDir,
  "crates/core/src/services/catalog.rs",
);

console.log(
  "🔍 Verificando chamadas de sanitize_model_financials em catalog.rs...\n",
);

const content = readFileSync(catalogServicePath, "utf-8");
const lines = content.split("\n");

const matches = [];
lines.forEach((line, idx) => {
  if (line.includes("sanitize_model_financials")) {
    matches.push({ line: idx + 1, text: line.trim() });
  }
});

console.log(
  `Encontradas ${matches.length} chamadas de sanitize_model_financials:`,
);
matches.forEach((m) => {
  console.log(`  Linha ${m.line}: ${m.text}`);
});

const requiredCallCount = 4;
if (matches.length >= requiredCallCount) {
  console.log(
    `\n✅ SUCESSO: Todas as ${matches.length} chamadas requeridas de sanitize_model_financials estão presentes no Catálogo.`,
  );
  process.exit(0);
} else {
  console.error(
    `\n❌ ERRO: Esperadas pelo menos ${requiredCallCount} chamadas, encontradas ${matches.length}.`,
  );
  process.exit(1);
}
